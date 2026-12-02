//! Starting a sandboxed instance of the suite, and stopping it again.
//!
//! A script says `open fixtures/basic.xlsx`, not "attach to whatever is
//! running": a case that ran against an instance somebody had already been
//! clicking in would be testing that instance's history, not the app. So the
//! runner starts its own, in a config root that exists for this run only.
//!
//! ## The isolation is the app's to enforce, not this module's
//!
//! [`launch`] sets `DOCXY_CONFIG_DIR` to a throwaway directory and passes
//! `--harness`; `suite/docxy/src/harness.rs`'s `gate` is what refuses to start
//! if those two disagree, and it refuses in the process that would do the
//! damage. This side sets the variable and then trusts the refusal — a check
//! here as well would be a second opinion that can drift from the first.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// The environment variable the suite reads its sandbox config root from.
pub const CONFIG_DIR_ENV: &str = "DOCXY_CONFIG_DIR";

/// The flag that turns the control server on.
pub const HARNESS_FLAG: &str = "--harness";

/// The variable naming one more format plugin directory, which the suite
/// reads besides `<config root>/docxy/plugins`. A harness instance never
/// inherits it: the only plugins it loads are the sandbox's own, which a
/// script's `plugin` lines put there ([`install_plugins`]).
pub const PLUGIN_DIR_ENV: &str = "YPPX_PLUGIN_DIR";

/// The folder a harness instance of the suite reads its extension plugins
/// from, in place of `<exe dir>/plugins` (#2330). Every launch sets it to the
/// sandbox's own [`ext_plugins_dir`] and never passes the parent's on, so a
/// sweep case loads exactly the plugins its `ext-plugin` lines name, and none
/// from beside the suite it runs.
pub const EXT_PLUGIN_DIR_ENV: &str = "DOCXY_EXT_PLUGIN_DIR";

/// The binary's name on this platform.
pub fn exe_name() -> &'static str {
    if cfg!(windows) { "suite.exe" } else { "suite" }
}

/// Where a built `suite` might be, given the repository roots to look under.
///
/// Release first: it is what ships, and the suite's dev profile (every crate
/// at `opt-level = 2` since #2330, with debug assertions) is still slower to
/// wait on frames with, so release is worth preferring when both exist. Pure, so the search order
/// is a unit test rather than something you discover by not having a build.
pub fn candidate_exes(roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in roots {
        for profile in ["release", "debug"] {
            out.push(
                root.join("suite")
                    .join("target")
                    .join(profile)
                    .join(exe_name()),
            );
            out.push(root.join("target").join(profile).join(exe_name()));
        }
    }
    out
}

/// The roots [`find_suite`] looks under: where this crate was built from (so a
/// `cargo run -p uiharness` finds the sibling workspace's build), and the
/// working directory.
fn default_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    if let Some(repo) = manifest.parent() {
        roots.push(repo.to_path_buf());
    }
    if let Ok(cwd) = std::env::current_dir() {
        if !roots.contains(&cwd) {
            roots.push(cwd);
        }
    }
    roots
}

/// Find a built `suite`: what the caller named, else `UIHARNESS_SUITE`, else
/// the first of [`candidate_exes`] that is there.
///
/// ⚠️ The path is made absolute before it is handed over. The child is
/// started with the sandbox as its working directory, so a relative program
/// path would be looked up there instead of against this process (#975) —
/// `absolute` rather than `canonicalize`, which returns a `\\?\` verbatim
/// path.
pub fn find_suite(explicit: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(p) = explicit {
        return if p.is_file() {
            std::path::absolute(p).map_err(|e| format!("{}: {e}", p.display()))
        } else {
            Err(format!("{}: not a file", p.display()))
        };
    }
    if let Some(v) = std::env::var_os("UIHARNESS_SUITE") {
        let p = PathBuf::from(v);
        return if p.is_file() {
            std::path::absolute(&p).map_err(|e| format!("UIHARNESS_SUITE={}: {e}", p.display()))
        } else {
            Err(format!("UIHARNESS_SUITE={}: not a file", p.display()))
        };
    }
    let tried = candidate_exes(&default_roots());
    for p in &tried {
        if p.is_file() {
            return Ok(p.clone());
        }
    }
    Err(format!(
        "no built {} found; build it with `cargo build --release --manifest-path \
         suite/Cargo.toml`, or point --suite at one. Looked in:\n{}",
        exe_name(),
        tried
            .iter()
            .map(|p| format!("  {}", p.display()))
            .collect::<Vec<_>>()
            .join("\n")
    ))
}

/// A running sandboxed instance. Dropping it kills the process: a case that
/// panicked half way through must not leave a window on the desktop — and
/// for a desktop launch, must not leave one running on a desktop nobody can
/// see to close it.
pub struct Launched {
    proc_: Proc,
    sandbox: PathBuf,
    exe: PathBuf,
    /// Where the desktop launch sent the child's stdout and stderr, so
    /// [`Launched::exited`] can quote the tail — a refusal from the
    /// isolation gate is written there and is the one message a caller most
    /// needs to see. `None` on the plain path, which inherits stdio.
    output_log: Option<PathBuf>,
    /// Set by [`Launched::detach`]: the drop guard stops killing it.
    detached: bool,
}

/// The launched process, as either launcher leaves it: a std [`Child`], or
/// the raw handle `CreateProcessW` reports — the only API that can name a
/// desktop for the child. The child's thread handle is closed right after
/// the spawn, so only what these methods need is kept.
enum Proc {
    Std(Child),
    #[cfg(windows)]
    Raw {
        process: OwnedProcess,
        pid: u32,
    },
}

/// An owned process handle from `CreateProcessW`, so `Launched` stays
/// `Send + Sync` on Windows exactly as it was around the std `Child` — a
/// property of the public type the desktop mode must not change. The raw
/// value never escapes: `Proc`'s drop and `Launched`'s kill path are the
/// only users, and they close it.
#[cfg(windows)]
#[derive(Clone, Copy)]
struct OwnedProcess(windows::Win32::Foundation::HANDLE);

// SAFETY: the handle is owned and closed exactly once, by `Proc`'s drop or
// `Launched`'s kill path, so it is valid for every call made through a
// borrow. Both uses are system calls that take the handle by value; sharing
// them across threads cannot race a close, because a borrow cannot outlive
// the owner that closes it.
#[cfg(windows)]
unsafe impl Send for OwnedProcess {}
#[cfg(windows)]
unsafe impl Sync for OwnedProcess {}

impl Proc {
    fn id(&self) -> u32 {
        match self {
            Proc::Std(child) => child.id(),
            #[cfg(windows)]
            Proc::Raw { pid, .. } => *pid,
        }
    }

    /// Whether it has gone, and how: its status's Display is what
    /// [`Launched::exited`] puts after the exe path.
    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        match self {
            Proc::Std(child) => child.try_wait(),
            #[cfg(windows)]
            Proc::Raw { process, .. } => {
                use windows::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
                use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};

                // SAFETY: `process` is a live handle this variant owns until
                // `Drop`.
                let waited = unsafe { WaitForSingleObject(process.0, 0) };
                if waited == WAIT_TIMEOUT {
                    return Ok(None);
                }
                if waited != WAIT_OBJECT_0 {
                    return Err(std::io::Error::other(format!(
                        "WaitForSingleObject on the suite process: {waited:?}"
                    )));
                }
                // SAFETY: the wait says the process has gone; `code` is
                // written on success.
                let mut code = 0u32;
                unsafe { GetExitCodeProcess(process.0, &mut code) }
                    .map_err(|e| std::io::Error::other(format!("GetExitCodeProcess: {e}")))?;
                use std::os::windows::process::ExitStatusExt;
                Ok(Some(std::process::ExitStatus::from_raw(code)))
            }
        }
    }

    fn kill(&mut self) -> std::io::Result<()> {
        match self {
            Proc::Std(child) => child.kill(),
            #[cfg(windows)]
            Proc::Raw { process, .. } => {
                use windows::Win32::System::Threading::TerminateProcess;

                // SAFETY: `process` is a live handle this variant owns until
                // `Drop`; any exit code does, `1` says the kill did it.
                unsafe { TerminateProcess(process.0, 1) }
                    .map_err(|e| std::io::Error::other(format!("TerminateProcess: {e}")))
            }
        }
    }

    /// Wait until it has gone, for the path that just killed it. The result
    /// is checked: INFINITE cannot time out, but a failed wait (a
    /// `TerminateProcess` that failed leaves the process alive) must read as
    /// an error, not as success — the callers only wait after a successful
    /// kill, and a hang here would hang them.
    fn wait(&mut self) -> std::io::Result<()> {
        match self {
            Proc::Std(child) => child.wait().map(|_| ()),
            #[cfg(windows)]
            Proc::Raw { process, .. } => {
                use windows::Win32::Foundation::WAIT_OBJECT_0;
                use windows::Win32::System::Threading::{INFINITE, WaitForSingleObject};

                // SAFETY: `process` is a live handle this variant owns until
                // `Drop`.
                let waited = unsafe { WaitForSingleObject(process.0, INFINITE) };
                if waited == WAIT_OBJECT_0 {
                    Ok(())
                } else {
                    Err(std::io::Error::last_os_error())
                }
            }
        }
    }
}

#[cfg(windows)]
impl Drop for Proc {
    fn drop(&mut self) {
        if let Proc::Raw { process, .. } = self {
            use windows::Win32::Foundation::CloseHandle;

            // SAFETY: the handle is ours and `Drop` runs exactly once.
            unsafe {
                let _ = CloseHandle(process.0);
            }
        }
    }
}

impl Launched {
    /// The throwaway config root this instance was given.
    pub fn sandbox(&self) -> &Path {
        &self.sandbox
    }

    /// Where it publishes its control socket.
    pub fn ctl_dir(&self) -> PathBuf {
        crate::driver::control_dir(&self.sandbox)
    }

    pub fn exe(&self) -> &Path {
        &self.exe
    }

    pub fn pid(&self) -> u32 {
        self.proc_.id()
    }

    /// Whether it has already exited, and with what — the answer to "why did
    /// the connect time out". With a desktop launch, the output log's tail
    /// follows, so the cause stays visible although stdio no longer points
    /// at the caller's terminal.
    pub fn exited(&mut self) -> Option<String> {
        let mut msg = match self.proc_.try_wait() {
            Ok(Some(status)) => Some(format!("{} exited: {status}", self.exe.display())),
            Ok(None) => None,
            Err(e) => Some(format!("{}: {e}", self.exe.display())),
        };
        if let (Some(msg), Some(log)) = (msg.as_mut(), self.output_log.as_ref()) {
            if let Ok(text) = std::fs::read_to_string(log) {
                if !text.is_empty() {
                    let tail = text
                        .lines()
                        .rev()
                        .take(20)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect::<Vec<_>>()
                        .join("\n");
                    msg.push_str(&format!(
                        "\n--- {} (last 20 lines) ---\n{tail}",
                        log.display()
                    ));
                }
            }
        }
        msg
    }

    /// Wait up to `timeout` for it to exit by itself (#1226: a window closed
    /// through the OS ends the run), and say how. `Err` when it is still
    /// running at the deadline, which leaves it to the drop guard.
    pub fn wait_exit(
        &mut self,
        timeout: std::time::Duration,
    ) -> Result<std::process::ExitStatus, String> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match self.proc_.try_wait() {
                Ok(Some(status)) => return Ok(status),
                Ok(None) => {}
                Err(e) => return Err(format!("{}: {e}", self.exe.display())),
            }
            if std::time::Instant::now() >= deadline {
                return Err(format!(
                    "{} still running after {timeout:?}",
                    self.exe.display()
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// Take charge of a suite started some other way — a test that must spawn
    /// it with an environment [`launch`] would never pass — so it gets the same
    /// drop guard and [`Launched::shutdown`].
    pub fn adopt(child: Child, exe: &Path, sandbox: &Path) -> Launched {
        Launched {
            proc_: Proc::Std(child),
            sandbox: sandbox.to_path_buf(),
            exe: exe.to_path_buf(),
            output_log: None,
            detached: false,
        }
    }

    /// Leave it running: `--keep`, for working out by hand why a case failed
    /// against the window it failed on.
    pub fn detach(mut self) {
        self.detached = true;
    }

    /// Ask it to quit, and wait a little for it to go. Falls back to killing
    /// it: a hung instance must not hold the run open.
    pub fn shutdown(mut self, driver: Option<&crate::Driver>) {
        if let Some(d) = driver {
            let _ = d.call("quit", ctlcore::json::Json::Obj(Vec::new()));
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if matches!(self.proc_.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        // Only a successful kill is waited on: a failed kill leaves the
        // process alive, and an INFINITE wait for a live process would hang
        // the run exactly as a hung instance would have.
        if self.proc_.kill().is_ok() {
            let _ = self.proc_.wait();
        }
    }
}

impl Drop for Launched {
    fn drop(&mut self) {
        if !self.detached && matches!(self.proc_.try_wait(), Ok(None)) {
            // See `shutdown`: wait only when the kill landed.
            if self.proc_.kill().is_ok() {
                let _ = self.proc_.wait();
            }
        }
    }
}

/// Start `exe` with the harness on and its config root in `sandbox`.
///
/// `exe` must be absolute, as [`find_suite`] returns it, because the child's
/// working directory is the sandbox (#975).
///
/// The sandbox is created if it is not there. `open` is left to the script:
/// passing the file on the command line would work too, but then half a case's
/// setup would live in the runner and half in the script.
pub fn launch(exe: &Path, sandbox: &Path) -> Result<Launched, String> {
    launch_with_env(exe, sandbox, std::env::vars_os())
}

/// [`launch`] with the environment the child is built from spelled out, for a
/// test that starts the suite as if from an agwinterm pane.
pub fn launch_with_env(
    exe: &Path,
    sandbox: &Path,
    parent: impl IntoIterator<Item = (OsString, OsString)>,
) -> Result<Launched, String> {
    std::fs::create_dir_all(sandbox).map_err(|e| format!("{}: {e}", sandbox.display()))?;
    // ⚠️ Absolute before it is handed over. The app resolves a relative
    // `DOCXY_CONFIG_DIR` against its own working directory, which is the
    // sandbox itself — so a relative `--run target/…` would send the child
    // looking for its config root *inside* the config root, and the control
    // socket would be published somewhere this side never looks. `absolute`
    // rather than `canonicalize`, which returns a `\\?\` verbatim path.
    let sandbox =
        std::path::absolute(sandbox).map_err(|e| format!("{}: {e}", sandbox.display()))?;
    let child = command(exe, &sandbox, parent)
        .spawn()
        .map_err(|e| format!("{}: {e}", exe.display()))?;
    Ok(Launched {
        proc_: Proc::Std(child),
        sandbox,
        exe: exe.to_path_buf(),
        output_log: None,
        detached: false,
    })
}

/// [`launch`]'s desktop mode (#722): start the suite on `desktop`, a Win32
/// desktop that is never switched in, so its window cannot take the user's
/// keyboard. A child inherits the *process's* desktop, not the calling
/// thread's, so this goes through `CreateProcessW` with
/// `STARTUPINFOW.lpDesktop` — `std::process::Command` cannot name one. The
/// instance's stdout and stderr go to `<sandbox>/suite-output.log`, so a
/// refusal from the isolation gate is filed rather than lost; the caller's
/// thread must attach to the desktop ([`crate::desktop::Desktop`]) for
/// captures to find the window. Off Windows this is the same error
/// [`Desktop::create`] gives: a separate desktop is Windows-only.
///
/// `exe` must be absolute, as [`find_suite`] returns it, because the child's
/// working directory is the sandbox (#975).
///
/// [`Desktop::create`]: crate::desktop::Desktop::create
pub fn launch_on_desktop(
    exe: &Path,
    sandbox: &Path,
    desktop: &crate::desktop::Desktop,
) -> Result<Launched, String> {
    launch_on_desktop_with_env(exe, sandbox, desktop, std::env::vars_os())
}

/// [`launch_on_desktop`] with the environment the child is built from
/// spelled out, for a test that starts the suite as if from an agwinterm
/// pane. Off Windows a separate desktop is an error, not a silent fallback.
#[cfg(windows)]
pub fn launch_on_desktop_with_env(
    exe: &Path,
    sandbox: &Path,
    desktop: &crate::desktop::Desktop,
    parent: impl IntoIterator<Item = (OsString, OsString)>,
) -> Result<Launched, String> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation};
    use windows::Win32::System::Threading::{
        CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW,
        DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT,
        InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
        PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES,
        STARTUPINFOEXW, STARTUPINFOW, UpdateProcThreadAttribute,
    };
    use windows::core::{PCWSTR, PWSTR};

    std::fs::create_dir_all(sandbox).map_err(|e| format!("{}: {e}", sandbox.display()))?;
    // ⚠️ Absolute before it is handed over, for the reason `launch_with_env`
    // gives — and because the environment block below carries it verbatim.
    let sandbox =
        std::path::absolute(sandbox).map_err(|e| format!("{}: {e}", sandbox.display()))?;
    let log_path = sandbox.join("suite-output.log");
    let log =
        std::fs::File::create(&log_path).map_err(|e| format!("{}: {e}", log_path.display()))?;
    // The handle must survive the hand-over: `bInheritHandles = true` plus
    // STARTF_USESTDHANDLES is what retargets the child's stdio at the log.
    let log_handle = HANDLE(log.as_raw_handle());
    // SAFETY: the handle belongs to `log`, which outlives the call.
    unsafe { SetHandleInformation(log_handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT) }
        .map_err(|e| format!("{}: {e}", log_path.display()))?;

    let wide =
        |s: &std::ffi::OsStr| -> Vec<u16> { s.encode_wide().chain(std::iter::once(0)).collect() };
    let exe_wide = wide(exe.as_os_str());
    let mut cmdline = wide(std::ffi::OsStr::new(&command_line(exe)));
    let cwd = wide(sandbox.as_os_str());
    let desktop_name = wide(std::ffi::OsStr::new(desktop.name()));
    let env_block = environment_block(&child_env(&sandbox, parent));

    let si = STARTUPINFOW {
        // With EXTENDED_STARTUPINFO_PRESENT the kernel reads `cb` as the
        // size of the EX struct this lands in.
        cb: std::mem::size_of::<STARTUPINFOEXW>() as u32,
        lpDesktop: PWSTR(desktop_name.as_ptr() as *mut u16),
        dwFlags: STARTF_USESTDHANDLES,
        hStdInput: HANDLE::default(),
        hStdOutput: log_handle,
        hStdError: log_handle,
        ..Default::default()
    };
    // Inherit exactly the log handle, not every inheritable handle this
    // process happens to hold: a bare `bInheritHandles = true` would let a
    // kept (or crashed) suite hold the caller's pipe end open, and
    // `run --desktop --keep | tail` would then outlive the harness without
    // ever letting the pipe close. The plain launch path inherits whatever
    // its own spawn held — pre-existing, and out of scope here. And the
    // window between SetHandleInformation and the spawn is not serialised
    // against a concurrent std spawn on another thread, which could then
    // inherit a stray handle on the log: harmless — the same file the
    // suite writes anyway.
    let mut attr_size = 0usize;
    // SAFETY: the NULL-list call is the documented size query; its failure
    // is expected and leaves the required size in `attr_size`.
    unsafe {
        let _ = InitializeProcThreadAttributeList(None, 1, None, &mut attr_size);
    }
    let mut attr_buf = vec![0u8; attr_size];
    let attr_list = LPPROC_THREAD_ATTRIBUTE_LIST(attr_buf.as_mut_ptr().cast());
    // SAFETY: `attr_list` points at `attr_buf` (`attr_size` bytes from the
    // size query). On failure nothing was initialized, so there is no list
    // to delete; `log` closes with this scope.
    unsafe { InitializeProcThreadAttributeList(Some(attr_list), 1, None, &mut attr_size) }
        .map_err(|e| format!("{}: InitializeProcThreadAttributeList: {e}", exe.display()))?;
    let mut inherit = [log_handle];
    let siex = STARTUPINFOEXW {
        StartupInfo: si,
        lpAttributeList: attr_list,
    };
    let mut pi = PROCESS_INFORMATION::default();
    let spawned = (|| -> Result<(), String> {
        // SAFETY: `attr_list` is initialized; the attribute value names the
        // one inheritable handle and `inherit` lives until the spawn.
        unsafe {
            UpdateProcThreadAttribute(
                attr_list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                Some(inherit.as_mut_ptr().cast()),
                std::mem::size_of_val(&inherit),
                None,
                None,
            )
        }
        .map_err(|e| format!("{}: UpdateProcThreadAttribute: {e}", exe.display()))?;
        // SAFETY: every pointer is a live NUL-terminated buffer above; the
        // environment block is sorted and double-NUL-terminated as
        // CREATE_UNICODE_ENVIRONMENT requires; the attribute list restricts
        // inheritance to `inherit`, the log handle.
        unsafe {
            CreateProcessW(
                PCWSTR(exe_wide.as_ptr()),
                Some(PWSTR(cmdline.as_mut_ptr())),
                None,
                None,
                true,
                CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                Some(env_block.as_ptr().cast()),
                PCWSTR(cwd.as_ptr()),
                &siex.StartupInfo,
                &mut pi,
            )
        }
        .map_err(|e| format!("{}: {e}", exe.display()))
    })();
    // SAFETY: `attr_list` was initialized above and is deleted exactly once.
    unsafe { DeleteProcThreadAttributeList(attr_list) };
    spawned?;
    // The child's thread is of no use; the process handle lives in `Proc`.
    // SAFETY: `pi.hThread` is a handle we own from the successful spawn.
    unsafe {
        let _ = windows::Win32::Foundation::CloseHandle(pi.hThread);
    }
    // The child holds its own inherited copy; this side is done with it.
    drop(log);
    Ok(Launched {
        proc_: Proc::Raw {
            process: OwnedProcess(pi.hProcess),
            pid: pi.dwProcessId,
        },
        sandbox,
        exe: exe.to_path_buf(),
        output_log: Some(log_path),
        detached: false,
    })
}

/// Off Windows, [`launch_on_desktop_with_env`] is where the Windows-only
/// error is raised: a separate desktop is Windows-only.
#[cfg(not(windows))]
pub fn launch_on_desktop_with_env(
    exe: &Path,
    sandbox: &Path,
    desktop: &crate::desktop::Desktop,
    parent: impl IntoIterator<Item = (OsString, OsString)>,
) -> Result<Launched, String> {
    let _ = (exe, sandbox, desktop, parent.into_iter());
    Err("--desktop: a separate desktop is Windows-only".to_string())
}

/// Whether the child keeps the parent's variable `name`: everything but the
/// agwinterm variables ([`is_terminal_integration_var`]), [`PLUGIN_DIR_ENV`]
/// and [`EXT_PLUGIN_DIR_ENV`], in any case.
fn kept_from_parent(name: &std::ffi::OsStr) -> bool {
    !is_terminal_integration_var(name)
        && !name.eq_ignore_ascii_case(PLUGIN_DIR_ENV)
        && !name.eq_ignore_ascii_case(EXT_PLUGIN_DIR_ENV)
}

/// Whether `name` is one of the variables agwinterm sets in its panes
/// (`AGWINTERM_SESSION_ID`, `AGWINTERM_PIPE`, …, and bare `AGWINTERM`). A
/// prefix rather than a list: agwinterm keeps adding them. ASCII
/// case-insensitive, as Windows environment names are.
pub fn is_terminal_integration_var(name: &std::ffi::OsStr) -> bool {
    const PREFIX: &[u8] = b"AGWINTERM";
    let name = name.as_encoded_bytes();
    name.len() >= PREFIX.len() && name[..PREFIX.len()].eq_ignore_ascii_case(PREFIX)
}

/// The environment the desktop launch hands the child, as a list
/// [`environment_block`] can serialize: `parent` without the agwinterm
/// variables ([`is_terminal_integration_var`]), without [`PLUGIN_DIR_ENV`]
/// or [`EXT_PLUGIN_DIR_ENV`] and without any existing
/// `DOCXY_CONFIG_DIR` — Windows names are case-insensitive, so the override
/// must replace whatever case the parent used, never add a second entry —
/// plus one [`CONFIG_DIR_ENV`] pointing at `sandbox` and one
/// [`EXT_PLUGIN_DIR_ENV`] pointing at its [`ext_plugins_dir`]. Hidden `=C:`-style
/// entries pass through byte-faithfully, as the plain launch path keeps
/// them.
pub fn child_env(
    sandbox: &Path,
    parent: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = parent
        .into_iter()
        .filter(|(name, _)| kept_from_parent(name))
        .filter(|(name, _)| !name.eq_ignore_ascii_case(CONFIG_DIR_ENV))
        .collect();
    env.push((
        OsString::from(CONFIG_DIR_ENV),
        sandbox.as_os_str().to_os_string(),
    ));
    env.push((
        OsString::from(EXT_PLUGIN_DIR_ENV),
        ext_plugins_dir(sandbox).into_os_string(),
    ));
    env
}

/// The case fold this sorts environment names by, applied to one UTF-16
/// unit: only ASCII `a-z` fold; every other unit compares as-is. That is an
/// approximation — Windows' own sort and std's fold non-ASCII letters too —
/// exact for ASCII names, which is what environment variables are in
/// practice.
#[cfg(windows)]
fn upper(unit: &u16) -> u16 {
    match unit {
        0x61..=0x7a => unit - 0x20, // 'a'..='z'
        _ => *unit,
    }
}

/// The file a format plugin named `name` (`yppx_fixture`) is built as: the
/// platform's library prefix and extension around it (`yppx_fixture.dll`,
/// `libyppx_fixture.so`, `libyppx_fixture.dylib`).
pub fn built_plugin_name(name: &str) -> String {
    use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
    format!("{DLL_PREFIX}{name}{DLL_SUFFIX}")
}

/// Ask the suite started in `sandbox` for the Start screen (no tab, the
/// File > New page) instead of the sample document (#806): a marker file in its
/// config root, which a harness instance reads once at start. The same
/// sandbox route as [`install_plugins`], so nothing travels in the environment
/// and a product run has no way to see it.
pub fn request_start_screen(sandbox: &Path) -> Result<(), String> {
    let marker = sandbox.join("docxy").join("start-screen");
    if let Some(dir) = marker.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&marker, b"").map_err(|e| format!("{}: {e}", marker.display()))
}

/// Ask the suite started in `sandbox` to draw Mail tabs with its test
/// extension (#1873): a marker file in its config root, read once at start
/// by a harness instance only, as [`request_start_screen`]'s is. With
/// `ribbon` the marker reads `ribbon` and the extension describes its ribbon
/// to the suite (#1870); otherwise it is empty.
pub fn request_ext_fixture(sandbox: &Path, ribbon: bool) -> Result<(), String> {
    let marker = sandbox.join("docxy").join("ext-fixture");
    if let Some(dir) = marker.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let body: &[u8] = if ribbon { b"ribbon" } else { b"" };
    std::fs::write(&marker, body).map_err(|e| format!("{}: {e}", marker.display()))
}

/// Where the suite started in `sandbox` reads `editor`'s help manual from
/// (#1855): its config root's `docxy/manual/<editor>`. A harness instance
/// reads a manual from nowhere else.
pub fn manual_dir(sandbox: &Path, editor: &str) -> PathBuf {
    sandbox.join("docxy").join("manual").join(editor)
}

/// Copy each `manual <editor> <dir>` bundle (`dir` relative to `base`, the
/// script's directory) into [`manual_dir`], the whole tree.
pub fn install_manuals(
    sandbox: &Path,
    manuals: &[crate::script::Manual],
    base: &Path,
) -> Result<(), String> {
    for m in manuals {
        let from = base.join(&m.dir);
        if !from.is_dir() {
            return Err(format!(
                "manual {}: {} is not a directory",
                m.editor,
                from.display()
            ));
        }
        copy_tree(&from, &manual_dir(sandbox, &m.editor))?;
    }
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
    let entries = std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {e}", from.display()))?;
        let path = entry.path();
        let target = to.join(entry.file_name());
        if path.is_dir() {
            copy_tree(&path, &target)?;
        } else {
            std::fs::copy(&path, &target)
                .map_err(|e| format!("{} -> {}: {e}", path.display(), target.display()))?;
        }
    }
    Ok(())
}

/// Where the suite started in `sandbox` loads format plugins from: its
/// config root's `docxy/plugins`.
pub fn plugins_dir(sandbox: &Path) -> PathBuf {
    sandbox.join("docxy").join("plugins")
}

/// The built format plugin `name` in `dir` (the directory the harness runs
/// from, where `cargo build -p plugin_fixture` puts the fixture beside it).
pub fn find_plugin(name: &str, dir: &Path) -> Result<PathBuf, String> {
    let built = dir.join(built_plugin_name(name));
    if built.is_file() {
        Ok(built)
    } else {
        Err(format!(
            "no {name} format plugin at {} — build it next to uiharness \
             (`cargo build --release -p uiharness -p plugin_fixture` for the test fixture)",
            built.display()
        ))
    }
}

/// Copy each format plugin in `names` from `dir` into the sandbox's plugin
/// directory ([`plugins_dir`]) as `<name>.<dll|so|dylib>`, the name the
/// suite's loader takes (it wants `yppx_*`, with no `lib` prefix). Done
/// before the launch: the suite loads its plugins once, at start.
pub fn install_plugins(sandbox: &Path, names: &[String], dir: &Path) -> Result<(), String> {
    if names.is_empty() {
        return Ok(());
    }
    let into = plugins_dir(sandbox);
    std::fs::create_dir_all(&into).map_err(|e| format!("{}: {e}", into.display()))?;
    for name in names {
        let built = find_plugin(name, dir)?;
        let to = into.join(format!("{name}{}", std::env::consts::DLL_SUFFIX));
        std::fs::copy(&built, &to)
            .map_err(|e| format!("{} -> {}: {e}", built.display(), to.display()))?;
    }
    Ok(())
}

/// The folder the suite started in `sandbox` loads its extension plugins
/// from ([`EXT_PLUGIN_DIR_ENV`], #2330). It need not exist: no folder is no
/// plugin.
pub fn ext_plugins_dir(sandbox: &Path) -> PathBuf {
    sandbox.join("ext-plugins")
}

/// The built extension plugin `name` (`docxy_ext_fixture`) beside the suite
/// exe `suite`: cargo puts a workspace member's dylib in the same
/// `target/<profile>/` as the exe (`libdocxy_ext_fixture.so`,
/// `docxy_ext_fixture.dll`).
pub fn find_ext_plugin(name: &str, suite: &Path) -> Result<PathBuf, String> {
    let dir = suite.parent().unwrap_or(Path::new("."));
    let built = dir.join(built_plugin_name(name));
    if built.is_file() {
        Ok(built)
    } else {
        Err(format!(
            "no {name} extension plugin at {} — build it next to the suite \
             (`cargo build --release` from suite/ builds the test fixture)",
            built.display()
        ))
    }
}

/// Copy each extension plugin in `names` from beside the suite exe `suite`
/// into the sandbox's [`ext_plugins_dir`], under its built name (the suite
/// takes `docxy_ext_*` and, off Windows, `libdocxy_ext_*`). Done before the
/// launch: the suite loads its plugins once, at start (#2330).
pub fn install_ext_plugins(sandbox: &Path, names: &[String], suite: &Path) -> Result<(), String> {
    if names.is_empty() {
        return Ok(());
    }
    let into = ext_plugins_dir(sandbox);
    std::fs::create_dir_all(&into).map_err(|e| format!("{}: {e}", into.display()))?;
    for name in names {
        let built = find_ext_plugin(name, suite)?;
        let to = into.join(built_plugin_name(name));
        std::fs::copy(&built, &to)
            .map_err(|e| format!("{} -> {}: {e}", built.display(), to.display()))?;
    }
    Ok(())
}

/// The directory this harness runs from: the workspace's `target/<profile>/`,
/// where the terminal editors and the fixture plugin are built beside it.
pub fn harness_dir() -> Result<PathBuf, String> {
    std::env::current_exe()
        .map_err(|e| format!("where this harness runs from: {e}"))?
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "this harness runs from no directory".to_string())
}

/// `env` as a `CreateProcessW` environment block: entries `name=value\0`,
/// sorted by name — ASCII case-insensitive on the UTF-16 units, with names
/// that differ only in case ordered by their exact units — then a double
/// NUL. The fold is the ASCII-only [`upper`], an approximation of the
/// ordinal case-insensitive sort Windows and std apply; it is exact for the
/// ASCII names environment variables actually have. An empty env is two
/// zero words.
#[cfg(windows)]
pub fn environment_block(env: &[(OsString, OsString)]) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;

    let mut entries: Vec<(Vec<u16>, Vec<u16>)> = env
        .iter()
        .map(|(name, value)| {
            (
                name.as_os_str().encode_wide().collect(),
                value.as_os_str().encode_wide().collect(),
            )
        })
        .collect();
    entries.sort_by(|(a, _), (b, _)| {
        a.iter()
            .map(upper)
            .cmp(b.iter().map(upper))
            .then_with(|| a.cmp(b))
    });
    let mut block = Vec::new();
    for (name, value) in &entries {
        block.extend_from_slice(name);
        block.push(u16::from(b'='));
        block.extend_from_slice(value);
        block.push(0);
    }
    // One NUL beyond the last entry's own; with no entries at all the block
    // is two zero words, which is what an empty one is.
    block.push(0);
    if entries.is_empty() {
        block.push(0);
    }
    block
}

/// The `lpCommandLine` the desktop launch hands `CreateProcessW`, as one
/// writable string: the quoted executable plus the harness flag — the
/// oracle launcher's exact shape.
pub fn command_line(exe: &Path) -> String {
    format!("\"{}\" {HARNESS_FLAG}", exe.display())
}

/// The command [`launch`] spawns. The child's environment is built from
/// `parent` (what [`launch`] passes is its own), not inherited, so what the
/// child gets is exactly what this function lets through, and the unit test
/// below can check it without depending on the terminal the tests ran from.
///
/// Everything is passed on except the agwinterm variables (#697): a harness
/// instance started from an agwinterm pane is not *in* that pane, and must not
/// name itself after it or talk to its control pipe. The suite still needs
/// `SystemRoot`, `PATH` and `TEMP`, so nothing else is dropped.
pub fn command(
    exe: &Path,
    sandbox: &Path,
    parent: impl IntoIterator<Item = (OsString, OsString)>,
) -> Command {
    let mut cmd = Command::new(exe);
    cmd.env_clear().envs(
        parent
            .into_iter()
            .filter(|(name, _)| kept_from_parent(name)),
    );
    cmd.arg(HARNESS_FLAG)
        .env(CONFIG_DIR_ENV, sandbox)
        // Its extension plugins are the sandbox's only (#2330).
        .env(EXT_PLUGIN_DIR_ENV, ext_plugins_dir(sandbox))
        // The sandbox is also the child's working directory, as a defensive
        // default: no save path falls back to `current_dir()` any more (a
        // never-saved document or workbook refuses in a harness), but anything
        // that ever writes relative to the cwd lands here rather than in the
        // repository the harness was run from.
        .current_dir(sandbox)
        // Inherited, so a refusal from the isolation gate is visible rather
        // than swallowed — it is written to stderr and is the one message a
        // caller most needs to see.
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_build_is_preferred_to_a_debug_one() {
        let root = PathBuf::from("R");
        let c = candidate_exes(std::slice::from_ref(&root));
        let release = c
            .iter()
            .position(|p| p.to_string_lossy().contains("release"));
        let debug = c.iter().position(|p| p.to_string_lossy().contains("debug"));
        assert!(release < debug, "{c:?}");
    }

    /// The suite is its own workspace, so its build lands under `suite/target`
    /// — looking only in the root workspace's `target` would never find it.
    #[test]
    fn the_sibling_workspaces_target_directory_is_searched() {
        let c = candidate_exes(&[PathBuf::from("R")]);
        assert!(
            c.contains(
                &PathBuf::from("R")
                    .join("suite")
                    .join("target")
                    .join("release")
                    .join(exe_name())
            ),
            "{c:?}"
        );
        assert!(
            c.contains(
                &PathBuf::from("R")
                    .join("target")
                    .join("debug")
                    .join(exe_name())
            ),
            "{c:?}"
        );
    }

    /// #697: the child gets `parent` without its agwinterm variables, in any
    /// case, and without dropping anything else but the plugin directory
    /// variable (its plugins are the sandbox's).
    #[test]
    fn the_agwinterm_variables_are_removed_from_the_child_and_nothing_else() {
        let parent = [
            "AGWINTERM_PIPE",
            "agwinterm_session_id",
            "AGWINTERM",
            "AGWINTERMX",
            "PATH",
            "XAGWINTERM_Y",
            "AGWINTER",
            "yppx_plugin_dir",
            "docxy_ext_plugin_dir",
        ]
        .map(|k| (OsString::from(k), OsString::from("v")));
        let cmd = command(Path::new("suite.exe"), Path::new("sandbox"), parent);
        let mut env: Vec<String> = cmd
            .get_envs()
            .map(|(k, v)| {
                assert!(v.is_some(), "{k:?} is removed rather than never passed");
                k.to_string_lossy().to_ascii_uppercase()
            })
            .collect();
        env.sort();
        assert_eq!(
            env,
            [
                "AGWINTER",
                CONFIG_DIR_ENV,
                EXT_PLUGIN_DIR_ENV,
                "PATH",
                "XAGWINTERM_Y"
            ]
        );
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), [HARNESS_FLAG]);
    }

    #[test]
    fn a_named_binary_that_is_not_there_is_reported_rather_than_searched_past() {
        let e = find_suite(Some(Path::new("no-such-suite.exe"))).unwrap_err();
        assert!(e.contains("no-such-suite.exe"), "{e}");
    }

    /// #975: a relative `--suite` path must come back absolute — the child is
    /// spawned with the sandbox as its working directory, so a relative
    /// program path would be resolved there instead of against this process.
    #[test]
    fn a_relative_named_binary_is_made_absolute() {
        let found = find_suite(Some(Path::new("Cargo.toml"))).unwrap();
        assert!(found.is_absolute(), "{found:?}");
        assert_eq!(found, std::path::absolute("Cargo.toml").unwrap());
    }

    /// The desktop launch builds its environment block itself, so the rule
    /// `command()` gets from std — parent minus the agwinterm variables, one
    /// `DOCXY_CONFIG_DIR` whatever case the parent used it in — is pinned
    /// here as a pure function. A stale `docxy_config_dir` reaching the suite
    /// would point the isolation gate's check at the wrong directory.
    #[test]
    fn the_desktop_child_env_strips_agwinterm_and_sets_one_config_dir() {
        let parent = [
            ("AGWINTERM_PIPE", "x"),
            ("docxy_config_dir", "stale"),
            ("YPPX_PLUGIN_DIR", "elsewhere"),
            ("docxy_ext_plugin_dir", "elsewhere"),
            ("=C:", r"C:\w"),
            ("PATH", "p"),
        ]
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));
        let env = child_env(Path::new("S"), parent);
        let mut names: Vec<String> = env
            .iter()
            .map(|(k, _)| k.to_string_lossy().to_ascii_uppercase())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["=C:", "DOCXY_CONFIG_DIR", "DOCXY_EXT_PLUGIN_DIR", "PATH"]
        );
        let config_dirs = env
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(CONFIG_DIR_ENV))
            .map(|(_, v)| v.clone())
            .collect::<Vec<_>>();
        assert_eq!(config_dirs, [OsString::from("S")]);
    }

    /// Windows keeps an environment block sorted by name; std sorts its own
    /// block the same way. Ours must agree: `a` sorts before `_x` only under
    /// the fold (`A` < `_`), so this fails if the fold is dropped, and the
    /// hidden `=C:` entry must survive — leading `=` and all — sorting ahead
    /// of everything (`=` < letters). Entries are NUL-separated, the block
    /// double-NUL-terminated.
    #[cfg(windows)]
    #[test]
    fn the_environment_block_is_sorted_nul_separated_and_double_terminated() {
        use std::os::windows::ffi::OsStrExt;
        let block = environment_block(&[
            (OsString::from("_x"), OsString::from("1")),
            (OsString::from("a"), OsString::from("2")),
            (OsString::from("=C:"), OsString::from(r"C:\w")),
        ]);
        let want: Vec<u16> = std::ffi::OsStr::new("=C:=C:\\w\0a=2\0_x=1\0\0")
            .encode_wide()
            .collect();
        assert_eq!(block, want);
        assert_eq!(environment_block(&[]), [0, 0]);
    }

    /// #806: the marker the suite looks for in its config root.
    #[test]
    fn a_start_screen_request_is_a_marker_in_the_sandboxs_config_root() {
        let sandbox = std::env::temp_dir().join(format!(
            "uiharness-start-screen-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&sandbox);
        request_start_screen(&sandbox).unwrap();
        assert!(sandbox.join("docxy").join("start-screen").is_file());
        let _ = std::fs::remove_dir_all(&sandbox);
    }

    /// #1873: the marker the suite looks for in its config root.
    #[test]
    fn an_ext_fixture_request_is_a_marker_in_the_sandboxs_config_root() {
        let sandbox = std::env::temp_dir().join(format!(
            "uiharness-ext-fixture-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&sandbox);
        let marker = sandbox.join("docxy").join("ext-fixture");
        request_ext_fixture(&sandbox, false).unwrap();
        assert_eq!(std::fs::read(&marker).unwrap(), b"");
        // #1870: the ribbon variant says so in the marker.
        request_ext_fixture(&sandbox, true).unwrap();
        assert_eq!(std::fs::read(&marker).unwrap(), b"ribbon");
        let _ = std::fs::remove_dir_all(&sandbox);
    }

    /// #1855: a script's `manual` lines copy the bundle's whole tree into the
    /// sandbox's `docxy/manual/<editor>`; a missing directory is named.
    #[test]
    fn manuals_are_copied_into_the_sandboxs_config_root() {
        let base = std::env::temp_dir().join(format!(
            "uiharness-manuals-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let (cases, sandbox) = (base.join("cases"), base.join("sandbox"));
        let bundle = base.join("fixture").join("word");
        std::fs::create_dir_all(bundle.join("images")).unwrap();
        std::fs::create_dir_all(&cases).unwrap();
        std::fs::write(bundle.join("contents.txt"), b"home\n").unwrap();
        std::fs::write(bundle.join("images").join("a.png"), b"png").unwrap();
        let word = crate::script::Manual {
            editor: "word".into(),
            dir: "../fixture/word".into(),
        };
        install_manuals(&sandbox, std::slice::from_ref(&word), &cases).unwrap();
        let dir = manual_dir(&sandbox, "word");
        assert_eq!(dir, sandbox.join("docxy").join("manual").join("word"));
        assert_eq!(std::fs::read(dir.join("contents.txt")).unwrap(), b"home\n");
        assert_eq!(
            std::fs::read(dir.join("images").join("a.png")).unwrap(),
            b"png"
        );
        let missing = crate::script::Manual {
            editor: "excel".into(),
            dir: "nowhere".into(),
        };
        let e = install_manuals(&sandbox, &[missing], &cases).unwrap_err();
        assert!(
            e.contains("manual excel") && e.contains("not a directory"),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A script's `plugin` lines copy the built libraries into the sandbox's
    /// `docxy/plugins` under the name the suite loads; a missing one says
    /// how to build it.
    #[test]
    fn plugins_are_copied_into_the_sandbox_under_the_loaders_name() {
        let base = std::env::temp_dir().join(format!(
            "uiharness-plugins-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let (bin, sandbox) = (base.join("bin"), base.join("sandbox"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join(built_plugin_name("yppx_a")), b"lib").unwrap();
        install_plugins(&sandbox, &[], &bin).unwrap();
        assert!(!plugins_dir(&sandbox).exists());
        install_plugins(&sandbox, &["yppx_a".into()], &bin).unwrap();
        let copied = plugins_dir(&sandbox).join(format!("yppx_a{}", std::env::consts::DLL_SUFFIX));
        assert_eq!(std::fs::read(&copied).unwrap(), b"lib");
        assert_eq!(plugins_dir(&sandbox), sandbox.join("docxy").join("plugins"));
        let e = install_plugins(&sandbox, &["yppx_missing".into()], &bin).unwrap_err();
        assert!(
            e.contains("no yppx_missing format plugin") && e.contains("plugin_fixture"),
            "{e}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `CreateProcessW` takes the command line as one writable string, the
    /// quoted exe and the flag together — the oracle launcher's exact shape.
    #[test]
    fn the_command_line_quotes_the_exe_and_passes_harness() {
        assert_eq!(
            command_line(Path::new(r"C:\a b\suite.exe")),
            r#""C:\a b\suite.exe" --harness"#
        );
    }

    /// A scratch directory per test: the suite's unit tests run on several
    /// threads in one process, so the process id alone is not unique.
    fn temp_dir(tag: &str) -> PathBuf {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("uiharness-{tag}-{}-{stamp}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The stub the `exited` tests drive: this test binary again, with a
    /// flag that makes it exit at once with a failure status. Waiting for it
    /// here keeps `exited()`'s single poll deterministic.
    fn exited_stub() -> std::process::Child {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--definitely-not-a-real-test-flag")
            .spawn()
            .unwrap();
        child.wait().unwrap();
        child
    }

    /// #722, criterion 4: when the instance exits before connecting, the
    /// `run` error must carry the tail of the desktop launch's output log —
    /// a refusal from the isolation gate is written to stderr and is the one
    /// message a caller most needs to see. The log here holds more than the
    /// 20 lines reported, so the cut is checked: the first line is absent,
    /// the last present.
    #[test]
    fn the_exited_report_carries_the_output_log_tail() {
        let dir = temp_dir("log-tail");
        let log = dir.join("suite-output.log");
        let mut text = String::new();
        for i in 0..25 {
            text.push_str(&format!("log line {i:03}\n"));
        }
        std::fs::write(&log, &text).unwrap();
        let mut app = Launched {
            proc_: Proc::Std(exited_stub()),
            sandbox: dir,
            exe: PathBuf::from("suite.exe"),
            detached: false,
            output_log: Some(log.clone()),
        };
        let msg = app.exited().expect("the stub has exited");
        assert!(msg.contains("suite.exe exited: "), "{msg}");
        assert!(
            msg.contains(&format!("--- {} (last 20 lines) ---", log.display())),
            "{msg}"
        );
        assert!(msg.contains("log line 024"), "{msg}");
        assert!(!msg.contains("log line 000"), "{msg}");
        assert!(!msg.contains("log line 004"), "{msg}");
    }

    /// Without a log — the plain launch path — `exited()` stays the one line
    /// it always was, so a desktop run cannot change what a caller of the
    /// ordinary one sees (#722, criterion 2).
    #[test]
    fn the_exited_report_without_a_log_stays_one_line() {
        let mut app = Launched {
            proc_: Proc::Std(exited_stub()),
            sandbox: temp_dir("no-log"),
            exe: PathBuf::from("suite.exe"),
            detached: false,
            output_log: None,
        };
        let msg = app.exited().expect("the stub has exited");
        assert!(msg.contains("suite.exe exited: "), "{msg}");
        assert!(!msg.contains("last 20 lines"), "{msg}");
        assert!(!msg.contains('\n'), "{msg}");
    }

    /// `Launched` was `Send + Sync` around a std `Child`; the desktop
    /// launch's raw process handle is wrapped so the public type keeps both
    /// (#722 review).
    #[test]
    fn launched_stays_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Launched>();
    }
}
