//! The PDF view's worker (#2245): every byte of a PDF is parsed, drawn and
//! read for text in a child process, `docxy --pdf-worker <file> [<ms>]`,
//! handled at the very top of `run` before any window, as the converting
//! child is (`convert_child`). A file that crashes, aborts, overflows the
//! stack or eats memory there costs a page placeholder, never the suite.
//! The child's side and the protocol's types are out of this library
//! (#2337): the child is the PDF engine's (`docxy-pdf-engine`, which the
//! host exe links and passes as `ext::Extensions::pdf`), and what both
//! sides share is `docxy-pdf-wire`'s. This is the parent's side.
//!
//! The protocol is a line of JSON per request on the child's stdin and a
//! line of JSON per answer on its stdout, a raster's pixels following their
//! line as `len` raw bytes. The child first writes a hello line; the parent
//! skips anything before it (a test binary run as the child prints its own
//! lines first). The child reads its file once and keeps one
//! `PageRenderer`; it ends at the end of its input (the suite closed it, or
//! died), or by its own watchdog when one request runs past twice its own
//! timeout (a spin the suite can no longer kill).
//!
//! The parent's [`Worker`] asks one question at a time and waits at most
//! that question's own timeout ([`Op::timeout`]); past it, or when the child
//! dies or answers nonsense, the child is killed and the next question starts a new one. [`Engine`] runs a
//! worker on a thread of its own, so the UI thread never waits on a page.
//! Unit tests and `DOCXY_CONVERT_IN_PROCESS=1` serve in this process over a
//! pipe pair ([`Spawn::InProcess`]): the same engine's `serve`, no isolation.

use super::PageText;
pub(crate) use docxy_pdf_wire::*;
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

/// A page drawn: straight-alpha BGRA rows, as gpui's `RenderImage` takes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Raster {
    pub w: u32,
    pub h: u32,
    pub bgra: Vec<u8>,
}

/// What the worker answered.
#[derive(Clone, Debug)]
pub(crate) enum Answer {
    Info(DocMeta),
    Pixels(Raster),
    Text(Arc<PageText>),
    /// A form operation's answer (#2255).
    Form(FormState),
    /// A save's file, from the child.
    Bytes(Vec<u8>),
    /// The file was written to this path ([`Op::SaveTo`]).
    Saved(PathBuf),
    /// Done, nothing to say ([`Op::Saved`]).
    Ok,
    /// The file is encrypted (#2256): it needs a password (`wrong`: the one
    /// given does not open it).
    Locked {
        wrong: bool,
    },
    /// A print sent (#2258).
    Printed(Printed),
    /// A page as a PNG, and the resolution it was drawn at (#2258).
    Png {
        png: Vec<u8>,
        dpi: f64,
    },
    /// An export written (#2258).
    Exported(Exported),
    /// Why it could not: the file's fault, or the child's fate.
    Failed(String),
}

// ---- the child ------------------------------------------------------------

/// The child's side, the engine's: when the command line asks for a
/// worker, serve and return the exit code. Called first thing in `run`. A
/// build with no PDF engine never starts one; asked anyway, it ends at once
/// (never a window) with the usage code.
pub(crate) fn child_main(args: &[OsString]) -> Option<i32> {
    if let Some(engine) = super::engine() {
        return engine.child_main(args);
    }
    if args.get(1).and_then(|a| a.to_str()) != Some(FLAG) {
        return None;
    }
    eprintln!("docxy: {}", super::NO_ENGINE);
    Some(EXIT_USAGE)
}

// ---- the parent ---------------------------------------------------------------

/// How a worker is started.
#[derive(Clone)]
pub(crate) enum Spawn {
    /// A copy of the suite, `<exe> --pdf-worker <file> <ms>`.
    Child,
    /// The engine's `serve` on a thread of this process (unit tests, and
    /// `DOCXY_CONVERT_IN_PROCESS=1`): no isolation, the same protocol.
    InProcess,
    /// Any command that ends up serving (the tests' child: the test binary).
    #[cfg_attr(not(test), allow(dead_code))]
    Command(Arc<dyn Fn() -> Command + Send + Sync>),
}

impl Spawn {
    /// The spawn this process uses: in process for unit tests and
    /// `DOCXY_CONVERT_IN_PROCESS=1`, else a child.
    pub(crate) fn default_for_process() -> Spawn {
        if crate::convert_child::in_process() {
            Spawn::InProcess
        } else {
            Spawn::Child
        }
    }
}

type Reply = Result<(Head, Vec<u8>), String>;

/// A live worker: its request pipe and the thread reading its answers.
struct Conn {
    input: Box<dyn Write + Send>,
    replies: mpsc::Receiver<Reply>,
}

/// The child a [`Worker`] runs, shared so an [`Engine`] going away can kill
/// it while its thread still waits on it.
type Slot = Arc<Mutex<Option<crate::convert_child::Limited>>>;

/// The parent's side of one PDF: asks one question at a time.
pub(crate) struct Worker {
    path: PathBuf,
    spawn: Spawn,
    timeout: Duration,
    conn: Option<Conn>,
    slot: Slot,
    next_id: u64,
    /// The form values filled since the file was last read or saved, in
    /// order: a new child is given them again before anything else
    /// (#2255).
    edits: Vec<(String, FieldValue)>,
    /// The file's size and time when its child last read it: a new child
    /// that would read another file gets no values, and a save in place
    /// onto one refuses ([`CHANGED`]).
    stamp: Option<Stamp>,
    /// A new child could not be given the values: they are gone, and the
    /// next answer says so ([`Self::take_lost`]).
    lost: bool,
    /// The password that opened the file (#2256): every new child is
    /// unlocked with it first, so a child killed after the prompt is
    /// replaced without asking again. Held only here, for this view.
    password: Option<Secret>,
    /// Children started so far (the tests' respawn check).
    #[cfg(test)]
    pub(crate) started: usize,
}

/// What tells a file apart from another at its path: its length and time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
}

fn stamp_of(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some(Stamp {
        len: m.len(),
        modified: m.modified().ok(),
    })
}

impl Worker {
    pub(crate) fn new(path: &Path, spawn: Spawn, timeout: Duration) -> Worker {
        Worker {
            path: path.to_path_buf(),
            spawn,
            timeout,
            conn: None,
            slot: Arc::default(),
            next_id: 0,
            edits: Vec::new(),
            stamp: None,
            lost: false,
            password: None,
            #[cfg(test)]
            started: 0,
        }
    }

    /// Ask `op` and wait for its answer, at most the timeout. A child that
    /// runs out of time, dies or answers nonsense is killed: the answer says
    /// why, and the next question starts a new one, given the form values
    /// filled so far first. [`Op::SaveTo`] is answered here: the child's
    /// bytes, written.
    pub(crate) fn ask(&mut self, op: &Op) -> Answer {
        if let Op::SaveTo { path } = op {
            return self.save_to(path);
        }
        if let Op::ExportTo { export, path } = op {
            return self.export_to(export, path);
        }
        let answer = match self.ask_raw(op) {
            Ok((head, body)) => decode(op, head, body),
            Err(why) => Answer::Failed(why),
        };
        if let (Op::SetField { name, value }, Answer::Form(_)) = (op, &answer) {
            self.edits.push((name.clone(), value.clone()));
        }
        answer
    }

    /// Try `password` on the file (#2256): its `info` when it opens it (and
    /// the password is kept, for every new child), else
    /// [`Answer::Locked`] or why not.
    pub(crate) fn unlock(&mut self, password: Secret) -> Answer {
        let op = Op::Unlock { password };
        let answer = match self.ask_raw(&op) {
            Ok((head, body)) => decode(&op, head, body),
            Err(why) => Answer::Failed(why),
        };
        if let (Answer::Info(_), Op::Unlock { password }) = (&answer, op) {
            self.password = Some(password);
        }
        answer
    }

    /// Whether the form values filled were lost since the last call: a new
    /// child could not take them again (#2255).
    pub(crate) fn take_lost(&mut self) -> bool {
        std::mem::take(&mut self.lost)
    }

    /// The form values a new child is given (the tests' look).
    #[cfg(test)]
    pub(crate) fn edits(&self) -> &[(String, FieldValue)] {
        &self.edits
    }

    /// The file this worker reads (the tests' look).
    #[cfg(test)]
    pub(crate) fn path_for_tests(&self) -> &Path {
        &self.path
    }

    fn ask_raw(&mut self, op: &Op) -> Reply {
        self.ensure()?;
        self.exchange(op)
    }

    /// A new child, unlocked with the file's password first when it has
    /// one (#2256): before the form values are given again, and before any
    /// question. A child the password does not open fails, with why.
    fn connect(&mut self) -> Result<(), String> {
        let conn = self
            .start()
            .map_err(|e| format!("the PDF reader could not start: {e}"))?;
        self.conn = Some(conn);
        #[cfg(test)]
        {
            self.started += 1;
        }
        if let Some(password) = self.password.clone() {
            let op = Op::Unlock { password };
            let why = match self.exchange(&op) {
                Ok((head, body)) => match decode(&op, head, body) {
                    Answer::Info(_) => return Ok(()),
                    Answer::Locked { .. } => "the PDF's password no longer opens it".to_string(),
                    Answer::Failed(why) => why,
                    _ => DIED.to_string(),
                },
                Err(why) => why,
            };
            self.stop();
            return Err(why);
        }
        Ok(())
    }

    /// A live child, given the form values filled so far. When it cannot
    /// take them (an error, death, a timeout), or its file is no longer the
    /// one they were filled into, they are dropped and never tried again:
    /// the child is replaced by a clean one, and [`Self::take_lost`] says so.
    fn ensure(&mut self) -> Result<(), String> {
        if self.conn.is_some() {
            return Ok(());
        }
        let now = stamp_of(&self.path);
        let changed = self.stamp.is_some() && now != self.stamp;
        self.connect()?;
        if !self.edits.is_empty() {
            let replayed = !changed
                && {
                    let op = Op::SetFields {
                        values: self.edits.clone(),
                    };
                    matches!(self.exchange(&op), Ok((head, _)) if head.error.is_none() && head.form.is_some())
                };
            if !replayed {
                self.edits.clear();
                self.lost = true;
                self.stop();
                self.connect()?;
            }
        }
        self.stamp = now;
        Ok(())
    }

    /// Save to `target`: the child's bytes, written atomically; then the
    /// child takes them as its file, and they are the file a new child
    /// reads. A save in place onto a file another program changed refuses.
    fn save_to(&mut self, target: &Path) -> Answer {
        if let Err(why) = self.ensure() {
            return Answer::Failed(why);
        }
        if self.lost {
            return Answer::Failed(VALUES_LOST.into());
        }
        if target == self.path && self.stamp.is_some() && stamp_of(target) != self.stamp {
            return Answer::Failed(CHANGED.into());
        }
        let bytes = match self.exchange(&Op::Save) {
            Ok((head, body)) => match decode(&Op::Save, head, body) {
                Answer::Bytes(b) => b,
                Answer::Failed(why) => return Answer::Failed(why),
                _ => return Answer::Failed(DIED.into()),
            },
            Err(why) => return Answer::Failed(why),
        };
        if let Err(e) = opccore::fsio::write_atomic(target, &bytes) {
            return Answer::Failed(format!("the file could not be written: {e}"));
        }
        // A child that cannot take them in goes: the next one reads them.
        if !matches!(self.exchange(&Op::Saved), Ok((head, _)) if head.error.is_none()) {
            self.stop();
        }
        self.path = target.to_path_buf();
        self.edits.clear();
        self.stamp = stamp_of(target);
        Answer::Saved(target.to_path_buf())
    }

    /// Export to `path` (#2258): the child draws each page's PNG (each its
    /// own request and timeout) or makes the pages' PDF, and this writes
    /// them, every file or none ([`Staged`]): each answer goes to a
    /// temporary file beside its name as it comes, so only paths are held
    /// here, and they are moved into place when all are in. A page asked
    /// twice is written once. A PNG export of several pages refuses when a
    /// name it would write, other than the one picked (whose replacing the
    /// dialog confirmed), exists already; no export replaces the PDF this
    /// view reads.
    fn export_to(&mut self, export: &Export, path: &Path) -> Answer {
        if opccore::fsio::same_file(path, &self.path) {
            return Answer::Failed(EXPORT_OVER_ITSELF.into());
        }
        // One file (a PDF, a page's PNG): fsio's own atomic export.
        let one = |w: &mut Worker, bytes: Vec<u8>, dpi_used| match opccore::fsio::export_atomic(
            Some(&w.path),
            path,
            &bytes,
        ) {
            Ok(()) => Answer::Exported(Exported {
                files: vec![path.to_path_buf()],
                dpi_used,
                left: Vec::new(),
            }),
            Err(e) => Answer::Failed(write_error(&e)),
        };
        let mut staged = Staged::default();
        let stage = |staged: &mut Staged, name: &Path, bytes: &[u8]| {
            staged.add(name, bytes).map_err(|e| write_error(&e))
        };
        let dpi_used = match export {
            Export::Pdf { pages } => {
                let op = Op::ExtractPages {
                    pages: pages.clone(),
                };
                return match self.ask(&op) {
                    Answer::Bytes(pdf) => one(self, pdf, None),
                    Answer::Failed(why) => Answer::Failed(why),
                    _ => Answer::Failed(DIED.into()),
                };
            }
            Export::Png { pages, dpi } if distinct(pages).len() == 1 => {
                let page = pages[0];
                return match self.ask(&Op::Png { page, dpi: *dpi }) {
                    Answer::Png { png, dpi: drawn } => {
                        one(self, png, (drawn + 0.5 < *dpi).then_some(drawn))
                    }
                    Answer::Failed(why) => Answer::Failed(format!("page {}: {why}", page + 1)),
                    _ => Answer::Failed(DIED.into()),
                };
            }
            Export::Png { pages, dpi } => {
                let pages = distinct(pages);
                let names = png_names(path, &pages);
                if let Some(own) = names
                    .iter()
                    .find(|n| opccore::fsio::same_file(n, &self.path))
                {
                    return Answer::Failed(format!("{}: {EXPORT_OVER_ITSELF}", own.display()));
                }
                if let Some(taken) = names.iter().find(|n| n.as_path() != path && n.exists()) {
                    return Answer::Failed(format!(
                        "{} already exists, so nothing was written: choose another name",
                        taken.display()
                    ));
                }
                let mut used: Option<f64> = None;
                for (&page, name) in pages.iter().zip(&names) {
                    match self.ask(&Op::Png { page, dpi: *dpi }) {
                        Answer::Png { png, dpi: drawn } => {
                            if drawn + 0.5 < *dpi {
                                used = Some(used.map_or(drawn, |u| u.min(drawn)));
                            }
                            if let Err(why) = stage(&mut staged, name, &png) {
                                return Answer::Failed(why);
                            }
                        }
                        Answer::Failed(why) => {
                            return Answer::Failed(format!("page {}: {why}", page + 1));
                        }
                        _ => return Answer::Failed(DIED.into()),
                    }
                }
                used
            }
        };
        match staged.commit() {
            Ok(Committed { files, left }) => Answer::Exported(Exported {
                files,
                dpi_used,
                left,
            }),
            Err(e) => Answer::Failed(write_error(&e)),
        }
    }

    /// Send `op` to the live child and wait for its answer.
    fn exchange(&mut self, op: &Op) -> Reply {
        if self.conn.is_none() {
            return Err(DIED.into());
        }
        self.next_id += 1;
        let id = self.next_id;
        let deadline = Instant::now() + op.timeout(self.timeout);
        let conn = self.conn.as_mut().expect("started above");
        let mut line = zeroize::Zeroizing::new(
            serde_json::to_string(&Request { id, op: op.clone() }).map_err(|e| e.to_string())?,
        );
        line.push('\n');
        // The line is cleared when dropped: an `unlock`'s holds the password.
        if conn
            .input
            .write_all(line.as_bytes())
            .and_then(|()| conn.input.flush())
            .is_err()
        {
            self.stop();
            return Err(DIED.into());
        }
        drop(line);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.conn.as_ref().expect("live").replies.recv_timeout(left) {
                Ok(Ok((head, body))) if head.id == id => {
                    // Its form operation panicked: it serves nothing more.
                    if head.fatal {
                        self.stop();
                    }
                    return Ok((head, body));
                }
                // An answer to a question given up on: not this one.
                Ok(Ok(_)) => continue,
                Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.stop();
                    return Err(DIED.into());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    self.stop();
                    return Err(TOO_LONG.into());
                }
            }
        }
    }

    /// Kill the child (if any) and forget the connection.
    fn stop(&mut self) {
        self.conn = None;
        kill(&self.slot);
    }

    fn start(&mut self) -> std::io::Result<Conn> {
        match &self.spawn {
            Spawn::InProcess => {
                let engine =
                    super::engine().ok_or_else(|| std::io::Error::other(super::NO_ENGINE))?;
                let (req_r, req_w) = std::io::pipe()?;
                let (rep_r, rep_w) = std::io::pipe()?;
                let bytes = std::fs::read(&self.path)
                    .map(Arc::new)
                    .map_err(|e| format!("the file could not be read: {e}"));
                std::thread::Builder::new()
                    .name("pdf-serve".into())
                    .spawn(move || {
                        engine.serve(
                            bytes,
                            &mut BufReader::new(req_r),
                            &mut std::io::BufWriter::new(rep_w),
                        )
                    })?;
                Conn::new(Box::new(req_w), Box::new(rep_r))
            }
            // A copy of this exe would not serve without the engine: it
            // would end at once (`child_main`).
            Spawn::Child if super::engine().is_none() => {
                Err(std::io::Error::other(super::NO_ENGINE))
            }
            Spawn::Child => {
                let mut cmd = Command::new(std::env::current_exe()?);
                cmd.arg(FLAG)
                    .arg(&self.path)
                    .arg(self.timeout.as_millis().to_string());
                self.start_child(cmd)
            }
            Spawn::Command(make) => {
                let cmd = make();
                self.start_child(cmd)
            }
        }
    }

    fn start_child(&self, mut cmd: Command) -> std::io::Result<Conn> {
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut limited =
            crate::convert_child::spawn_limited(cmd, crate::convert_child::MEMORY_LIMIT)?;
        let (Some(input), Some(output)) = (limited.child.stdin.take(), limited.child.stdout.take())
        else {
            let _ = limited.child.kill();
            return Err(std::io::Error::other("no pipes to the child"));
        };
        let conn = match Conn::new(Box::new(input), Box::new(output)) {
            Ok(conn) => conn,
            Err(e) => {
                let _ = limited.child.kill();
                let _ = limited.child.wait();
                return Err(e);
            }
        };
        *self.slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(limited);
        Ok(conn)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The files a PNG export of `pages` (0-based) to `path` writes (#2258):
/// one page, `path` itself; several, `<stem>_Page_<n>.png` beside it, `n`
/// the page's number zero-padded to the digits of the highest one, so the
/// names sort in page order.
pub(crate) fn png_names(path: &Path, pages: &[usize]) -> Vec<PathBuf> {
    if pages.len() <= 1 {
        return pages.iter().map(|_| path.to_path_buf()).collect();
    }
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let width = pages.iter().max().map_or(1, |m| (m + 1).to_string().len());
    pages
        .iter()
        .map(|p| path.with_file_name(format!("{stem}_Page_{:0width$}.png", p + 1)))
        .collect()
}

/// Why an export's file could not be written (#2258): a file this user may
/// not write, or one marked read-only, in the same words on every platform
/// (Linux says "Permission denied", Windows "Access is denied"), the
/// system's own after them.
pub(crate) fn write_error(e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::PermissionDenied {
        format!("{WRITE_REFUSED} ({e})")
    } else {
        format!("the file could not be written: {e}")
    }
}

/// What [`write_error`] says of a file that may not be written.
pub(crate) const WRITE_REFUSED: &str =
    "the file could not be written: it is read-only, or you may not change it";

/// `pages` without repeats, the first of each kept in its place (#2258):
/// a range may name a page twice ("1-3, 2"), and a page is one picture.
pub(crate) fn distinct(pages: &[usize]) -> Vec<usize> {
    let mut seen = std::collections::HashSet::new();
    pages.iter().copied().filter(|p| seen.insert(*p)).collect()
}

/// What an export over the PDF the view reads says (#2258).
pub(crate) const EXPORT_OVER_ITSELF: &str =
    "an export cannot replace the PDF that is open: choose another name";

/// The files a PNG export of several pages writes (#2258), every one or
/// none as far as the file system lets it be undone, by `opccore::fsio`'s
/// rules: a symlinked name writes its target, a read-only one is refused
/// up front, a replaced file's permissions are kept.
///
/// [`Staged::add`] writes and syncs each file to a temporary sibling of its
/// own (`fsio::temp_sibling`: exclusive, never shared with another writer)
/// as it comes, so the suite holds paths, not pictures. [`Staged::commit`]
/// renames them into place in order: a file already at a name is first
/// moved aside to a sibling of its own, but at the last name, whose rename
/// replaces it atomically (nothing after it can fail, so it never needs
/// putting back). When a rename fails, every name done is put back, the
/// files that were there moved back; that putting back is best effort, and
/// the error says where a file it could not put back is now. The
/// temporary files go when it is dropped, committed or not.
#[derive(Default)]
pub(crate) struct Staged {
    files: Vec<StagedFile>,
}

struct StagedFile {
    /// The name as asked, for the answer.
    asked: PathBuf,
    /// The file written: `asked`, or a symlink's target.
    dest: PathBuf,
    temp: PathBuf,
}

/// What a commit did.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Committed {
    pub files: Vec<PathBuf>,
    /// Files moved aside that could not be removed after: where they are.
    pub left: Vec<PathBuf>,
}

impl Staged {
    /// Write `bytes` for `path`, to its temporary file. A name already
    /// added (as written, a symlink followed) is refused: one file, one
    /// picture.
    pub(crate) fn add(&mut self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        let (dest, permissions) = opccore::fsio::write_destination(path)?;
        let same = |f: &StagedFile| f.dest == dest || opccore::fsio::same_file(&f.dest, &dest);
        if self.files.iter().any(same) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("{} would be written twice", path.display()),
            ));
        }
        let (temp, mut file) = opccore::fsio::temp_sibling(&dest)?;
        // Listed first, so a write that fails halfway is removed too.
        self.files.push(StagedFile {
            asked: path.to_path_buf(),
            dest,
            temp,
        });
        file.write_all(bytes)?;
        if let Some(p) = permissions {
            file.set_permissions(p)?;
        }
        file.sync_all()
    }

    /// Move every file into place, or put back the ones done.
    pub(crate) fn commit(self) -> std::io::Result<Committed> {
        // Each name done, and where the file that was there went.
        let mut done: Vec<(&Path, Option<PathBuf>)> = Vec::with_capacity(self.files.len());
        let last = self.files.len().saturating_sub(1);
        for (i, f) in self.files.iter().enumerate() {
            let step = (|| {
                let aside = if i < last && f.dest.is_file() {
                    let (aside, _) = opccore::fsio::temp_sibling(&f.dest)?;
                    if let Err(e) = std::fs::rename(&f.dest, &aside) {
                        let _ = std::fs::remove_file(&aside);
                        return Err(e);
                    }
                    Some(aside)
                } else {
                    None
                };
                match std::fs::rename(&f.temp, &f.dest) {
                    Ok(()) => Ok(aside),
                    Err(e) => {
                        let mut why = e.to_string();
                        if let Some(old) = &aside
                            && std::fs::rename(old, &f.dest).is_err()
                        {
                            why.push_str(&format!(
                                "; the file that was at {} is now at {}",
                                f.dest.display(),
                                old.display()
                            ));
                        }
                        Err(std::io::Error::new(e.kind(), why))
                    }
                }
            })();
            match step {
                Ok(aside) => done.push((&f.dest, aside)),
                Err(e) => {
                    let mut why = e.to_string();
                    for (dest, aside) in done.iter().rev() {
                        let put_back = match aside {
                            Some(old) => std::fs::rename(old, dest).map_err(|_| {
                                format!(
                                    "; the file that was at {} is now at {}",
                                    dest.display(),
                                    old.display()
                                )
                            }),
                            None => std::fs::remove_file(dest)
                                .map_err(|_| format!("; {} was written and stays", dest.display())),
                        };
                        if let Err(note) = put_back {
                            why.push_str(&note);
                        }
                    }
                    return Err(std::io::Error::new(e.kind(), why));
                }
            }
        }
        let left = done
            .into_iter()
            .filter_map(|(_, aside)| aside)
            .filter(|old| std::fs::remove_file(old).is_err())
            .collect();
        Ok(Committed {
            files: self.files.iter().map(|f| f.asked.clone()).collect(),
            left,
        })
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        for f in &self.files {
            let _ = std::fs::remove_file(&f.temp);
        }
    }
}

fn kill(slot: &Slot) {
    if let Some(mut limited) = slot.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = limited.child.kill();
        let _ = limited.child.wait();
    }
}

impl Conn {
    /// A connection over the child's pipes, its answers read on a thread of
    /// their own. `Err` when that thread cannot start.
    fn new(input: Box<dyn Write + Send>, output: Box<dyn Read + Send>) -> std::io::Result<Conn> {
        let (tx, replies) = mpsc::channel();
        std::thread::Builder::new()
            .name("pdf-replies".into())
            .spawn(move || read_replies(BufReader::new(output), tx))?;
        Ok(Conn { input, replies })
    }
}

/// The answer reader: skips to the hello line, then sends each answer (its
/// pixels read too) until the output ends or makes no sense.
fn read_replies(mut out: impl BufRead, tx: mpsc::Sender<Reply>) {
    let mut line = String::new();
    let mut greeted = false;
    loop {
        line.clear();
        let read = (&mut out).take(MAX_LINE).read_line(&mut line);
        match read {
            Ok(0) | Err(_) => {
                let _ = tx.send(Err(DIED.into()));
                return;
            }
            Ok(_) => {}
        }
        // Anything before the hello is not the worker's (a test binary run
        // as the child prints its own words, maybe on the hello's line).
        if !greeted {
            greeted = line.find("{\"hello\"").is_some_and(|at| {
                serde_json::from_str::<Hello>(line[at..].trim())
                    .is_ok_and(|h| h.hello == HELLO && h.protocol == PROTOCOL)
            });
            continue;
        }
        let reply = match serde_json::from_str::<Head>(line.trim()) {
            Ok(head) if head.bytes > 0 && head.len == 0 && head.bytes <= MAX_SAVE_BYTES => {
                let mut body = vec![0; head.bytes];
                match out.read_exact(&mut body) {
                    Ok(()) => Ok((head, body)),
                    Err(_) => Err(DIED.to_string()),
                }
            }
            Ok(head) if head.len == 0 && head.bytes == 0 => Ok((head, Vec::new())),
            Ok(head)
                if head.len <= MAX_PIXEL_BYTES
                    && head.len == head.w as usize * head.h as usize * 4 =>
            {
                let mut body = vec![0; head.len];
                match out.read_exact(&mut body) {
                    Ok(()) => Ok((head, body)),
                    Err(_) => Err(DIED.to_string()),
                }
            }
            _ => Err(DIED.to_string()),
        };
        let bad = reply.is_err();
        if tx.send(reply).is_err() || bad {
            return;
        }
    }
}

/// A page's text from its answer, through the engine.
fn page_text(w: TextWire) -> Result<Arc<PageText>, String> {
    super::engine().ok_or(super::NO_ENGINE)?.page_text(w)
}

/// An answer's line and bytes as what `op` asked for.
fn decode(op: &Op, head: Head, body: Vec<u8>) -> Answer {
    if let Some(locked) = head.locked {
        return Answer::Locked {
            wrong: locked == Locked::Wrong,
        };
    }
    if let Some(why) = head.error {
        return Answer::Failed(why);
    }
    match op {
        Op::Info | Op::Unlock { .. } => head
            .info
            .map_or_else(|| Answer::Failed(DIED.into()), Answer::Info),
        Op::Pixels { .. } if head.len > 0 => Answer::Pixels(Raster {
            w: head.w,
            h: head.h,
            bgra: body,
        }),
        Op::Pixels { .. } => Answer::Failed(DIED.into()),
        Op::Text { .. } => match head.text.map(page_text) {
            Some(Ok(t)) => Answer::Text(t),
            Some(Err(why)) => Answer::Failed(why),
            None => Answer::Failed(DIED.into()),
        },
        Op::SetField { .. } | Op::SetFields { .. } | Op::Fields => head
            .form
            .map_or_else(|| Answer::Failed(DIED.into()), Answer::Form),
        Op::Save if head.bytes > 0 => Answer::Bytes(body),
        Op::Save => Answer::Failed(DIED.into()),
        Op::Saved => Answer::Ok,
        Op::Print { .. } => head
            .printed
            .map_or_else(|| Answer::Failed(DIED.into()), Answer::Printed),
        Op::Png { .. } => match head.dpi {
            Some(dpi) if head.bytes > 0 => Answer::Png { png: body, dpi },
            _ => Answer::Failed(DIED.into()),
        },
        Op::ExtractPages { .. } if head.bytes > 0 => Answer::Bytes(body),
        Op::ExtractPages { .. } => Answer::Failed(DIED.into()),
        // Never sent: the Worker answers them.
        Op::SaveTo { .. } | Op::ExportTo { .. } => Answer::Failed(DIED.into()),
    }
}

// ---- the engine ---------------------------------------------------------------

/// A question answered, as the [`Engine`] hands it back.
#[derive(Clone, Debug)]
pub(crate) struct Done {
    pub op: Op,
    pub answer: Answer,
    /// The form values filled were lost on the way: a new child could not
    /// take them (#2255).
    pub lost: bool,
}

/// A [`Worker`] on a thread of its own: the view sends a question and
/// collects the answers when they are in. One question is out at a time
/// (the view's scheduler sends the next one when the last is answered).
pub(crate) struct Engine {
    jobs: Option<mpsc::Sender<Op>>,
    inbox: Arc<Mutex<VecDeque<Done>>>,
    slot: Slot,
}

impl Engine {
    pub(crate) fn new(worker: Worker) -> Engine {
        let (jobs, rx) = mpsc::channel::<Op>();
        let inbox: Arc<Mutex<VecDeque<Done>>> = Arc::default();
        let slot = worker.slot.clone();
        let theirs = inbox.clone();
        let spawned = std::thread::Builder::new()
            .name("pdf-worker".into())
            .spawn(move || {
                let mut worker = worker;
                for op in rx {
                    let answer = worker.ask(&op);
                    let lost = worker.take_lost();
                    theirs
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push_back(Done { op, answer, lost });
                }
            });
        Engine {
            jobs: spawned.is_ok().then_some(jobs),
            inbox,
            slot,
        }
    }

    /// Hand `op` to the worker's thread. `false` when the thread is gone.
    pub(crate) fn send(&self, op: Op) -> bool {
        self.jobs.as_ref().is_some_and(|j| j.send(op).is_ok())
    }

    /// The answers in since the last call, oldest first.
    pub(crate) fn take(&self) -> Vec<Done> {
        self.inbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .drain(..)
            .collect()
    }

    /// Whether an answer waits to be taken.
    pub(crate) fn has_answers(&self) -> bool {
        !self
            .inbox
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_empty()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // The thread ends when its queue closes; a child busy on a page is
        // killed now rather than when its timeout runs out.
        self.jobs = None;
        kill(&self.slot);
    }
}

#[cfg(test)]
pub(crate) mod tests;

/// What the child answers a print, a PNG and a PDF of pages the file's
/// permissions refuse (#2258), for the dialogs' own refusal up front.
pub(crate) fn doc_refusals() -> (&'static str, &'static str, &'static str) {
    (NO_PRINTING, NO_COPYING, NO_EXTRACTING)
}
