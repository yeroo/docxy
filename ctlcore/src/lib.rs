//! Ctlcore — a tiny, dependency-free control surface for the office TUIs.
//!
//! A running editor (docxy/xlsxy/yppxy) calls [`serve`] to open a loopback-only
//! TCP listener speaking **newline-delimited JSON**, and drops a small discovery
//! file so an external agent — e.g. Claude Code in a sibling agwinterm pane —
//! can find and drive the *live* document, edits landing on the editor's own
//! undo stack rather than fighting the file on disk.
//!
//! # Wire protocol
//!
//! One JSON object per line, one response line per request (a connection carries
//! at most one in-flight request at a time):
//!
//! ```text
//! → {"token":"…","verb":"doc.read","args":{"range":"1..3"},"id":7}
//! ← {"ok":true,"result":{ … },"id":7}
//! ← {"ok":false,"error":"unknown verb","id":7}
//! ```
//!
//! The `token` (published in the discovery file, readable only by the user) must
//! match on every request; loopback binding plus the token keep other local
//! users out. `id`, if present, is echoed back for client-side correlation.
//!
//! # Threading model
//!
//! [`serve`] returns a [`Receiver<Request>`]. Each accepted connection is served
//! on its own thread that parses a line, forwards a [`Request`] over the channel,
//! and **blocks** until the consumer calls [`Request::reply_ok`] / [`Request::reply_err`].
//! The consumer is expected to be the editor's main thread, so every request is
//! applied to the document with no shared-state locking, and the reply is written
//! back to the socket by the connection thread. A request dropped without a reply
//! answers the client with a generic error, so a client never hangs.

pub mod client;
pub mod field;
pub mod json;
pub mod mcp;

use json::Json;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender};

/// A single control request handed to the consumer. Reply exactly once with
/// [`reply_ok`](Request::reply_ok) or [`reply_err`](Request::reply_err); if the
/// value is dropped without a reply, the client receives a generic error.
pub struct Request {
    /// The requested verb, e.g. `"doc.read"`.
    pub verb: String,
    /// The `args` object (or [`Json::Null`] when the request omitted it).
    pub args: Json,
    /// The client-supplied correlation id, echoed in the reply (`Null` if none).
    id: Json,
    responder: SyncSender<Reply>,
}

impl Request {
    /// Look up `key` inside the request's `args` object.
    pub fn arg(&self, key: &str) -> Option<&Json> {
        self.args.get(key)
    }

    /// Answer the request with a success `result`.
    pub fn reply_ok(self, result: Json) {
        let _ = self.responder.send(Reply {
            ok: true,
            payload: result,
            id: self.id,
        });
    }

    /// Answer the request with an error message.
    pub fn reply_err(self, msg: impl Into<String>) {
        let _ = self.responder.send(Reply {
            ok: false,
            payload: Json::Str(msg.into()),
            id: self.id,
        });
    }
}

struct Reply {
    ok: bool,
    /// The `result` value when `ok`, or an error-message string when not.
    payload: Json,
    id: Json,
}

impl Reply {
    fn to_line(&self) -> String {
        let mut pairs = vec![("ok", Json::Bool(self.ok))];
        if self.ok {
            pairs.push(("result", self.payload.clone()));
        } else {
            pairs.push(("error", self.payload.clone()));
        }
        if self.id != Json::Null {
            pairs.push(("id", self.id.clone()));
        }
        let mut line = Json::obj(pairs).to_string();
        line.push('\n');
        line
    }
}

/// A live control server. Dropping it removes the discovery file (and stops the
/// acceptor loop); in-flight connection threads are detached and end when their
/// sockets close or the process exits.
pub struct Server {
    discovery: PathBuf,
    port: u16,
    token: String,
    shutdown: Arc<AtomicBool>,
}

impl Server {
    /// The loopback port the server is listening on.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// The shared secret a client must present on every request.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// The path of the discovery file describing this server.
    pub fn discovery_path(&self) -> &Path {
        &self.discovery
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        nudge_acceptor(self.port);
        let _ = std::fs::remove_file(&self.discovery);
    }
}

/// Wake the blocking `accept()` so the acceptor thread observes the shutdown
/// flag, and wait for it to close the connection it woke with. The side that
/// closes first holds TIME_WAIT, so the nudge's own client port is released at
/// once and the TIME_WAIT moves to the server's end. Its port came from the
/// ephemeral range too, so at worst one port per server shutdown is still
/// held, as before (#1544). The nudge cannot close abortively as the probes
/// do: a BSD kernel (macOS) drops a connection reset while still in the listen
/// queue, so `accept` would never return. Whether the server closed first, for
/// the tests.
fn nudge_acceptor(port: u16) -> bool {
    let Ok(mut nudge) = TcpStream::connect(("127.0.0.1", port)) else {
        return false;
    };
    nudge
        .set_read_timeout(Some(std::time::Duration::from_secs(1)))
        .ok();
    matches!(nudge.read(&mut [0u8; 1]), Ok(0))
}

/// Start a control server for `instance` (e.g. `"docxy-<session id>"`), writing
/// its discovery file into `dir`. Returns the [`Server`] handle (keep it alive
/// for the lifetime of the surface) and the [`Receiver`] of incoming requests.
///
/// The discovery file is `dir/<instance>.json`:
/// `{"instance":"…","port":N,"token":"…","pid":N}`.
pub fn serve(dir: &Path, instance: &str) -> std::io::Result<(Server, Receiver<Request>)> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    let token = mint_token();

    std::fs::create_dir_all(dir)?;
    // The file holds the token: readable by the user alone (#2327).
    // `create_dir_all` leaves an existing directory's mode as it was, so the
    // mode is set every time.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let discovery = dir.join(format!("{instance}.json"));
    let contents = Json::obj(vec![
        ("instance", Json::Str(instance.to_string())),
        ("port", Json::Num(port as f64)),
        ("token", Json::Str(token.clone())),
        ("pid", Json::Num(std::process::id() as f64)),
    ])
    .to_string();
    // Write to a temp sibling then rename so a reader never sees a half-written
    // file (rename is atomic on the same volume on both Windows and Unix).
    let tmp = dir.join(format!("{instance}.json.{}.tmp", std::process::id()));
    write_private(&tmp, contents.as_bytes())?;
    std::fs::rename(&tmp, &discovery)?;

    // Editors that were hard-killed (e.g. by the terminal closing the pane) never
    // run `Server`'s Drop, so their discovery files linger. Sweep them now: any
    // sibling file whose port no longer accepts a connection is dead. This keeps
    // the directory self-healing without needing OS-specific liveness checks.
    sweep_stale(dir, &discovery);

    let (tx, rx) = mpsc::channel::<Request>();
    let shutdown = Arc::new(AtomicBool::new(false));
    let server = Server {
        discovery: discovery.clone(),
        port,
        token: token.clone(),
        shutdown: shutdown.clone(),
    };

    std::thread::Builder::new()
        .name(format!("ctl-accept-{instance}"))
        .spawn(move || acceptor(listener, tx, token, shutdown))?;

    Ok((server, rx))
}

/// Write `bytes` to a new file at `path` that only its owner may read or
/// write (`0600` on Unix; elsewhere the per-user config directory is the
/// guard). A file left at the path from before is replaced, its mode too.
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let _ = std::fs::remove_file(path);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

/// Remove discovery files (other than `own`) in `dir` whose advertised port no
/// longer accepts a loopback connection — i.e. whose editor is gone. A live
/// server accepts within the short timeout; a dead one is refused immediately.
fn sweep_stale(dir: &Path, own: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == own || path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        // Leave anything we can't parse as a discovery record untouched.
        let Ok(doc) = Json::parse(&text) else {
            continue;
        };
        let Some(port) = doc.get("port").and_then(Json::as_i64) else {
            continue;
        };
        if !(1..=65535).contains(&port) {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port as u16));
        match TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(150)) {
            Ok(probe) => {
                close_abortively(&probe);
            }
            Err(_) => {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
}

/// Accept connections until the [`Server`] is dropped, serving each on its own
/// thread.
fn acceptor(
    listener: TcpListener,
    tx: mpsc::Sender<Request>,
    token: String,
    shutdown: Arc<AtomicBool>,
) {
    for stream in listener.incoming() {
        if shutdown.load(Ordering::SeqCst) {
            break;
        }
        let Ok(stream) = stream else { continue };
        let tx = tx.clone();
        let token = token.clone();
        let _ = std::thread::Builder::new()
            .name("ctl-conn".into())
            .spawn(move || serve_connection(stream, tx, &token));
    }
}

/// Read newline-delimited requests from one client until it disconnects.
fn serve_connection(stream: TcpStream, tx: mpsc::Sender<Request>, token: &str) {
    let Ok(read_half) = stream.try_clone() else {
        return;
    };
    let mut writer = stream;
    let mut reader = BufReader::new(read_half);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => return, // client closed
            Ok(_) => {}
            Err(_) => return,
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let reply = match dispatch_line(trimmed, token, &tx) {
            Ok(reply) => reply,
            Err(reply) => reply,
        };
        if writer.write_all(reply.as_bytes()).is_err() || writer.flush().is_err() {
            return;
        }
    }
}

/// Validate and route one request line, returning the reply line to write back.
/// `Err` and `Ok` both carry a ready-to-write line; they differ only so the
/// happy path is obvious.
fn dispatch_line(line: &str, token: &str, tx: &mpsc::Sender<Request>) -> Result<String, String> {
    let msg = match Json::parse(line) {
        Ok(m) => m,
        Err(e) => return Err(err_line(&Json::Null, &format!("invalid json: {e}"))),
    };
    let id = msg.get("id").cloned().unwrap_or(Json::Null);

    if !constant_time_eq(msg.get_str("token").unwrap_or(""), token) {
        return Err(err_line(&id, "unauthorized: bad or missing token"));
    }
    let Some(verb) = msg.get_str("verb") else {
        return Err(err_line(&id, "missing verb"));
    };
    let args = msg.get("args").cloned().unwrap_or(Json::Null);

    let (responder, wait) = mpsc::sync_channel::<Reply>(1);
    let request = Request {
        verb: verb.to_string(),
        args,
        id: id.clone(),
        responder,
    };
    if tx.send(request).is_err() {
        return Err(err_line(&id, "server shutting down"));
    }
    // Block for the consumer's reply. If the `Request` was dropped un-answered,
    // the channel closes and we synthesize a generic error rather than hang.
    match wait.recv() {
        Ok(reply) => Ok(reply.to_line()),
        Err(_) => Err(err_line(&id, "request dropped without a reply")),
    }
}

fn err_line(id: &Json, msg: &str) -> String {
    Reply {
        ok: false,
        payload: Json::Str(msg.to_string()),
        id: id.clone(),
    }
    .to_line()
}

/// Mint the capability token that gates the control surface, from 256 bits of
/// OS randomness (hex-encoded). This token is the *only* barrier against a
/// different local (non-admin) user who can `connect()` to the loopback port
/// but can't read the discovery file, and it authorizes verbs that read all
/// mail and send/delete/move messages — so it must be a real secret. Deriving
/// it from observable per-process values (pid, port, start time) would leave
/// only a handful of secret bits; the OS CSPRNG closes that.
fn mint_token() -> String {
    os_random_bytes(32)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Reads `n` bytes from the OS CSPRNG. ctlcore is deliberately
/// dependency-free, so the RNG is reached through a hand-declared FFI on
/// Windows (`BCryptGenRandom`, no `windows-sys` dependency) and a
/// `/dev/urandom` read elsewhere — mirroring how the mail crate sources its
/// PKCE randomness. Panics if the OS RNG is unavailable: a control surface
/// with a guessable token must not come up at all.
#[cfg(windows)]
fn os_random_bytes(n: usize) -> Vec<u8> {
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(
            h_algorithm: *mut core::ffi::c_void,
            pb_buffer: *mut u8,
            cb_buffer: u32,
            dw_flags: u32,
        ) -> i32;
    }
    // BCRYPT_USE_SYSTEM_PREFERRED_RNG: with a null algorithm handle, select
    // the system-preferred RNG (no handle to allocate/close).
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;

    let mut buf = vec![0u8; n];
    // SAFETY: `buf` is a valid, uniquely-owned buffer of length `n`; we pass
    // its exact length and a null algorithm handle, which per the BCrypt docs
    // selects the system-preferred RNG.
    let status = unsafe {
        BCryptGenRandom(
            core::ptr::null_mut(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    assert!(status == 0, "BCryptGenRandom failed: NTSTATUS {status:#x}");
    buf
}

/// See the `windows` cfg of this function. Reads OS randomness from
/// `/dev/urandom` on non-Windows targets.
#[cfg(not(windows))]
fn os_random_bytes(n: usize) -> Vec<u8> {
    use std::io::Read;
    let mut buf = vec![0u8; n];
    let mut f = std::fs::File::open("/dev/urandom").expect("open /dev/urandom");
    f.read_exact(&mut buf).expect("read /dev/urandom");
    buf
}

/// Make the last close of `stream` abortive (SO_LINGER on with a zero
/// timeout: an RST, not a FIN), so neither side holds TIME_WAIT. For a
/// connection opened only to see whether a server is there: a probe the client
/// closes first leaves its port in TIME_WAIT, and on Windows enough of them run
/// the ephemeral ports out (#1234, #1544). std's `set_linger` is unstable, so
/// this is a hand-declared `setsockopt`, like `BCryptGenRandom` above. A
/// failure leaves the close graceful, as before. Returns whether it was set.
pub(crate) fn close_abortively(stream: &TcpStream) -> bool {
    let set = set_linger_zero(stream);
    #[cfg(test)]
    if set {
        tests::ABORTIVE_CLOSES.with(|n| n.set(n.get() + 1));
    }
    set
}

#[cfg(windows)]
fn set_linger_zero(stream: &TcpStream) -> bool {
    use std::os::windows::io::AsRawSocket;
    #[repr(C)]
    struct Linger {
        l_onoff: u16,
        l_linger: u16,
    }
    #[link(name = "ws2_32")]
    unsafe extern "system" {
        fn setsockopt(s: usize, level: i32, optname: i32, optval: *const u8, optlen: i32) -> i32;
    }
    const SOL_SOCKET: i32 = 0xffff;
    const SO_LINGER: i32 = 0x0080;
    let linger = Linger {
        l_onoff: 1,
        l_linger: 0,
    };
    // SAFETY: the socket is open for the borrow of `stream`, and `optval`
    // points at a `struct linger` of exactly `optlen` bytes.
    unsafe {
        setsockopt(
            stream.as_raw_socket() as usize,
            SOL_SOCKET,
            SO_LINGER,
            (&linger as *const Linger).cast(),
            std::mem::size_of::<Linger>() as i32,
        ) == 0
    }
}

// Linux's generic socket constants; mips and sparc number them as BSD does.
#[cfg(any(
    target_os = "macos",
    all(
        target_os = "linux",
        not(any(
            target_arch = "mips",
            target_arch = "mips64",
            target_arch = "mips32r6",
            target_arch = "mips64r6",
            target_arch = "sparc",
            target_arch = "sparc64"
        ))
    )
))]
fn set_linger_zero(stream: &TcpStream) -> bool {
    use std::ffi::c_int;
    use std::os::fd::AsRawFd;
    #[repr(C)]
    struct Linger {
        l_onoff: c_int,
        l_linger: c_int,
    }
    unsafe extern "C" {
        fn setsockopt(
            socket: c_int,
            level: c_int,
            name: c_int,
            value: *const core::ffi::c_void,
            len: u32,
        ) -> c_int;
    }
    #[cfg(target_os = "macos")]
    const SOL_SOCKET: c_int = 0xffff;
    #[cfg(target_os = "macos")]
    const SO_LINGER: c_int = 0x0080;
    #[cfg(target_os = "linux")]
    const SOL_SOCKET: c_int = 1;
    #[cfg(target_os = "linux")]
    const SO_LINGER: c_int = 13;
    let linger = Linger {
        l_onoff: 1,
        l_linger: 0,
    };
    // SAFETY: the descriptor is open for the borrow of `stream`, and `value`
    // points at a `struct linger` of exactly `len` bytes.
    unsafe {
        setsockopt(
            stream.as_raw_fd(),
            SOL_SOCKET,
            SO_LINGER,
            (&linger as *const Linger).cast(),
            std::mem::size_of::<Linger>() as u32,
        ) == 0
    }
}

/// Any other target closes gracefully.
#[cfg(not(any(
    windows,
    target_os = "macos",
    all(
        target_os = "linux",
        not(any(
            target_arch = "mips",
            target_arch = "mips64",
            target_arch = "mips32r6",
            target_arch = "mips64r6",
            target_arch = "sparc",
            target_arch = "sparc64"
        ))
    )
)))]
fn set_linger_zero(_stream: &TcpStream) -> bool {
    false
}

/// Constant-time equality for the per-request token check, so a remote caller
/// can't learn the token a matching character at a time through response
/// timing. The token's length is fixed and not itself a secret, so a length
/// mismatch may short-circuit.
fn constant_time_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

// ---------------------------------------------------------------------------
// Shared host helpers (used by every editor that grows a control surface)
// ---------------------------------------------------------------------------

/// `app`'s config directory: `<config>/<app>` (`%APPDATA%` on Windows, else
/// `$XDG_CONFIG_HOME` / `~/.config`). Its control discovery files
/// ([`config_ctl_dir`]) and, for yppxy, its format plugins live under it.
pub fn config_app_dir(app: &str) -> Option<PathBuf> {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
    }?;
    Some(base.join(app))
}

/// The directory where `app` publishes its control discovery files, alongside
/// its other config: `<config>/<app>/ctl` (see [`config_app_dir`]). An agent
/// reads `<dir>/<instance>.json` to find the port + token.
pub fn config_ctl_dir(app: &str) -> Option<PathBuf> {
    Some(config_app_dir(app)?.join("ctl"))
}

/// This editor's control instance name. Inside an agwinterm pane it is
/// `<app>-<AGWINTERM_SESSION_ID>` — the pane id an agent sees in `agwintermctl
/// tree`, so it can address exactly this editor — otherwise `<app>-<pid>`.
pub fn instance_name(app: &str) -> String {
    let session = std::env::var("AGWINTERM_SESSION_ID").ok();
    instance_name_from(app, session.as_deref(), std::process::id())
}

/// [`instance_name`] with its inputs passed in, so the rule is a unit test
/// rather than something that depends on the pane the tests ran from. An empty
/// session id counts as none.
pub fn instance_name_from(app: &str, session_id: Option<&str>, pid: u32) -> String {
    match session_id {
        Some(id) if !id.is_empty() => format!("{app}-{id}"),
        _ => format!("{app}-{pid}"),
    }
}

/// Best-effort: flash this pane's agwinterm agent-status dot to "active"
/// (auto-resetting), so someone watching sees the document being worked on. A
/// no-op outside agwinterm or when `agwintermctl` isn't found; it spawns the CLI
/// detached and never blocks or fails the edit.
pub fn signal_activity() {
    if std::env::var_os("AGWINTERM_SESSION_ID").is_none() {
        return;
    }
    use std::process::{Command, Stdio};
    // Try the CLI on PATH first, then the default install location.
    let mut candidates: Vec<std::ffi::OsString> = vec!["agwintermctl".into()];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(
            Path::new(&local)
                .join("Programs")
                .join("agwinterm")
                .join("agwintermctl.exe")
                .into_os_string(),
        );
    }
    for cand in candidates {
        let mut cmd = Command::new(&cand);
        cmd.args(["session", "status", "active", "--auto-reset"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // A console CLI started from a GUI process would otherwise get a
        // console window of its own.
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let spawned = cmd.spawn();
        if spawned.is_ok() {
            return;
        }
    }
}

/// Install an agent skill for self-discovery. Always installs for Claude Code
/// (`~/.claude/skills/<app>/SKILL.md`); also installs for any other agent root
/// that already exists (`~/.codex`). Returns a human-readable summary.
pub fn install_skill(app: &str, skill_md: &str) -> std::io::Result<String> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .ok_or_else(|| std::io::Error::other("no home directory (USERPROFILE/HOME unset)"))?;
    install_skill_to(&home, app, skill_md)
}

/// The install logic, parameterized by home directory so tests need not mutate
/// process-global environment variables.
pub fn install_skill_to(home: &Path, app: &str, skill_md: &str) -> std::io::Result<String> {
    let mut written = Vec::new();
    for root in [".claude", ".codex"] {
        let root_dir = home.join(root);
        // Claude Code is the primary target; create its tree even if absent.
        // Only touch other agents' roots when the user already uses them.
        if root != ".claude" && !root_dir.exists() {
            continue;
        }
        let dir = root_dir.join("skills").join(app);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join("SKILL.md"), skill_md)?;
        written.push(dir.display().to_string());
    }
    Ok(format!(
        "installed {app} agent skill to:\n  {}",
        written.join("\n  ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::time::Duration;

    thread_local! {
        /// How many abortive closes this thread has set up, so a test can see
        /// which paths abort their probes. Counted, not watched on the wire: a
        /// probe reset before the server accepts it vanishes from a BSD listen
        /// queue, so a stand-in server may never see it.
        pub(crate) static ABORTIVE_CLOSES: std::cell::Cell<usize> =
            const { std::cell::Cell::new(0) };
    }

    pub(crate) fn abortive_closes() -> usize {
        ABORTIVE_CLOSES.with(|n| n.get())
    }

    #[test]
    fn an_abortive_close_resets_the_server_side() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        // Accept first: see `ABORTIVE_CLOSES`.
        let (mut accepted, _) = listener.accept().unwrap();
        accepted
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        assert!(close_abortively(&client));
        drop(client);
        let err = accepted.read(&mut [0u8; 1]).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::ConnectionReset);

        // A plain close is graceful: the server reads end of stream.
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut accepted, _) = listener.accept().unwrap();
        drop(client);
        assert_eq!(accepted.read(&mut [0u8; 1]).unwrap(), 0);
    }

    #[test]
    fn the_shutdown_nudge_lets_the_server_close_first() {
        let dir = tmp_dir("nudge");
        let (server, _rx) = serve(&dir, "docxy-nudge").unwrap();
        let port = server.port();
        server.shutdown.store(true, Ordering::SeqCst);
        assert!(nudge_acceptor(port), "the acceptor closed its side first");
        // The acceptor has ended, so its listener is closed.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while TcpStream::connect(("127.0.0.1", port)).is_ok() {
            assert!(
                std::time::Instant::now() < deadline,
                "the listener still accepts after shutdown"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn instance_name_is_the_pane_id_inside_agwinterm_else_the_pid() {
        assert_eq!(
            instance_name_from("docxy", Some("abc-1"), 42),
            "docxy-abc-1"
        );
        assert_eq!(instance_name_from("docxy", None, 42), "docxy-42");
        assert_eq!(instance_name_from("docxy", Some(""), 42), "docxy-42");
    }

    #[test]
    fn mint_token_is_256_bits_of_hex_and_unique() {
        let a = mint_token();
        let b = mint_token();
        assert_eq!(a.len(), 64, "32 random bytes → 64 hex chars");
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        // Two mints from the OS CSPRNG must not collide (the old derivation
        // could, when pid/port/start-time repeated). M1.
        assert_ne!(a, b);
    }

    #[test]
    fn constant_time_eq_accepts_only_identical() {
        assert!(constant_time_eq("deadbeef", "deadbeef"));
        assert!(!constant_time_eq("deadbeef", "deadbee0")); // same length, differs
        assert!(!constant_time_eq("deadbeef", "dead")); // length mismatch
        assert!(!constant_time_eq("", "x"));
        assert!(constant_time_eq("", ""));
    }

    /// Drive the consumer side on a detached background thread: echo the verb
    /// back as the result, or error on `verb == "boom"`. Detached (not joined) so
    /// a still-open client socket — which keeps a connection thread, and thus a
    /// `tx`, alive — can never deadlock the test on `rx`.
    fn spawn_echo_consumer(rx: Receiver<Request>) {
        std::thread::spawn(move || {
            for req in rx {
                if req.verb == "boom" {
                    req.reply_err("kaboom");
                } else {
                    let verb = req.verb.clone();
                    let n = req.arg("n").and_then(Json::as_i64).unwrap_or(0);
                    req.reply_ok(Json::obj(vec![
                        ("verb", Json::Str(verb)),
                        ("n", Json::Num(n as f64)),
                    ]));
                }
            }
        });
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ctlcore_test_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// Send one request line, read one reply line.
    fn roundtrip(port: u16, line: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(line.as_bytes()).unwrap();
        s.write_all(b"\n").unwrap();
        let mut reader = BufReader::new(s);
        let mut reply = String::new();
        reader.read_line(&mut reply).unwrap();
        reply.trim().to_string()
    }

    #[test]
    fn discovery_file_written_and_removed_on_drop() {
        let dir = tmp_dir("discovery");
        let (server, rx) = serve(&dir, "docxy-abc").unwrap();
        let path = server.discovery_path().to_path_buf();
        assert!(path.exists());
        let doc = Json::parse(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(doc.get_str("instance"), Some("docxy-abc"));
        assert_eq!(
            doc.get("port").unwrap().as_i64(),
            Some(server.port() as i64)
        );
        assert_eq!(doc.get_str("token"), Some(server.token()));
        drop(rx);
        drop(server);
        assert!(!path.exists(), "discovery file removed on drop");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The discovery file holds the token: only its owner may read it, and
    /// only its owner may list the directory (#2327), even when the
    /// directory was made earlier with a wider mode.
    #[cfg(unix)]
    #[test]
    fn discovery_file_and_directory_are_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tmp_dir("private");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let (server, rx) = serve(&dir, "docxy-private").unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(server.discovery_path()), 0o600);
        assert_eq!(mode(&dir), 0o700);
        drop(rx);
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn happy_path_request_response_with_token() {
        let dir = tmp_dir("happy");
        let (server, rx) = serve(&dir, "docxy-1").unwrap();
        spawn_echo_consumer(rx);
        let line = format!(
            "{{\"token\":\"{}\",\"verb\":\"doc.read\",\"args\":{{\"n\":5}},\"id\":9}}",
            server.token()
        );
        let reply = roundtrip(server.port(), &line);
        assert_eq!(
            reply,
            "{\"ok\":true,\"result\":{\"verb\":\"doc.read\",\"n\":5},\"id\":9}"
        );
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn error_reply_is_marked_not_ok() {
        let dir = tmp_dir("boom");
        let (server, rx) = serve(&dir, "docxy-2").unwrap();
        spawn_echo_consumer(rx);
        let line = format!("{{\"token\":\"{}\",\"verb\":\"boom\"}}", server.token());
        let reply = roundtrip(server.port(), &line);
        assert_eq!(reply, "{\"ok\":false,\"error\":\"kaboom\"}");
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bad_token_is_rejected_before_reaching_the_consumer() {
        let dir = tmp_dir("auth");
        let (server, rx) = serve(&dir, "docxy-3").unwrap();
        spawn_echo_consumer(rx);
        let reply = roundtrip(
            server.port(),
            "{\"token\":\"wrong\",\"verb\":\"doc.read\",\"id\":1}",
        );
        assert_eq!(
            reply,
            "{\"ok\":false,\"error\":\"unauthorized: bad or missing token\",\"id\":1}"
        );
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_json_yields_an_error_line() {
        let dir = tmp_dir("malformed");
        let (server, rx) = serve(&dir, "docxy-4").unwrap();
        spawn_echo_consumer(rx);
        let reply = roundtrip(server.port(), "not json");
        assert!(reply.starts_with("{\"ok\":false,\"error\":\"invalid json:"));
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_sweeps_dead_discovery_files_but_keeps_live_ones() {
        let dir = tmp_dir("sweep");
        std::fs::create_dir_all(&dir).unwrap();
        // A live server whose file must survive the sweep.
        let (alive, _rx) = serve(&dir, "docxy-alive").unwrap();
        // A stale record pointing at a port nobody is listening on.
        let dead_port = {
            let l = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            l.local_addr().unwrap().port() // freed when `l` drops at block end
        };
        let stale = dir.join("docxy-dead.json");
        std::fs::write(
            &stale,
            format!(
                "{{\"instance\":\"docxy-dead\",\"port\":{dead_port},\"token\":\"x\",\"pid\":1}}"
            ),
        )
        .unwrap();
        // A second server starting up runs the sweep, closing its probe of the
        // live one abortively.
        let before = abortive_closes();
        let (fresh, _rx2) = serve(&dir, "docxy-fresh").unwrap();
        assert_eq!(
            abortive_closes() - before,
            1,
            "the live server's probe aborts"
        );
        assert!(!stale.exists(), "dead discovery file swept");
        assert!(alive.discovery_path().exists(), "live server's file kept");
        assert!(fresh.discovery_path().exists());
        drop(alive);
        drop(fresh);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn multiple_requests_on_one_connection() {
        let dir = tmp_dir("multi");
        let (server, rx) = serve(&dir, "docxy-5").unwrap();
        spawn_echo_consumer(rx);
        let mut s = TcpStream::connect(("127.0.0.1", server.port())).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let tok = server.token();
        for i in 0..3 {
            s.write_all(
                format!(
                    "{{\"token\":\"{tok}\",\"verb\":\"v\",\"args\":{{\"n\":{i}}},\"id\":{i}}}\n"
                )
                .as_bytes(),
            )
            .unwrap();
        }
        let mut reader = BufReader::new(s);
        for i in 0..3 {
            let mut reply = String::new();
            reader.read_line(&mut reply).unwrap();
            assert_eq!(
                reply.trim(),
                format!("{{\"ok\":true,\"result\":{{\"verb\":\"v\",\"n\":{i}}},\"id\":{i}}}")
            );
        }
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
