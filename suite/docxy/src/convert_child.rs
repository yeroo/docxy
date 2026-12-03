//! Converting a file in a child process (#633 r3): an RTF, a Web Page, a
//! PDF, or the text recovered from a damaged or any file.
//!
//! The importers bound their own cost (docxcore's import budget), but a
//! bound that is wrong, or a bug, would abort or hang the whole suite and
//! lose every unsaved tab. So the suite runs each conversion in a copy of
//! itself, `docxy --convert-import <what> <in> <out.docx>`, handled at the
//! very top of `main` before any window: the child runs the importer and
//! writes the document as the tab would save it (the Markdown package, which
//! defines its styles). The parent waits at most [`TIMEOUT`], polling, and
//! kills the child past it; on Windows the child runs in a Job object with a
//! [`MEMORY_LIMIT`] and kill-on-close, and on Linux a PDF conversion's child
//! sets the same limit on itself (`RLIMIT_DATA`, #2257). A child that fails,
//! dies or runs out of time is a load error; the suite carries on (a PDF
//! whose child died is tried once more by its text, [`convert`]).
//!
//! A Web Page's images (#1880) come along: a `data:` src from the page, a
//! part of a single-file Web Page (MHTML, #1898), an SVG or WebP as PNG
//! ([`crate::image_convert`], #1898), a
//! file under the page's folder through [`read_local_image`] (a relative
//! src only, reached through no link: no absolute path or `file:` URI, so no
//! automounted `/net/<host>` and no Windows `\??\` or UNC path); every
//! other src (`cid:`, `http:`, …) is a placeholder, so opening a page never
//! reaches the network.
//!
//! The ordinary `.docx`, Markdown and bundle loads stay in process. Unit
//! tests convert in process (`cfg(test)`), as does a run with
//! `DOCXY_CONVERT_IN_PROCESS=1`; the tests below drive the child path end to
//! end by running this test binary as the child.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The hidden flag that makes the suite a converting child.
pub(crate) const FLAG: &str = "--convert-import";
/// The longest a conversion may take. The suite waits on its UI thread, so
/// this is how long a file that defeats the import budget can freeze it:
/// the budgets make a real conversion take seconds (the Word fixture PDF
/// converts in well under one), and this leaves room for a slow machine.
pub(crate) const TIMEOUT: Duration = docxy_pdf_wire::TIMEOUT;
/// The most memory a converting child may commit: every child on Windows
/// (its Job), a PDF conversion's on Linux too (`RLIMIT_DATA`, #2257,
/// `docxy_pdf_wire::limit_memory`).
pub(crate) const MEMORY_LIMIT: usize = docxy_pdf_wire::MEMORY_LIMIT;
/// Set to `1` to convert in the suite's own process instead.
pub(crate) const IN_PROCESS_ENV: &str = "DOCXY_CONVERT_IN_PROCESS";

/// The child exits with this when the conversion failed for a reason it
/// wrote to stderr (a load error the person should read).
const EXIT_FAILED: i32 = 2;
/// The child exits with this when recovery found no text at all.
const EXIT_NOTHING: i32 = 3;

pub(crate) const TOO_LONG: &str = "the conversion took too long";
pub(crate) const DIED: &str = "the file could not be converted";

/// What to convert a file as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum What {
    Rtf,
    Html,
    Pdf,
    /// A PDF's text only, by the text importer (#951): what a PDF child
    /// that died is retried as (#2257), the layout step being what a bad
    /// file can abort.
    PdfText,
    /// The text of a damaged Word package (nothing when it has none).
    Recover,
    /// Recover Text from Any File: a package's text, else any text.
    RecoverText,
}

impl What {
    fn arg(self) -> &'static str {
        match self {
            Self::Rtf => "rtf",
            Self::Html => "html",
            Self::Pdf => "pdf",
            Self::PdfText => "pdf-text",
            Self::Recover => "recover",
            Self::RecoverText => "recover-text",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "rtf" => Self::Rtf,
            "html" => Self::Html,
            "pdf" => Self::Pdf,
            "pdf-text" => Self::PdfText,
            "recover" => Self::Recover,
            "recover-text" => Self::RecoverText,
            _ => return None,
        })
    }
}

/// What a conversion gave.
#[derive(Debug)]
pub(crate) enum Outcome {
    /// The converted document, as `.docx` bytes.
    Converted(Vec<u8>),
    /// A load error to show (the importer's, or the child's fate).
    Failed(String),
    /// Recovery found no text: the caller keeps its own load error.
    NothingRecovered,
}

/// Whether conversions run in the suite's own process.
pub(crate) fn in_process() -> bool {
    cfg!(test) || std::env::var_os(IN_PROCESS_ENV).is_some_and(|v| v == "1")
}

/// How a conversion is run: `(what, path, its bytes) -> Outcome`. Both kinds
/// hand back the same `.docx`, so a tab is built the same way from either.
pub(crate) type Runner = fn(What, &Path, &[u8]) -> Outcome;

/// The runner this process uses: in process for unit tests and
/// `DOCXY_CONVERT_IN_PROCESS=1`, else a child.
pub(crate) fn runner() -> Runner {
    if in_process() {
        in_process_runner
    } else {
        child_runner
    }
}

/// Convert in this process, ending as the child does: the document written
/// with `doc_to_docx_styled(.., converted = true)`.
pub(crate) fn in_process_runner(what: What, path: &Path, bytes: &[u8]) -> Outcome {
    match convert_bytes(what, bytes, Some(path)) {
        Ok(Some(c)) => Outcome::Converted(c.docx()),
        Ok(None) => Outcome::NothingRecovered,
        Err(e) => Outcome::Failed(e),
    }
}

/// Convert in a child process ([`convert`]).
pub(crate) fn child_runner(what: What, path: &Path, _bytes: &[u8]) -> Outcome {
    convert(what, path)
}

/// What a conversion that could not even start says, with the system's
/// reason: not the file's fault.
fn cannot_start(e: impl std::fmt::Display) -> Outcome {
    Outcome::Failed(format!("cannot start the conversion: {e}"))
}

/// The child's side: when the command line asks for a conversion, do it
/// and return the exit code. Called first thing in `main`.
pub(crate) fn child_main(args: &[OsString]) -> Option<i32> {
    if args.get(1).and_then(|a| a.to_str()) != Some(FLAG) {
        return None;
    }
    let (Some(what), Some(input), Some(output)) = (
        args.get(2).and_then(|a| a.to_str()).and_then(What::parse),
        args.get(3),
        args.get(4),
    ) else {
        eprintln!("docxy: {FLAG} <rtf|html|pdf|pdf-text|recover|recover-text> <in> <out.docx>");
        return Some(EXIT_FAILED);
    };
    // A PDF is read by PdfCraft here (#2257): on Linux under the PDF
    // view's worker's own memory limit, which only a child may set.
    if what == What::Pdf {
        docxy_pdf_wire::limit_memory();
    }
    Some(run(what, Path::new(input), Path::new(output)))
}

/// Convert `input` as `what` into `output`, in this process: the importer,
/// then the document as the tab would save it. The exit code says how it
/// went; a failure's message goes to stderr.
pub(crate) fn run(what: What, input: &Path, output: &Path) -> i32 {
    let bytes = match std::fs::read(input) {
        Ok(bytes) => bytes,
        Err(e) => {
            eprintln!("read error: {e}");
            return EXIT_FAILED;
        }
    };
    let converted = match convert_bytes(what, &bytes, Some(input)) {
        Ok(Some(c)) => c,
        Ok(None) => return EXIT_NOTHING,
        Err(e) => {
            eprintln!("{e}");
            return EXIT_FAILED;
        }
    };
    match std::fs::write(output, converted.docx()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("cannot write the converted document: {e}");
            EXIT_FAILED
        }
    }
}

/// What an importer made: the document, and the package holding its media
/// when it has any (a Web Page's images); shared with the PDF engine's
/// conversion (#2337).
pub(crate) use docxy_pdf_wire::ConvertedDoc;

/// A [`ConvertedDoc`] as the tab saves it.
pub(crate) trait Docx {
    /// The document as the tab would save it: `doc_to_docx_styled(..,
    /// converted = true)`, over the package with its media when there is one.
    fn docx(&self) -> Vec<u8>;
}

impl Docx for ConvertedDoc {
    fn docx(&self) -> Vec<u8> {
        crate::doc_to_docx_styled(&self.doc, &[], self.base.as_ref(), true)
    }
}

/// The importer `what` names, over `bytes` read from `path` (a Web Page's
/// images are looked for beside it; without one, only `data:` images come
/// along): `Ok(None)` only when recovery found nothing.
pub(crate) fn convert_bytes(
    what: What,
    bytes: &[u8],
    path: Option<&Path>,
) -> Result<Option<ConvertedDoc>, String> {
    use docxcore::import;
    let plain =
        |r: Result<docxcore::model::Document, String>| r.map(|d| Some(ConvertedDoc::plain(d)));
    match what {
        What::Rtf => plain(import::import_rtf(bytes)),
        What::Html => {
            let dir = page_dir(path);
            let mut resolve = |src: &str, limit: usize| {
                dir.as_deref()
                    .and_then(|dir| read_local_image(dir, src, limit))
            };
            // SVG and WebP pictures as PNG (#1898), here in the child.
            let mut convert = crate::image_convert::convert;
            let imported = import::import_html_with_converter(bytes, &mut resolve, &mut convert)?;
            let mut pkg = imported.package();
            let doc = std::mem::take(&mut pkg.document);
            Ok(Some(ConvertedDoc {
                doc,
                base: Some(pkg),
            }))
        }
        // With the layout, through PdfCraft in the PDF engine (#2257,
        // #2337); the text importer when that fails or keeps nothing, and in
        // a build whose host passed no engine.
        What::Pdf => match crate::pdf_view::engine() {
            Some(engine) => engine.convert(bytes).map(Some),
            None => plain(import::import_pdf(bytes)),
        },
        What::PdfText => plain(import::import_pdf(bytes)),
        What::Recover => Ok(import::recover_docx_text(bytes)?.map(ConvertedDoc::plain)),
        What::RecoverText => match import::recover_docx_text(bytes)? {
            Some(doc) => Ok(Some(ConvertedDoc::plain(doc))),
            None => plain(import::recover_any_text(bytes)),
        },
    }
}

/// The folder a page's relative image srcs are read from: its file's
/// folder (`.` for a bare file name); none without a path.
fn page_dir(path: Option<&Path>) -> Option<PathBuf> {
    let parent = path?.parent()?;
    Some(if parent.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        parent.to_path_buf()
    })
}

/// The bytes of the file `src` names under the page's folder `page_dir`
/// ([`image_src_parts`]): a regular file of at most `limit` bytes, reached
/// through no symbolic link, junction or other reparse point (each step
/// below `page_dir` is looked at with `symlink_metadata` before the next),
/// its size read before it is; `None` for anything else. `page_dir` itself
/// may be on a share or behind a link: it is where the page came from.
pub(crate) fn read_local_image(page_dir: &Path, src: &str, limit: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    let dir = std::path::absolute(page_dir).ok()?;
    let target = local_image_path(&dir, src)?;
    let mut path = dir.clone();
    let mut meta = None;
    for part in target.strip_prefix(&dir).ok()?.components() {
        path.push(part);
        let m = std::fs::symlink_metadata(&path).ok()?;
        if is_link(&m) {
            return None;
        }
        meta = Some(m);
    }
    let meta = meta?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    std::fs::File::open(&path)
        .ok()?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= limit).then_some(bytes)
}

/// A symbolic link, or on Windows any reparse point (a junction, a mount
/// point), which could lead out of the page's folder.
fn is_link(m: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    m.file_type().is_symlink()
}

/// The path an `<img src>` names under a page in `page_dir`, made absolute
/// without touching the file system; `None` unless `src` is a relative
/// path that stays in that folder ([`image_src_parts`]).
pub(crate) fn local_image_path(page_dir: &Path, src: &str) -> Option<PathBuf> {
    let parts = image_src_parts(src)?;
    let dir = std::path::absolute(page_dir).ok()?;
    Some(parts.iter().fold(dir, |p, c| p.join(c)))
}

/// The folder names and file name a relative `<img src>` names under the
/// page's folder, the way Word, Outlook and a browser's Save Page write
/// them (`page_files/image001.png`); `None` for anything else, so opening a
/// page never reaches the network (#1880 r1):
///
/// - any URI scheme, `file:` included (`cid:`, `http:`, …);
/// - an absolute or rooted path, a drive, UNC or device path: a `:` or a
///   leading `/` or `\` anywhere, as written or escaped. A local absolute
///   path is refused too: an automounter's `/net/<host>` (macOS's default,
///   Linux autofs `-hosts`) or `/afs` contacts the host it names when the
///   path is only looked at, and Windows hands `\??\UNC\…` to SMB;
/// - `?`, `*` or a NUL once escapes are decoded (`%3F%3F` is not `??`), and
///   `<`, `>`, `|`, `"`, which no Windows name holds;
/// - a `..` that would leave the folder, and a name that ends in a dot or a
///   space (Windows drops those, so `.. ` would be `..`).
///
/// Escapes are decoded after the query and fragment are cut from the src
/// as written; `\` and `/` both separate names; `.` and empty names are
/// skipped.
pub(crate) fn image_src_parts(src: &str) -> Option<Vec<String>> {
    let src = src.trim();
    if uri_scheme(src).is_some() {
        return None;
    }
    let path = decoded_path(src)?;
    if path.starts_with(['/', '\\']) || path.contains([':', '?', '*', '\0', '<', '>', '|', '"']) {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    for name in path.split(['/', '\\']) {
        match name {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ if name.ends_with(['.', ' ']) => return None,
            _ => parts.push(name.to_string()),
        }
    }
    (!parts.is_empty()).then_some(parts)
}

/// A src's URI scheme: two or more of a letter then letters, digits, `+`,
/// `-` or `.`, before a `:` (so `C:` is a drive).
fn uri_scheme(src: &str) -> Option<&str> {
    let colon = src.find(':')?;
    let scheme = &src[..colon];
    let mut chars = scheme.chars();
    (scheme.len() >= 2
        && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
    .then_some(scheme)
}

/// A src path without its query and fragment (cut as written), its `%XX`
/// escapes decoded; `None` when that is not UTF-8 or is empty.
fn decoded_path(src: &str) -> Option<String> {
    let path = src.split(['?', '#']).next().unwrap_or("");
    let b = path.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    let path = String::from_utf8(out).ok()?;
    (!path.is_empty()).then_some(path)
}

/// The parent's side: convert `path` as `what` in a child process, within
/// [`TIMEOUT`] in all. A PDF whose child died ([`DIED`]: an abort, out of
/// memory past the limit) is tried once more by its text alone
/// ([`What::PdfText`]), as it converted before the layout conversion
/// (#2257), in what is left of the same [`TIMEOUT`]: the suite waits on its
/// UI thread, so a retry never makes the wait longer. One that ran out of
/// time is not retried; the layout step bounds itself
/// (`docxy_pdf_engine::convert::Limits`) and falls back in its own child.
pub(crate) fn convert(what: What, path: &Path) -> Outcome {
    retrying(what, TIMEOUT, |what, timeout| {
        convert_once(what, path, timeout)
    })
}

/// The least time worth a retry.
const RETRY_MIN: Duration = Duration::from_secs(1);

/// `run(what, total)`, and for a PDF whose child died, `run(What::PdfText,
/// what is left of total)` when that is at least [`RETRY_MIN`].
fn retrying(what: What, total: Duration, run: impl Fn(What, Duration) -> Outcome) -> Outcome {
    let start = Instant::now();
    let first = run(what, total);
    match first {
        Outcome::Failed(ref why) if what == What::Pdf && why == DIED => {
            let left = total.saturating_sub(start.elapsed());
            if left >= RETRY_MIN {
                run(What::PdfText, left)
            } else {
                first
            }
        }
        first => first,
    }
}

/// [`convert`] without the retry, waiting at most `timeout`.
fn convert_once(what: What, path: &Path, timeout: Duration) -> Outcome {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => return cannot_start(e),
    };
    let dir = match TempDir::new() {
        Ok(dir) => dir,
        Err(e) => return cannot_start(e),
    };
    let out = dir.0.join("converted.docx");
    let mut cmd = Command::new(exe);
    cmd.arg(FLAG).arg(what.arg()).arg(path).arg(&out);
    run_child(cmd, &dir.0, &out, timeout, MEMORY_LIMIT)
}

/// Run a converting child: wait at most `timeout` (killing it past that),
/// under a `memory` limit on Windows, then read what it wrote to `out`, or
/// why it failed from its stderr (kept in `dir`).
fn run_child(
    mut cmd: Command,
    dir: &Path,
    out: &Path,
    timeout: Duration,
    memory: usize,
) -> Outcome {
    let err_path = dir.join("stderr.txt");
    let err_file = match std::fs::File::create(&err_path) {
        Ok(f) => f,
        Err(e) => return cannot_start(e),
    };
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(err_file));
    // Bound whole, not destructured with `..`: the Windows job must live
    // until the child is done (closing it kills the child).
    let mut limited = match spawn_limited(cmd, memory) {
        Ok(limited) => limited,
        Err(e) => return cannot_start(e),
    };
    let child = &mut limited.child;
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Outcome::Failed(TOO_LONG.into());
            }
        }
    };
    match status.code() {
        Some(0) => match std::fs::read(out) {
            Ok(docx) => Outcome::Converted(docx),
            Err(_) => Outcome::Failed(DIED.into()),
        },
        Some(EXIT_FAILED) => {
            let why = std::fs::read_to_string(&err_path).unwrap_or_default();
            let why = why.lines().map(str::trim).rfind(|l| !l.is_empty());
            Outcome::Failed(why.unwrap_or(DIED).to_string())
        }
        Some(EXIT_NOTHING) => Outcome::NothingRecovered,
        // A panic, an abort, out of memory, killed by its job.
        _ => Outcome::Failed(DIED.into()),
    }
}

/// A child started under the suite's limits: no console window, and on
/// Windows a Job object with a memory limit and kill-on-close. The PDF
/// view's worker (#2245) starts its children the same way.
pub(crate) struct Limited {
    pub(crate) child: std::process::Child,
    /// Closing it (on drop) kills the child if it still runs.
    #[cfg(windows)]
    pub(crate) _job: Option<job::Job>,
}

/// Start `cmd` as a [`Limited`] child, its stdio as the caller set it.
pub(crate) fn spawn_limited(mut cmd: Command, memory: usize) -> std::io::Result<Limited> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let child = cmd.spawn()?;
    // ⚠️ The child is put in its job just after it starts, so it runs a
    // moment unlimited; the work has not started by then (it reads its
    // file first), and closing the job kills it either way.
    #[cfg(windows)]
    let _job = job::limit(&child, memory);
    #[cfg(not(windows))]
    let _ = memory;
    Ok(Limited {
        child,
        #[cfg(windows)]
        _job,
    })
}

/// A directory of its own under the system temp dir, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> std::io::Result<Self> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "docxy-convert-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(TempDir(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A Windows Job object holding the child: a per-process memory limit, and
/// kill-on-close, so the child cannot outlive the job's handle. Hand-declared
/// kernel32 calls, as gridcore's clock does, rather than a crate.
#[cfg(windows)]
pub(crate) mod job {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;

    type Handle = *mut c_void;

    #[repr(C)]
    #[derive(Default)]
    struct BasicLimitInformation {
        per_process_user_time_limit: i64,
        per_job_user_time_limit: i64,
        limit_flags: u32,
        minimum_working_set_size: usize,
        maximum_working_set_size: usize,
        active_process_limit: u32,
        affinity: usize,
        priority_class: u32,
        scheduling_class: u32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct IoCounters {
        read_operation_count: u64,
        write_operation_count: u64,
        other_operation_count: u64,
        read_transfer_count: u64,
        write_transfer_count: u64,
        other_transfer_count: u64,
    }

    #[repr(C)]
    #[derive(Default)]
    struct ExtendedLimitInformation {
        basic: BasicLimitInformation,
        io: IoCounters,
        process_memory_limit: usize,
        job_memory_limit: usize,
        peak_process_memory_used: usize,
        peak_job_memory_used: usize,
    }

    const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: i32 = 9;
    const JOB_OBJECT_LIMIT_PROCESS_MEMORY: u32 = 0x0000_0100;
    const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(attributes: *mut c_void, name: *const u16) -> Handle;
        fn SetInformationJobObject(job: Handle, class: i32, info: *mut c_void, len: u32) -> i32;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> i32;
        fn CloseHandle(handle: Handle) -> i32;
    }

    /// The job; closing it (on drop) kills the child if it still runs.
    pub(crate) struct Job(Handle);

    // SAFETY: a job handle is a kernel handle, usable and closable from any
    // thread; the PDF worker (#2245) keeps its child's job on a worker thread.
    unsafe impl Send for Job {}

    impl Drop for Job {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    /// Put `child` in a new job limited to `memory` bytes. `None` when the
    /// system refuses (the timeout still bounds the child).
    pub(super) fn limit(child: &std::process::Child, memory: usize) -> Option<Job> {
        let handle = unsafe { CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
        if handle.is_null() {
            return None;
        }
        let job = Job(handle);
        let mut info = ExtendedLimitInformation {
            basic: BasicLimitInformation {
                limit_flags: JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                ..Default::default()
            },
            process_memory_limit: memory,
            ..Default::default()
        };
        let set = unsafe {
            SetInformationJobObject(
                job.0,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                (&mut info as *mut ExtendedLimitInformation).cast(),
                std::mem::size_of::<ExtendedLimitInformation>() as u32,
            )
        };
        if set == 0 {
            return None;
        }
        let assigned = unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle().cast()) };
        (assigned != 0).then_some(job)
    }

    #[cfg(test)]
    #[test]
    fn the_limit_structure_has_windows_layout() {
        // x64: 64-byte basic limits, 48-byte IO counters, four SIZE_Ts.
        #[cfg(target_pointer_width = "64")]
        assert_eq!(std::mem::size_of::<ExtendedLimitInformation>(), 144);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Set to `what|in|out` (and `MODE_ENV` to misbehave) to make the test
    /// binary a converting child.
    const CHILD_ENV: &str = "DOCXY_CONVERT_TEST_CHILD";
    const MODE_ENV: &str = "DOCXY_CONVERT_TEST_MODE";

    /// The child half of the tests below: the same `run` the suite's child
    /// runs, or, by `MODE_ENV`, a child that aborts, hangs or eats memory.
    #[test]
    fn child_entry() {
        let Some(spec) = std::env::var_os(CHILD_ENV) else {
            return;
        };
        let layout = spec.to_string_lossy().starts_with("pdf|");
        match std::env::var(MODE_ENV).as_deref() {
            Ok("abort") => std::process::abort(),
            // A PDF's layout step aborting (#2257): the text-only retry runs.
            Ok("abort-layout") if layout => std::process::abort(),
            Ok("hang") => loop {
                std::thread::sleep(Duration::from_secs(1));
            },
            Ok("eat") => {
                let mut hoard: Vec<Vec<u8>> = Vec::new();
                loop {
                    hoard.push(vec![1u8; 64 << 20]);
                }
            }
            _ => {}
        }
        let spec = spec.to_string_lossy().into_owned();
        let parts: Vec<&str> = spec.split('|').collect();
        let what = What::parse(parts[0]).unwrap();
        std::process::exit(run(what, Path::new(parts[1]), Path::new(parts[2])));
    }

    /// A [`Runner`] that runs this test binary as the converting child: what
    /// the suite's own tests use to drive the production path end to end.
    pub(crate) fn test_child_runner(what: What, path: &Path, _bytes: &[u8]) -> Outcome {
        convert_by_test_child(what, path, None, TIMEOUT, MEMORY_LIMIT)
    }

    /// Run this test binary as a converting child of `what` over `input`.
    fn convert_by_test_child(
        what: What,
        input: &Path,
        mode: Option<&str>,
        timeout: Duration,
        memory: usize,
    ) -> Outcome {
        let dir = TempDir::new().unwrap();
        let out = dir.0.join("converted.docx");
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--exact",
            "convert_child::tests::child_entry",
            "--nocapture",
        ])
        .env(
            CHILD_ENV,
            format!("{}|{}|{}", what.arg(), input.display(), out.display()),
        );
        if let Some(mode) = mode {
            cmd.env(MODE_ENV, mode);
        }
        run_child(cmd, &dir.0, &out, timeout, memory)
    }

    fn write(dir: &TempDir, name: &str, bytes: &[u8]) -> PathBuf {
        let p = dir.0.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    #[test]
    fn the_hidden_flag_is_only_taken_in_first_place() {
        let args = |v: &[&str]| v.iter().map(OsString::from).collect::<Vec<_>>();
        assert_eq!(child_main(&args(&["docxy", "file.rtf"])), None);
        assert_eq!(child_main(&args(&["docxy", "x", FLAG])), None);
        assert_eq!(
            child_main(&args(&["docxy", FLAG, "nonsense", "a", "b"])),
            Some(EXIT_FAILED)
        );
        assert_eq!(What::parse("recover-text"), Some(What::RecoverText));
        assert!(in_process(), "unit tests convert in process");
    }

    #[test]
    fn a_child_converts_an_rtf_into_a_word_document() {
        let dir = TempDir::new().unwrap();
        let rtf = write(
            &dir,
            "in.rtf",
            br"{\rtf1{\stylesheet{\s1 heading 1;}}\pard\s1 Title\par\pard Body text\par}",
        );
        let Outcome::Converted(docx) =
            convert_by_test_child(What::Rtf, &rtf, None, TIMEOUT, MEMORY_LIMIT)
        else {
            panic!("not converted")
        };
        let pkg = docxcore::package::load_package(&docx).unwrap();
        assert_eq!(
            docxcore::import::paragraph_texts(&pkg.document),
            ["Title", "Body text"]
        );
        let styles = String::from_utf8_lossy(pkg.part("word/styles.xml").unwrap()).into_owned();
        assert!(styles.contains("w:styleId=\"Heading1\""));
    }

    #[test]
    fn an_import_error_comes_back_as_its_message() {
        let dir = TempDir::new().unwrap();
        let empty = write(&dir, "empty.rtf", br"{\rtf1{\info{\title x}}}");
        match convert_by_test_child(What::Rtf, &empty, None, TIMEOUT, MEMORY_LIMIT) {
            Outcome::Failed(why) => assert!(why.contains("holds no text"), "{why}"),
            other => panic!("{other:?}"),
        }
        let junk = write(&dir, "junk.docx", b"not a zip");
        assert!(matches!(
            convert_by_test_child(What::Recover, &junk, None, TIMEOUT, MEMORY_LIMIT),
            Outcome::NothingRecovered
        ));
    }

    /// A child that cannot start is the system's failure, said with its
    /// reason, not "the file could not be converted".
    #[test]
    fn a_child_that_cannot_start_says_why() {
        let dir = TempDir::new().unwrap();
        let out = dir.0.join("converted.docx");
        let cmd = Command::new(dir.0.join("no-such-program.exe"));
        match run_child(cmd, &dir.0, &out, TIMEOUT, MEMORY_LIMIT) {
            Outcome::Failed(why) => {
                assert!(why.starts_with("cannot start the conversion: "), "{why}");
                assert_ne!(why, DIED);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_child_that_dies_is_a_load_error_not_a_crash() {
        let dir = TempDir::new().unwrap();
        let rtf = write(&dir, "in.rtf", br"{\rtf1 x\par}");
        match convert_by_test_child(What::Rtf, &rtf, Some("abort"), TIMEOUT, MEMORY_LIMIT) {
            Outcome::Failed(why) => assert_eq!(why, DIED),
            other => panic!("{other:?}"),
        }
    }

    /// #2257: a PDF child that dies (the layout step aborted: out of memory
    /// past `limit_memory`, which no `catch_unwind` reaches) is tried again
    /// by the text importer alone; any other conversion that dies, and one
    /// that dies again, is a load error.
    #[test]
    fn a_pdf_child_that_dies_is_retried_by_its_text() {
        let dir = TempDir::new().unwrap();
        let md = docxcore::markdown::from_markdown("Text the retry reads.\n");
        let pdf = write(
            &dir,
            "in.pdf",
            &docxcore::export::to_pdf(&md, &docxcore::export::PdfOptions::default()),
        );
        let tried = std::cell::RefCell::new(Vec::new());
        let got = retrying(What::Pdf, TIMEOUT, |what, timeout| {
            tried.borrow_mut().push(what);
            convert_by_test_child(what, &pdf, Some("abort-layout"), timeout, MEMORY_LIMIT)
        });
        assert_eq!(*tried.borrow(), vec![What::Pdf, What::PdfText]);
        let Outcome::Converted(docx) = got else {
            panic!("{got:?}")
        };
        let doc = docxcore::package::load_package(&docx).unwrap().document;
        let text: String = doc.body.iter().map(|b| b.plain_text()).collect();
        assert!(text.contains("Text the retry reads."), "{text}");
        // Dying again, or another kind dying, is not retried further.
        let again = retrying(What::Pdf, TIMEOUT, |what, timeout| {
            convert_by_test_child(what, &pdf, Some("abort"), timeout, MEMORY_LIMIT)
        });
        assert!(
            matches!(again, Outcome::Failed(ref why) if why == DIED),
            "{again:?}"
        );
        let rtf = write(&dir, "in.rtf", br"{\rtf1 x\par}");
        let tried = std::cell::Cell::new(0);
        let rtf_died = retrying(What::Rtf, TIMEOUT, |what, timeout| {
            tried.set(tried.get() + 1);
            convert_by_test_child(what, &rtf, Some("abort"), timeout, MEMORY_LIMIT)
        });
        assert!(matches!(rtf_died, Outcome::Failed(_)));
        assert_eq!(tried.get(), 1);
        assert_eq!(What::parse(What::PdfText.arg()), Some(What::PdfText));
    }

    /// #2257 r2: the retry has only what is left of the one timeout, and
    /// none when too little is left: the suite never waits longer than
    /// [`TIMEOUT`].
    #[test]
    fn a_retry_shares_the_one_timeout() {
        let total = Duration::from_millis(1500);
        let given = std::cell::RefCell::new(Vec::new());
        let got = retrying(What::Pdf, total, |what, timeout| {
            given.borrow_mut().push((what, timeout));
            if what == What::Pdf {
                std::thread::sleep(Duration::from_millis(200));
                Outcome::Failed(DIED.into())
            } else {
                Outcome::NothingRecovered
            }
        });
        assert!(matches!(got, Outcome::NothingRecovered), "{got:?}");
        let given = given.into_inner();
        assert_eq!(given.len(), 2);
        assert_eq!(given[0], (What::Pdf, total));
        assert_eq!(given[1].0, What::PdfText);
        assert!(
            given[1].1 <= total - Duration::from_millis(200),
            "{:?}",
            given[1]
        );
        // Less than RETRY_MIN left: the death stands.
        let tried = std::cell::Cell::new(0);
        let got = retrying(What::Pdf, Duration::from_millis(900), |_, _| {
            tried.set(tried.get() + 1);
            Outcome::Failed(DIED.into())
        });
        assert!(matches!(got, Outcome::Failed(ref why) if why == DIED));
        assert_eq!(tried.get(), 1);
        // A first child that ran out of time is never retried.
        let tried = std::cell::Cell::new(0);
        let got = retrying(What::Pdf, TIMEOUT, |_, _| {
            tried.set(tried.get() + 1);
            Outcome::Failed(TOO_LONG.into())
        });
        assert!(matches!(got, Outcome::Failed(ref why) if why == TOO_LONG));
        assert_eq!(tried.get(), 1);
    }

    #[test]
    fn a_child_that_runs_too_long_is_killed() {
        let dir = TempDir::new().unwrap();
        let rtf = write(&dir, "in.rtf", br"{\rtf1 x\par}");
        let started = Instant::now();
        match convert_by_test_child(
            What::Rtf,
            &rtf,
            Some("hang"),
            Duration::from_millis(500),
            MEMORY_LIMIT,
        ) {
            Outcome::Failed(why) => assert_eq!(why, TOO_LONG),
            other => panic!("{other:?}"),
        }
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    /// The job's memory limit stops a child that keeps allocating.
    #[cfg(windows)]
    #[test]
    fn a_child_over_its_memory_limit_is_stopped() {
        let dir = TempDir::new().unwrap();
        let rtf = write(&dir, "in.rtf", br"{\rtf1 x\par}");
        match convert_by_test_child(
            What::Rtf,
            &rtf,
            Some("eat"),
            Duration::from_secs(30),
            256 << 20,
        ) {
            Outcome::Failed(why) => assert_eq!(why, DIED),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn an_image_src_names_a_file_under_the_page_or_nothing() {
        let dir = std::path::absolute("pages").unwrap();
        let at = |src: &str| local_image_path(&dir, src);
        // Relative: under the page; escapes, query and fragment, `.`, `..`.
        assert_eq!(
            at("a_files/image001.png"),
            Some(dir.join("a_files").join("image001.png"))
        );
        assert_eq!(
            at("a_files\\image001.png"),
            Some(dir.join("a_files").join("image001.png"))
        );
        assert_eq!(at(" My%20Pic.png?v=2#top "), Some(dir.join("My Pic.png")));
        assert_eq!(at("a/./b/../c.png"), Some(dir.join("a").join("c.png")));
        assert_eq!(at("a//b.png"), Some(dir.join("a").join("b.png")));
        // Any scheme, file: included.
        for src in [
            "cid:logo@example.com",
            "http://example.com/a.png",
            "HTTPS://example.com/a.png",
            "about:blank",
            "javascript:x",
            "data:image/png;base64,AAAA",
            "file:///srv/a.png",
            "FILE:/srv/a.png",
            "file://localhost/x",
            "file://host/share/x.png",
            "file:a.png",
        ] {
            assert_eq!(at(src), None, "{src}");
        }
        // Absolute, rooted, drive, UNC and device paths, as written or
        // escaped; out of the folder; characters no name holds.
        for src in [
            "/srv/a.png",
            "/net/evil.example/x.png",
            "../../../net/x",
            "a/../../x.png",
            "..",
            "\\img\\a.png",
            "C:\\img\\a.png",
            "C:x.png",
            "\\\\host\\share\\x.png",
            "//host/share/x.png",
            "\\\\?\\UNC\\host\\share\\x.png",
            "\\\\.\\pipe\\x",
            "\\%3F%3F\\UNC\\h\\s\\x.png",
            "%5C%3F%3F%5CUNC%5Ch%5Cs%5Cx.png",
            "%2Fsrv%2Fa.png",
            "%5C%5Chost/share/x.png",
            "a%3Fb.png",
            "a%3A.png",
            "a%2A.png",
            "a%00.png",
            "a%7C.png",
            "%FF.png",
            ".. /x.png",
            "a./x.png",
            "a /x.png",
            "",
            ".",
            "./",
        ] {
            assert_eq!(at(src), None, "{src}");
        }
    }

    #[test]
    fn a_relative_page_folder_is_made_absolute() {
        for dir in [Path::new("."), Path::new("sub")] {
            let got = local_image_path(dir, "a_files/x.png").unwrap();
            assert!(got.is_absolute(), "{}", got.display());
            assert!(got.starts_with(std::path::absolute(dir).unwrap()));
        }
        assert_eq!(page_dir(None), None);
        assert_eq!(page_dir(Some(Path::new("p.htm"))), Some(PathBuf::from(".")));
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_stay_under_the_page() {
        let dir = Path::new("C:\\pages");
        let at = |src: &str| local_image_path(dir, src);
        assert_eq!(
            at("a_files\\image001.png"),
            Some(dir.join("a_files").join("image001.png"))
        );
        assert_eq!(at("C:\\img\\a.png"), None);
        assert_eq!(at("\\img\\a.png"), None);
        assert_eq!(at("d:/img/a.png"), None);
        assert_eq!(at("file:///C:/img/a.png"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_beside_the_page_is_not_followed() {
        let dir = TempDir::new().unwrap();
        let target = TempDir::new().unwrap();
        write(&target, "a.png", b"0123");
        std::fs::create_dir(dir.0.join("real")).unwrap();
        write(&dir, "real/b.png", b"4567");
        std::os::unix::fs::symlink(target.0.join("a.png"), dir.0.join("file.png")).unwrap();
        std::os::unix::fs::symlink(&target.0, dir.0.join("folder")).unwrap();
        assert_eq!(
            read_local_image(&dir.0, "real/b.png", 100).as_deref(),
            Some(&b"4567"[..])
        );
        assert_eq!(read_local_image(&dir.0, "file.png", 100), None);
        assert_eq!(read_local_image(&dir.0, "folder/a.png", 100), None);
        // The page's own folder may be reached through a link.
        assert_eq!(
            read_local_image(&dir.0.join("folder"), "a.png", 100).as_deref(),
            Some(&b"0123"[..])
        );
    }

    #[test]
    fn only_a_regular_file_within_the_limit_is_read() {
        let dir = TempDir::new().unwrap();
        write(&dir, "a.png", b"0123456789");
        std::fs::create_dir(dir.0.join("sub.png")).unwrap();
        assert_eq!(
            read_local_image(&dir.0, "a.png", 10).as_deref(),
            Some(&b"0123456789"[..])
        );
        assert_eq!(read_local_image(&dir.0, "a.png", 9), None);
        assert_eq!(read_local_image(&dir.0, "sub.png", 100), None);
        assert_eq!(read_local_image(&dir.0, "gone.png", 100), None);
        assert_eq!(read_local_image(&dir.0, "cid:a.png", 100), None);
        assert_eq!(read_local_image(&dir.0, "../a.png", 100), None);
        #[cfg(unix)]
        assert_eq!(read_local_image(Path::new("/"), "dev/zero", 100), None);
    }

    #[test]
    fn a_page_without_a_path_takes_only_its_data_images() {
        let page = b"<p>x<img src=\"data:image/gif;base64,R0lGODlhAQABAAAAACw=\"><img src=a.png width=5 height=5></p>";
        let c = convert_bytes(What::Html, page, None).unwrap().unwrap();
        assert!(c.base.is_some(), "the media's package");
        let pkg = docxcore::package::load_package(&c.docx()).unwrap();
        let media: Vec<&str> = pkg
            .part_names()
            .into_iter()
            .filter(|n| n.starts_with("word/media/"))
            .collect();
        // The GIF and the placeholder.
        assert_eq!(media.len(), 2, "{media:?}");
        // The document was moved out of the package, not cloned. A load
        // keeps the paragraph's `w:spacing` (#1979) as its shadow too.
        let mut loaded = pkg.document;
        for b in &mut loaded.body {
            if let docxcore::model::Block::Paragraph(p) = b {
                p.props.shadow.clear();
            }
        }
        assert_eq!(c.doc, loaded);
    }

    /// A page's SVG and WebP pictures (#1898) come along as PNG, the SVG
    /// kept beside its PNG and named by the picture's `asvg:svgBlip`.
    #[test]
    fn a_pages_svg_and_webp_pictures_are_converted() {
        use std::io::Cursor;
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="30" height="10"><rect width="30" height="10" fill="red"/></svg>"#;
        let mut webp = Vec::new();
        image::RgbaImage::from_pixel(6, 3, image::Rgba([0, 0, 255, 255]))
            .write_to(&mut Cursor::new(&mut webp), image::ImageFormat::WebP)
            .unwrap();
        let svg_uri = format!("data:image/svg+xml,{}", svg.replace('#', "%23"));
        let webp_uri = format!("data:image/webp;base64,{}", base64(&webp));
        let page = format!("<p>x<img src='{svg_uri}'><img src='{webp_uri}'></p>");
        let c = convert_bytes(What::Html, page.as_bytes(), None)
            .unwrap()
            .unwrap();
        let pkg = docxcore::package::load_package(&c.docx()).unwrap();
        let mut media: Vec<&str> = pkg
            .part_names()
            .into_iter()
            .filter(|n| n.starts_with("word/media/"))
            .collect();
        media.sort();
        let ext = |n: &&str| n.rsplit('.').next().unwrap().to_string();
        let mut exts: Vec<String> = media.iter().map(ext).collect();
        exts.sort();
        assert_eq!(exts, ["png", "png", "svg"], "{media:?}");
        let svg_part = media.iter().find(|n| n.ends_with(".svg")).unwrap();
        assert_eq!(pkg.part(svg_part), Some(svg.as_bytes()));
        // Every PNG is a real one the suite draws.
        for n in media.iter().filter(|n| n.ends_with(".png")) {
            assert!(image::load_from_memory(pkg.part(n).unwrap()).is_ok(), "{n}");
        }
        let pics: Vec<&str> = c
            .doc
            .body
            .iter()
            .filter_map(|b| match b {
                docxcore::model::Block::Paragraph(p) => Some(p),
                _ => None,
            })
            .flat_map(|p| &p.content)
            .filter_map(|i| match i {
                docxcore::model::Inline::Raw(r) if docxcore::image::inline_extent(r).is_some() => {
                    Some(r.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(pics.len(), 2);
        // Sized by the SVG's own size and the WebP's pixels.
        assert_eq!(
            docxcore::image::inline_extent(pics[0]),
            Some((30 * 9525, 10 * 9525))
        );
        assert_eq!(
            docxcore::image::inline_extent(pics[1]),
            Some((6 * 9525, 3 * 9525))
        );
        assert_eq!(docxcore::image::inline_embeds(pics[0]).len(), 2);
        assert_eq!(docxcore::image::inline_embeds(pics[1]).len(), 1);
    }

    fn base64(bytes: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::new();
        for c in bytes.chunks(3) {
            let n = c.iter().fold(0u32, |a, &b| (a << 8) | u32::from(b)) << (8 * (3 - c.len()));
            for k in 0..=c.len() {
                out.push(T[(n >> (18 - 6 * k) & 63) as usize] as char);
            }
            for _ in c.len()..3 {
                out.push('=');
            }
        }
        out
    }

    /// A single-file Web Page (MHTML, #1898): its picture comes from its
    /// part, and a src no part holds is an absolute `file:` URL (the root's
    /// location), which is never read, though a file of that name is
    /// beside the page.
    #[test]
    fn a_single_file_web_page_takes_its_pictures_from_its_parts() {
        let dir = TempDir::new().unwrap();
        // A real GIF, in the page's folder under the name the missing src
        // has: never read.
        let gif = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;";
        std::fs::create_dir(dir.0.join("doc_files")).unwrap();
        write(&dir, "doc_files/gone.gif", gif);
        let page = "MIME-Version: 1.0\r\n\
            Content-Type: multipart/related; boundary=\"b\"\r\n\r\n\
            --b\r\n\
            Content-Location: file:///C:/X/doc.htm\r\n\
            Content-Type: text/html; charset=\"utf-8\"\r\n\r\n\
            <p>x<img src=doc_files/image001.gif width=5 height=5>\
            <img src=doc_files/gone.gif width=5 height=5></p>\r\n\
            --b\r\n\
            Content-Location: file:///C:/X/doc_files/image001.gif\r\n\
            Content-Transfer-Encoding: base64\r\n\
            Content-Type: image/gif\r\n\r\n\
            R0lGODlhAQABAAAAACw=\r\n\
            --b--\r\n";
        let path = dir.0.join("doc.mht");
        std::fs::write(&path, page).unwrap();
        assert_eq!(
            docxcore::import::sniff(page.as_bytes(), "mht"),
            docxcore::import::Format::Html
        );
        let c = convert_bytes(What::Html, page.as_bytes(), Some(&path))
            .unwrap()
            .unwrap();
        let pkg = docxcore::package::load_package(&c.docx()).unwrap();
        let media: Vec<Vec<u8>> = pkg
            .part_names()
            .into_iter()
            .filter(|n| n.starts_with("word/media/"))
            .map(|n| pkg.part(n).unwrap().to_vec())
            .collect();
        // The part's GIF and the placeholder for the other.
        assert_eq!(media.len(), 2);
        assert!(media.iter().any(|m| m.starts_with(b"GIF89a")));
        assert!(!media.iter().any(|m| m.as_slice() == gif));
    }
}
