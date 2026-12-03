//! The suite's **opt-in** UI test harness surface: a [`ctlcore`] control server
//! that lets a test script drive this instance by verbs instead of by synthetic
//! desktop input.
//!
//! Wiring follows `docxy/src/control.rs` — the same `ctlcore::serve` listener,
//! the same token check (inside ctlcore), the same `reply_ok`/`reply_err`
//! shapes — so there is one style of control surface in the repo rather than
//! two. What differs is the pump: the terminal editor owns its event loop and
//! can select over requests, while here the app's thread belongs to gpui, so
//! requests are drained on an app task (see [`attach`]) and dispatched to the
//! registry's selected window.
//!
//! ## Two things this module refuses to do
//!
//! 1. **Start without isolation.** `--harness` is only honoured when
//!    `DOCXY_CONFIG_DIR` names a directory that is not the real config root.
//!    Task 1 measured why an `APPDATA` override cannot stand in for it:
//!    `dirs::config_dir()` asks the Windows known-folder API and ignores
//!    `APPDATA` entirely, so a test instance relying on it would keep writing
//!    `session.json` and the hot sidecars into the user's own profile — over
//!    the documents they have open. See [`gate`].
//! 2. **Publish its socket somewhere else.** The discovery file goes under
//!    [`control_dir`] — derived from the sandbox root — rather than through
//!    `ctlcore::config_ctl_dir`, which does its own `APPDATA` lookup and could
//!    put the socket in a different sandbox from the session state.
//!
//! Without the flag the separate Project-only control server runs instead;
//! harness verbs and its UI dialog overrides remain disabled.

use crate::control::{Done, WmChar};
use crate::windows;
use crate::{CONFIG_DIR_ENV, RefTarget, SheetView};
use ctlcore::json::Json;
use docxcore::editor::{Editor, FlatDocument, StoryOffset};
use docxcore::model::VertAlign;
use gpui::{
    App, AppContext as _, Bounds, Context, Edges, EntityInputHandler as _, Hsla, KeyDownEvent,
    KeyUpEvent, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, PlatformInput, Point, ScrollDelta, ScrollWheelEvent, TouchPhase, Window, point, px,
    size,
};
use gpui_component::ActiveTheme;
use gridcore::sheet::{cell_name, parse_cell_name, parse_range_name};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

/// The command-line flag that turns the harness on.
pub const HARNESS_FLAG: &str = "--harness";

/// The environment variable that turns the harness on, for launchers that
/// cannot add an argument (equivalent to passing [`HARNESS_FLAG`]).
pub const HARNESS_ENV: &str = "DOCXY_HARNESS";

/// The command-line flag that opens every workbook on the line read-only
/// (#882). On Windows Excel's `/r` spelling works too; see [`is_read_only_flag`].
pub const READ_ONLY_FLAG: &str = "--read-only";

/// The app name the control surface publishes itself under. Not `"docxy"`: the
/// terminal editor already owns that, and a harness instance is a different
/// thing to address even though it is the same product.
const CTL_APP: &str = "suite";

// ---------------------------------------------------------------------------
// Command line
// ---------------------------------------------------------------------------

/// The command line, parsed. Everything that is not a flag is a candidate file
/// to open; whether it exists is the caller's business, so this stays pure.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Cli {
    /// `--harness` was passed.
    pub harness: bool,
    /// `--read-only` (or `/r` on Windows) was passed: every workbook on the
    /// line opens read-only (#882). Documents and projects open as usual.
    pub read_only: bool,
    /// `--version` (or `-V`) was passed: print the build info and exit (#1023).
    pub version: bool,
    /// Positional arguments, in order.
    pub files: Vec<PathBuf>,
    /// `--`-prefixed arguments that are not ours. Kept rather than silently
    /// dropped so a mistyped `--harnes` is reported instead of being treated as
    /// a file that does not exist and quietly ignored.
    pub unknown_flags: Vec<String>,
}

/// Parse the arguments *after* the executable name.
///
/// A literal `--` ends flag parsing, so a file genuinely named `--harness` can
/// still be opened.
pub fn parse_args<I: IntoIterator<Item = OsString>>(args: I) -> Cli {
    let mut cli = Cli::default();
    let mut positional_only = false;
    for arg in args {
        if !positional_only {
            if arg == "--" {
                positional_only = true;
                continue;
            }
            if arg == HARNESS_FLAG {
                cli.harness = true;
                continue;
            }
            if arg == "--version" || arg == "-V" {
                cli.version = true;
                continue;
            }
            if is_read_only_flag(&arg, cfg!(windows)) {
                cli.read_only = true;
                continue;
            }
            if let Some(s) = arg.to_str()
                && s.starts_with("--")
            {
                cli.unknown_flags.push(s.to_string());
                continue;
            }
        }
        cli.files.push(PathBuf::from(arg));
    }
    cli
}

/// Whether `arg` asks for a read-only open: [`READ_ONLY_FLAG`] anywhere,
/// and Excel's `/r` (either case) on Windows only. Elsewhere `/r` is an
/// absolute path, so it stays a file. `windows` is a parameter so both
/// platforms' rules are tested on either.
fn is_read_only_flag(arg: &OsStr, windows: bool) -> bool {
    arg == READ_ONLY_FLAG || (windows && (arg == "/r" || arg == "/R"))
}

/// Whether [`HARNESS_ENV`]'s value means "on". Unset is off; so are the usual
/// written-out falsehoods, so `DOCXY_HARNESS=0` in a shell profile does not
/// silently enable it. Anything else set is on — including a value that is not
/// valid UTF-8, which cannot be one of the off-words.
pub fn env_flag(value: Option<OsString>) -> bool {
    match value {
        None => false,
        Some(v) => match v.to_str() {
            None => true,
            Some(s) => !matches!(
                s.trim().to_ascii_lowercase().as_str(),
                "" | "0" | "false" | "no" | "off"
            ),
        },
    }
}

// ---------------------------------------------------------------------------
// The isolation gate
// ---------------------------------------------------------------------------

/// Decide whether a harness may start, returning the sandbox root it must use.
///
/// `over` is `DOCXY_CONFIG_DIR`'s value and `os_config` is `dirs::config_dir()`.
/// Refuses when the override is missing or blank, and when it points at the
/// real config directory — the two ways a mistyped invocation would end up
/// driving, and overwriting, the installed app's own state.
pub fn gate(over: Option<&OsStr>, os_config: Option<&Path>) -> Result<PathBuf, String> {
    let root = match over {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => {
            return Err(format!(
                "{HARNESS_FLAG} requires {CONFIG_DIR_ENV} to point at a throwaway directory. \
                 Without it this instance writes session.json and the hot sidecars into the \
                 installed app's config and overwrites whatever the user has open. \
                 (An APPDATA override is not isolation: dirs::config_dir() ignores it.)"
            ));
        }
    };
    if let Some(os) = os_config
        && (same_dir(&root, os) || resolves_same(&root, os))
    {
        return Err(format!(
            "{CONFIG_DIR_ENV} points at the real config directory ({}); \
             the harness will not drive the installed app's own state",
            os.display()
        ));
    }
    Ok(root)
}

/// Whether two paths name the same directory textually: separators, `.`/`..`,
/// and a trailing separator are noise, and Windows paths are case-insensitive.
/// This check does not require the proposed sandbox to exist.
pub fn same_dir(a: &Path, b: &Path) -> bool {
    norm(&lexical_normalize(a)) == norm(&lexical_normalize(b))
}

/// Whether two paths resolve to the same directory through their nearest
/// existing ancestors.
///
/// [`same_dir`] handles lexical `.`/`..` aliases, but filesystem aliases such as
/// an 8.3 short name or a junction laid over the profile need canonicalization.
/// Accepting one as a sandbox would make `session_path` and `hot_dir` write over
/// the user's own open documents, which is the single thing the gate exists to
/// stop.
///
/// Resolving the nearest existing ancestor matters for a new sandbox below a
/// junction as well as for an existing path. The remaining tail is appended and
/// normalized without creating anything on disk.
pub fn resolves_same(a: &Path, b: &Path) -> bool {
    let mut canonicalize = |path: &Path| std::fs::canonicalize(path);
    resolves_same_with(a, b, &mut canonicalize)
}

fn resolves_same_with<F>(a: &Path, b: &Path, resolve: &mut F) -> bool
where
    F: FnMut(&Path) -> std::io::Result<PathBuf>,
{
    match (
        resolve_for_compare_with(a, resolve),
        resolve_for_compare_with(b, resolve),
    ) {
        (Ok(ca), Ok(cb)) => norm(&ca) == norm(&cb),
        _ => false,
    }
}

fn resolve_for_compare_with<F>(path: &Path, resolve: &mut F) -> std::io::Result<PathBuf>
where
    F: FnMut(&Path) -> std::io::Result<PathBuf>,
{
    for ancestor in path.ancestors() {
        let candidate = if ancestor.as_os_str().is_empty() {
            Path::new(".")
        } else {
            ancestor
        };
        if let Ok(mut base) = resolve(candidate) {
            let tail = path.strip_prefix(ancestor).unwrap_or(path);
            base.push(tail);
            return Ok(lexical_normalize(&base));
        }
    }
    resolve(path)
}

fn lexical_normalize(path: &Path) -> PathBuf {
    use std::path::Component;

    let mut base = PathBuf::new();
    let mut rooted = false;
    let mut tail: Vec<OsString> = Vec::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) => base.push(component.as_os_str()),
            Component::RootDir => {
                base.push(component.as_os_str());
                rooted = true;
            }
            Component::CurDir => {}
            Component::ParentDir => match tail.last() {
                Some(last) if last != ".." => {
                    tail.pop();
                }
                _ if !rooted => tail.push(OsString::from("..")),
                _ => {}
            },
            Component::Normal(name) => tail.push(name.to_os_string()),
        }
    }
    for component in tail {
        base.push(component);
    }
    base
}

/// A path reduced to what a comparison should care about: forward separators,
/// no trailing one, and folded case on Windows.
fn norm(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = s.trim_end_matches('/').to_string();
    if cfg!(windows) { s.to_lowercase() } else { s }
}

// ---------------------------------------------------------------------------
// The control server
// ---------------------------------------------------------------------------

/// Where this instance publishes its discovery file: `<root>/suite/ctl`.
/// Derived from the sandbox root rather than looked up, so the socket and the
/// session state can never land in two different places.
pub fn control_dir(root: &Path) -> PathBuf {
    root.join(CTL_APP).join("ctl")
}

/// Where the `capture` verb leaves its pixels: inside the sandbox, beside the
/// control socket, one file that each capture overwrites. A driver reads it
/// straight after the reply, and a full window is several megabytes, so
/// keeping every capture would fill a run's directory for nothing.
#[cfg(any(test, feature = "harness-capture"))]
pub fn capture_path(root: &Path) -> PathBuf {
    root.join(CTL_APP).join("capture").join("last.rgba")
}

/// The desktop pixel the offscreen image's (0,0) corresponds to, computed by
/// the same [`screen_rect`] that `rect` answers with — so a region's rect minus
/// this origin is exactly where the region sits in the image, rounding and
/// all, and the driver's existing crop needs no second opinion about it.
#[cfg(any(test, feature = "harness-capture"))]
pub fn content_origin(win_origin: (f32, f32), scale: f32) -> (i32, i32) {
    let r = screen_rect((0.0, 0.0, 0.0, 0.0), win_origin, scale);
    (r.x, r.y)
}

/// What a build without offscreen capture answers `capture` with.
#[cfg(any(test, not(feature = "harness-capture")))]
pub const CAPTURE_UNAVAILABLE: &str = "this build cannot capture offscreen: rebuild the suite \
     with `--features harness-capture` (macOS only) to take pictures of a harness window";

/// This instance's control name. A normal instance is
/// `suite-<AGWINTERM_SESSION_ID|pid>`, the convention the terminal editors use,
/// so an agent can address the suite in its pane. A harness instance is always
/// `suite-<pid>` (#697): it inherits the pane id of whatever terminal launched
/// it, so every instance started from one pane would share one name, and a
/// launcher that knows only the pid it started could never find it.
pub fn instance_name(harness: bool) -> String {
    let session = std::env::var("AGWINTERM_SESSION_ID").ok();
    instance_name_for(harness, session.as_deref(), std::process::id())
}

/// [`instance_name`] with the environment passed in.
fn instance_name_for(harness: bool, session_id: Option<&str>, pid: u32) -> String {
    let session_id = if harness { None } else { session_id };
    ctlcore::instance_name_from(CTL_APP, session_id, pid)
}

/// The marker a script's `start screen` line has the runner put in the
/// sandbox's config root (#806): `<root>/docxy/start-screen`.
pub fn start_screen_marker(root: &Path) -> PathBuf {
    root.join("docxy").join("start-screen")
}

/// Whether this harness instance starts on the Start screen rather than the
/// sample document its other cases assume. Asked only under `--harness`, and
/// only of the config root the runner sandboxed, so a product run never reads it.
pub fn start_screen_requested() -> bool {
    start_screen_marker(&crate::config_root()).is_file()
}

/// The marker a script's `ext fixture` line has the runner put in the
/// sandbox's config root (#1873): `<root>/docxy/ext-fixture`.
pub fn ext_fixture_marker(root: &Path) -> PathBuf {
    root.join("docxy").join("ext-fixture")
}

/// Whether this harness instance draws Mail tabs with the test extension
/// (`ext_fixture`). Asked only under `--harness`, and only of the sandboxed
/// config root, as [`start_screen_requested`] is.
pub fn ext_fixture_requested() -> bool {
    ext_fixture_marker(&crate::config_root()).is_file()
}

/// Whether the marker asks for the test extension's ribbon (#1870): it
/// reads `ribbon` (`uiharness`'s `ext fixture ribbon` line).
pub fn ext_fixture_ribbon_requested() -> bool {
    std::fs::read(ext_fixture_marker(&crate::config_root()))
        .is_ok_and(|b| b.trim_ascii() == b"ribbon")
}

/// Start the control server for a config root at `root`, named for the mode
/// it serves (see [`instance_name`]).
pub fn start(
    root: &Path,
    harness: bool,
) -> std::io::Result<(ctlcore::Server, Receiver<ctlcore::Request>)> {
    ctlcore::serve(&control_dir(root), &instance_name(harness))
}

/// Bring the harness up: drain requests on an app task, apply each one to
/// the app, and answer it. The link is owned by the registry for the run.
pub fn attach(
    server: ctlcore::Server,
    rx: Receiver<ctlcore::Request>,
    window: &mut Window,
    cx: &mut App,
) {
    let mut link = crate::control::attach_with_dispatch(
        server,
        rx,
        window,
        cx,
        dispatch,
        hit_tests_rendered_frame,
    );
    link.harness = true;
    // The registry owns the link for the run: the harness surface must not
    // die with the window that attached it (#587 r1 M4). The harness flag
    // itself is set on every built view by the window-opening path.
    windows::keep_link(cx, link);
}

// ---------------------------------------------------------------------------
// Verbs
// ---------------------------------------------------------------------------

/// The most cells a `drag` verb walks through. A pointer crosses every cell on
/// its way, and so does the verb — but a drag across a thousand rows would run
/// a thousand `sheet_drag_over` calls for a selection its last one decides.
/// Beyond this the path is sampled; the ends are always kept, so the selection
/// is the same and only the cells swept in between are fewer.
const MAX_DRAG_STEPS: usize = 256;

// ---- argument parsing (pure) ----------------------------------------------

/// A required string argument.
pub fn arg_str<'a>(args: &'a Json, key: &str) -> Result<&'a str, String> {
    match args.get(key) {
        Some(Json::Str(s)) => Ok(s),
        Some(_) => Err(format!("'{key}' must be a string")),
        None => Err(format!("missing argument '{key}'")),
    }
}

/// A required non-negative integer argument.
pub fn arg_usize(args: &Json, key: &str) -> Result<usize, String> {
    match args.get(key) {
        Some(v) => v
            .as_usize()
            .ok_or_else(|| format!("'{key}' must be a whole number, not below zero")),
        None => Err(format!("missing argument '{key}'")),
    }
}

/// What `arm-task` asks for (#2195): a ticker every `every_ms` ms, `times`
/// times, or (`"stop": true`) none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TickerArgs {
    Arm { every_ms: u64, times: u32 },
    Stop,
}

/// `arm-task`'s arguments: `{"every_ms": 10..=1000, "times": 1..=2000}` or
/// `{"stop": true}`, nothing else.
fn ticker_args(args: &Json) -> Result<TickerArgs, String> {
    const SHAPE: &str = "arm-task takes {\"every_ms\": 10 to 1000, \"times\": 1 to 2000} \
                         or {\"stop\": true}";
    let Json::Obj(fields) = args else {
        return Err(SHAPE.into());
    };
    if let Some((k, _)) = fields
        .iter()
        .find(|(k, _)| !matches!(k.as_str(), "every_ms" | "times" | "stop"))
    {
        return Err(format!("unknown argument '{k}': {SHAPE}"));
    }
    match args.get("stop") {
        None => {}
        Some(Json::Bool(true)) if fields.len() == 1 => return Ok(TickerArgs::Stop),
        Some(_) => return Err(SHAPE.into()),
    }
    let whole = |key: &str, lo: f64, hi: f64| -> Result<f64, String> {
        args.get(key)
            .and_then(Json::as_f64)
            .filter(|n| n.fract() == 0.0 && (lo..=hi).contains(n))
            .ok_or_else(|| format!("'{key}' must be a whole number from {lo} to {hi}: {SHAPE}"))
    };
    Ok(TickerArgs::Arm {
        every_ms: whole("every_ms", 10.0, 1000.0)? as u64,
        times: whole("times", 1.0, 2000.0)? as u32,
    })
}

/// `window-new`'s optional `tab` argument (#587): absent (or null) means
/// the active tab moves; a present one names the tab and must be a whole
/// number, not below zero.
fn window_new_tab_arg(args: &Json) -> Result<Option<usize>, String> {
    match args.get("tab") {
        None | Some(Json::Null) => Ok(None),
        Some(v) => v
            .as_usize()
            .map(Some)
            .ok_or_else(|| "'tab' must be a whole number, not below zero".to_string()),
    }
}

/// An optional boolean argument, defaulting to `false`.
pub fn arg_flag(args: &Json, key: &str) -> Result<bool, String> {
    match args.get(key) {
        None | Some(Json::Null) => Ok(false),
        Some(Json::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("'{key}' must be true or false")),
    }
}

/// One A1 cell reference. Deliberately strict: `A0`, `A1:B2` and `banana` are
/// all refusals rather than a silent clamp to a cell that exists, because a
/// test that drove the wrong cell would still pass.
pub fn parse_cell(text: &str) -> Result<(u32, u32), String> {
    parse_cell_name(text.trim())
        .ok_or_else(|| format!("'{text}' is not a cell reference (expected something like B3)"))
}

/// A required A1 cell argument.
pub fn cell_arg(args: &Json, key: &str) -> Result<(u32, u32), String> {
    parse_cell(arg_str(args, key)?)
}

/// The two ends of a drag: the cell it starts on and the cell it ends on.
pub type DragEnds = ((u32, u32), (u32, u32));

/// The two ends of a `drag`, given either as `from`/`to` cells or as one
/// `range`. Both spellings resolve to the same press-and-sweep.
pub fn drag_args(args: &Json) -> Result<DragEnds, String> {
    if let Some(v) = args.get("range") {
        let text = v
            .as_str()
            .ok_or_else(|| "'range' must be a string".to_string())?;
        let (r0, c0, r1, c1) = parse_range_name(text.trim())
            .ok_or_else(|| format!("'{text}' is not a range (expected something like A1:C5)"))?;
        return Ok(((r0, c0), (r1, c1)));
    }
    Ok((cell_arg(args, "from")?, cell_arg(args, "to")?))
}

/// What a document refuses to be saved as.
const DOC_SAVE_FORMATS: &str =
    "Documents can be saved as .docx, .docm, .dotx, .dotm, .rtf, .txt, .md or .html";

/// The extension `save-as` gives a path that has none, for a `format`.
fn format_extension(format: &str) -> Option<&'static str> {
    Some(match format {
        "docx" => ".docx",
        "docm" => ".docm",
        "dotx" => ".dotx",
        "dotm" => ".dotm",
        "rtf" => ".rtf",
        "txt" => ".txt",
        "md" => ".md",
        "html" => ".docx.html",
        "xlsx" => ".xlsx",
        "xlsm" => ".xlsm",
        "xltx" => ".xltx",
        "xltm" => ".xltm",
        "yppx" => ".yppx",
        "xml" => ".xml",
        _ => return None,
    })
}

/// What a document Save As to a name Word refuses says (#807).
const DOC_BAD_NAME: &str =
    "That file name is not valid: a document name cannot contain \\ / : * ? \" < > or |";

/// Whether the last piece of a typed document path (after `/` or `\`, on
/// every platform) is a name Word's Save As accepts: none of
/// `: * ? " < > |`. A relative `a:name` is refused here, and on Windows
/// `save_as_target` refuses any drive-relative path (`c:sub\x.docx`); an absolute `C:\dir\x.docx` passes, its drive being
/// before the last separator. On Unix, where `\` is no separator, the
/// resolved name is checked for one too (`save_as_target`), so `dir\x.docx`
/// is refused there as Word never names a file with it.
fn doc_name_ok(raw: &str) -> bool {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    !last.contains([':', '*', '?', '"', '<', '>', '|'])
}

/// The format a document path saves as, by the app's own rule
/// ([`crate::html_bundle::doc_target`], which `save_doc_tab` writes by), or
/// the refusal. A name naming no format is refused: `save_doc_tab` refuses
/// it too.
fn doc_save_format(path: &Path, html_ok: bool) -> Result<&'static str, String> {
    use crate::html_bundle::DocTarget;
    match crate::html_bundle::doc_target(path, crate::is_markdown_path(path)) {
        DocTarget::Markdown => Ok("md"),
        DocTarget::Html if html_ok => Ok("html"),
        DocTarget::Html => Err("this build cannot write editable HTML (.html)".into()),
        DocTarget::Text => Ok("txt"),
        DocTarget::Rtf => Ok("rtf"),
        DocTarget::Docx(Some(kind)) => Ok(kind.extension()),
        DocTarget::Docx(None) => Err(DOC_SAVE_FORMATS.into()),
    }
}

/// Resolve a `save-as` request to the file the dialog would have answered
/// with and the format it writes (#699). `raw` is the path as given: a
/// relative one resolves against `base`, the active file's directory, where
/// the dialog opens; a path with no extension takes `format`'s, or the tab
/// kind's default (the Save As dialog's first filter: for a Project the type
/// its Save As proposes for the plan bound to `opened`, see
/// [`save_types`]). The extension rules are the app's own:
/// `sheet_save_target`, the project formats registry's `save_target` (the
/// built-ins and any type a format plugin writes), and [`doc_save_format`].
/// A workbook target also passes `sheet_save_as_name`, the name Excel's Save
/// As refuses (#804). `format`, when given, must be one the tab kind saves;
/// a workbook's or plan's must agree with an explicit extension, while a
/// document's name whose extension saves as another format (or none) takes
/// the format's extension appended, as Word's Save As does (`notes.txt` as
/// docx is `notes.txt.docx`, #807). A document name holding a character
/// Word refuses is refused with [`DOC_BAD_NAME`] before anything else.
pub(crate) fn save_as_target(
    kind: crate::Kind,
    base: Option<&Path>,
    opened: Option<&Path>,
    raw: &str,
    format: Option<&str>,
    html_ok: bool,
) -> Result<(PathBuf, &'static str), String> {
    use crate::Kind;
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("save-as needs a non-empty 'path'".into());
    }
    // Formats are named like extensions, in any case.
    let format = format.map(|f| f.trim().to_ascii_lowercase());
    if format.as_deref() == Some("") {
        return Err("'format' must not be empty; leave it out to go by the extension".into());
    }
    let format = format.as_deref();
    if kind == Kind::Docx && !doc_name_ok(raw) {
        return Err(DOC_BAD_NAME.into());
    }
    let given = PathBuf::from(raw);
    // A Windows drive-relative `c:sub\x.docx` would replace the folder in
    // the join below: Word never reads a name as one.
    if kind == Kind::Docx
        && matches!(
            given.components().next(),
            Some(std::path::Component::Prefix(_))
        )
        && !given.has_root()
    {
        return Err(DOC_BAD_NAME.into());
    }
    let mut path = if given.is_absolute() {
        given
    } else {
        base.ok_or(
            "this tab has never been saved, so a relative 'path' has no folder: give an absolute path",
        )?
        .join(given)
    };
    if kind == Kind::Docx
        && path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().contains('\\'))
    {
        return Err(DOC_BAD_NAME.into());
    }
    let projects = crate::project_formats::global();
    let kind_formats: Vec<&'static str> = match kind {
        Kind::Docx => vec!["docx", "docm", "dotx", "dotm", "rtf", "txt", "md", "html"],
        Kind::Xlsx => crate::SHEET_EXTENSIONS.to_vec(),
        Kind::Project => projects
            .save_types(opened)
            .into_iter()
            .map(|(_, ext)| ext)
            .collect(),
        Kind::Look | Kind::Help | Kind::Pdf | Kind::Ext(_) => {
            return Err("this tab cannot be saved as a file".into());
        }
    };
    if let Some(f) = format {
        if !kind_formats.contains(&f) {
            // The kind's own refusal, in its own rule's words: the rule is
            // asked about an extension no kind saves, so it always refuses.
            let foreign = Path::new("x.not-a-format");
            return Err(match kind {
                Kind::Xlsx => crate::sheet_save_target(foreign).err(),
                Kind::Project => projects.registry.save_target(foreign).err(),
                _ => None,
            }
            .unwrap_or_else(|| DOC_SAVE_FORMATS.into()));
        }
    }
    // Only a name with an extension of its own takes the format's appended
    // (#807): `..` resolves to no name, so the default below gives it none.
    let own_extension = path.extension().is_some();
    if path.extension().is_none() {
        // A format plugin's type is named by its extension.
        let format = format.unwrap_or(kind_formats[0]);
        let ext = format_extension(format).map_or_else(|| format!(".{format}"), String::from);
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(ext);
        path.set_file_name(name);
    }
    let (path, written) = match kind {
        Kind::Xlsx => {
            let path = crate::sheet_save_target(&path)?;
            // Excel's name and length rule (#804), before "already exists".
            crate::sheet_save_as_name(&path)?;
            // The target keeps a workbook extension: its kind is the format.
            let written =
                gridcore::xlsx::SpreadsheetKind::from_path(&path).map_or("xlsx", |k| k.extension());
            (path, written)
        }
        Kind::Project => {
            let path = projects.registry.save_target(&path)?;
            // The target keeps a writable extension: its type is the format.
            let ext = projcore::formats::extension(&path);
            let written = kind_formats
                .iter()
                .copied()
                .find(|f| f.eq_ignore_ascii_case(ext))
                .unwrap_or(projcore::formats::DEFAULT_SAVE_EXTENSION);
            (path, written)
        }
        _ => {
            // Word appends the chosen type's extension to a name whose own
            // extension names another type (#807).
            if let Some(f) =
                format.filter(|f| own_extension && doc_save_format(&path, html_ok).ok() != Some(*f))
            {
                let ext = match f {
                    "html" => ".html",
                    f => format_extension(f).unwrap_or_default(),
                };
                let mut name = path.file_name().unwrap_or_default().to_os_string();
                name.push(ext);
                path.set_file_name(name);
            }
            let written = doc_save_format(&path, html_ok)?;
            (path, written)
        }
    };
    if let Some(f) = format.filter(|f| *f != written) {
        return Err(format!(
            "'format' {f} does not match {}, which saves as {written}",
            path.file_name().unwrap_or_default().to_string_lossy()
        ));
    }
    Ok((path, written))
}

/// The types the Save As dialog lists for a tab of `kind`, in its order:
/// each filter's name and extensions. The same lists the dialogs are built
/// from: a document's `save_filters` (`html` when the tab can be saved as
/// editable HTML), the workbook types, and the project formats registry's
/// writable types for a plan bound to `opened` (the type its Save As
/// proposes first, then the built-ins and any a format plugin writes). The
/// dialog opens on the first.
fn save_types(
    kind: crate::Kind,
    html: bool,
    opened: Option<&Path>,
) -> Result<Vec<(&'static str, Vec<&'static str>)>, String> {
    use crate::Kind;
    Ok(match kind {
        Kind::Docx => crate::doc_export::save_filters(html, None)
            .into_iter()
            .map(|f| (f.filter_name(), f.extensions().to_vec()))
            .collect(),
        Kind::Xlsx => vec![(crate::SHEET_SAVE_FILTER, crate::SHEET_EXTENSIONS.to_vec())],
        Kind::Project => crate::project_formats::global()
            .save_types(opened)
            .into_iter()
            .map(|(label, ext)| (label, vec![ext]))
            .collect(),
        Kind::Look | Kind::Help | Kind::Pdf | Kind::Ext(_) => {
            return Err("this tab cannot be saved as a file".into());
        }
    })
}

/// A cell or range argument (`"A1"` or `"A1:C5"`), as its two corners.
pub fn range_arg(args: &Json, key: &str) -> Result<DragEnds, String> {
    let text = arg_str(args, key)?.trim();
    if let Some((r0, c0, r1, c1)) = parse_range_name(text) {
        return Ok(((r0, c0), (r1, c1)));
    }
    let cell = parse_cell(text)
        .map_err(|_| format!("'{text}' is not a cell or a range (expected A1 or A1:C5)"))?;
    Ok((cell, cell))
}

/// The cells a pointer dragged from `from` to `to` would cross, in order,
/// starting with `from` itself — a real drag always moves inside its origin
/// cell before it crosses a boundary, and that first move is what plants the
/// selection.
///
/// The path is the straight line between the two, sampled once per cell of the
/// longer axis (and no more than [`MAX_DRAG_STEPS`] times), with consecutive
/// repeats collapsed. `to` is always the last cell.
pub fn drag_path(from: (u32, u32), to: (u32, u32)) -> Vec<(u32, u32)> {
    let (r0, c0) = (from.0 as i64, from.1 as i64);
    let (r1, c1) = (to.0 as i64, to.1 as i64);
    let span = (r1 - r0).abs().max((c1 - c0).abs()) as usize;
    let steps = span.min(MAX_DRAG_STEPS);
    let mut path = vec![from];
    for i in 1..=steps {
        let f = i as f64 / steps as f64;
        let r = r0 + ((r1 - r0) as f64 * f).round() as i64;
        let c = c0 + ((c1 - c0) as f64 * f).round() as i64;
        let cell = (r as u32, c as u32);
        if path.last() != Some(&cell) {
            path.push(cell);
        }
    }
    if path.last() != Some(&to) {
        path.push(to);
    }
    path
}

/// The keys a `key` verb accepts by name — gpui's own spelling, so a test says
/// what the platform would deliver. Single characters are keys too and are not
/// in this list.
const NAMED_KEYS: &[&str] = &[
    "enter",
    "escape",
    "tab",
    "backspace",
    "delete",
    "insert",
    "home",
    "end",
    "pageup",
    "pagedown",
    "up",
    "down",
    "left",
    "right",
    "space",
    "menu",
    "alt",
];

/// Parse a key spec — `enter`, `ctrl+c`, `shift+down`, `ctrl+shift+z`, `A` —
/// into the keystroke the platform would have delivered.
///
/// Shaped to match gpui's Windows key handling, because the app reads both
/// halves: `key` is the character printed on the key (a letter stays lower
/// case, with `shift` set beside it), and `key_char` is what would have been
/// typed — `None` under Ctrl/Alt/Win, since those produce control characters
/// the platform filters out, and `None` for the named keys for the same reason.
/// Getting this wrong would make `ctrl+c` type a "c" into a cell.
pub fn parse_key(spec: &str) -> Result<Keystroke, String> {
    let s = spec.trim();
    if s.is_empty() {
        return Err("expected a key like 'enter', 'ctrl+c' or 'shift+down'".to_string());
    }
    // A trailing '+' is the plus KEY, not an empty one ("+", "ctrl++").
    let (mods, key) = match s.strip_suffix('+') {
        Some(rest) => (rest, "+"),
        None => match s.rsplit_once('+') {
            Some((m, k)) => (m, k),
            None => ("", s),
        },
    };
    let mut modifiers = gpui::Modifiers::default();
    for m in mods.split('+').filter(|p| !p.is_empty()) {
        match m.trim().to_ascii_lowercase().as_str() {
            "ctrl" | "control" => modifiers.control = true,
            "shift" => modifiers.shift = true,
            "alt" | "option" => modifiers.alt = true,
            "cmd" | "win" | "super" | "meta" | "platform" => modifiers.platform = true,
            other => return Err(format!("unknown modifier '{other}' in key '{spec}'")),
        }
    }
    if key.is_empty() {
        return Err(format!("'{spec}' names modifiers but no key"));
    }
    let mut chars = key.chars();
    let (key, key_char) = match (chars.next(), chars.next()) {
        // A single character: the key itself. An upper-case letter is that key
        // WITH shift, which is how the platform reports it.
        (Some(ch), None) => {
            if ch.is_uppercase() {
                modifiers.shift = true;
            }
            (
                ch.to_lowercase().to_string(),
                Some(if modifiers.shift {
                    ch.to_uppercase().to_string()
                } else {
                    ch.to_string()
                }),
            )
        }
        _ => {
            let name = key.trim().to_ascii_lowercase();
            let known = NAMED_KEYS.contains(&name.as_str())
                || (name.starts_with('f')
                    && name[1..]
                        .parse::<u32>()
                        .is_ok_and(|n| (1..=24).contains(&n)));
            if !known {
                return Err(format!(
                    "unknown key '{key}' (a single character, or one of: {}, f1..f24)",
                    NAMED_KEYS.join(", ")
                ));
            }
            // Space is the one named key that types something.
            let ch = (name == "space").then(|| " ".to_string());
            (name, ch)
        }
    };
    // Ctrl/Alt/Win turn what would have been typed into a control character,
    // which the platform drops — so a chord carries no `key_char` at all.
    let typed = !(modifiers.control || modifiers.alt || modifiers.platform);
    Ok(Keystroke {
        modifiers,
        key,
        key_char: key_char.filter(|_| typed),
    })
}

/// The keystrokes that typing `text` would deliver, one per character.
pub fn typed_keys(text: &str) -> Result<Vec<Keystroke>, String> {
    if text.is_empty() {
        return Err("'text' is empty; there is nothing to type".to_string());
    }
    let mut out = Vec::new();
    for ch in text.chars() {
        let stroke = match ch {
            '\r' => continue, // a CRLF types one Enter, not two
            '\n' => Keystroke {
                modifiers: gpui::Modifiers::default(),
                key: "enter".into(),
                key_char: None,
            },
            '\t' => Keystroke {
                modifiers: gpui::Modifiers::default(),
                key: "tab".into(),
                key_char: None,
            },
            // Space and every other printable character type as the input
            // handler types a composed commit (#1072).
            c => crate::text_input::char_stroke(c).ok_or_else(|| {
                format!(
                    "'text' contains the control character U+{:04X}; use the 'key' verb for those",
                    c as u32
                )
            })?,
        };
        out.push(stroke);
    }
    if out.is_empty() {
        return Err("'text' is empty; there is nothing to type".to_string());
    }
    Ok(out)
}

// ---- theme preference and OS appearance (pure) ------------------------------

/// The `theme-set` verb's `theme`: `light`, `dark` or `auto` (follow the OS).
pub(crate) fn parse_theme_pref(name: &str) -> Result<crate::ThemePref, String> {
    match name.trim().to_ascii_lowercase().as_str() {
        "light" => Ok(crate::ThemePref::Light),
        "dark" => Ok(crate::ThemePref::Dark),
        "auto" => Ok(crate::ThemePref::Auto),
        other => Err(format!("unknown theme '{other}' (light, dark or auto)")),
    }
}

/// [`parse_theme_pref`]'s inverse.
pub(crate) fn theme_pref_name(pref: crate::ThemePref) -> &'static str {
    match pref {
        crate::ThemePref::Light => "light",
        crate::ThemePref::Dark => "dark",
        crate::ThemePref::Auto => "auto",
    }
}

/// The `appearance-set` verb's `appearance`: the OS's `light` or `dark`
/// (#1075), played through the same handler gpui's appearance observer calls.
pub(crate) fn parse_appearance(name: &str) -> Result<gpui::WindowAppearance, String> {
    match name.trim().to_ascii_lowercase().as_str() {
        "light" => Ok(gpui::WindowAppearance::Light),
        "dark" => Ok(gpui::WindowAppearance::Dark),
        other => Err(format!("unknown appearance '{other}' (light or dark)")),
    }
}

/// [`parse_appearance`]'s inverse: the Vibrant macOS variants are the same
/// halves of the switch the theme resolves.
pub(crate) fn appearance_name(appearance: gpui::WindowAppearance) -> &'static str {
    match appearance {
        gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark => "dark",
        gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight => "light",
    }
}

// ---- regions and their geometry (pure) ------------------------------------

/// A named piece of the window a test can ask for the rectangle of.
///
/// The app answers these because the layout is the only thing that knows where
/// they are. A harness that worked out "the grid starts 120px down" would be
/// asserting against its own copy of the layout: it would break on a ribbon
/// change, need correcting for DPI, and could not name `cell:A1` at all, since
/// where that lands depends on the scroll position, the row heights and the
/// frozen panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    /// The window's whole client area — everything a capture contains except
    /// the frame the OS draws.
    Window,
    /// The bounded document tab strip and its overflow controls.
    TitleTabs,
    TabPrev,
    TabNext,
    TabMore,
    TabMoreItem(usize),
    /// One visible title-bar chip, by absolute tab index — the same index
    /// `tab-list` reports. Absent while the chip is scrolled out of the strip.
    TabChip(usize),
    /// A chip's close button (×), by absolute tab index (#2260). Absent
    /// while the chip is scrolled out of the strip.
    TabClose(usize),
    /// The scrolling cell area of the grid: below the column header, above the
    /// sheet-tab row.
    Grid,
    /// The Chart panel down the right-hand side, when one is open.
    ChartPanel,
    /// One cell, or the box a range of them covers.
    Cells(u32, u32, u32, u32),
    /// A chart card on the sheet, by index — the same index `select-chart` uses.
    Chart(usize),
    /// A floating picture on the sheet (#2228), by its index among the
    /// sheet's pictures in drawing order: its piece in the scrolled cells.
    Picture(usize),
    /// Visible Project Gantt chart body, excluding its date header.
    Gantt,
    /// Visible part of a task bar, addressed by displayed task ID.
    Bar(i32),
    /// Visible part of a Project entry-table column heading, by column index
    /// (named by its heading, e.g. `project-heading:Duration`; #1208).
    ProjectHeading(usize),
    /// The AutoFilter arrow on a Project column heading (#1533), by column
    /// (`project-heading-arrow:Finish`).
    ProjectHeadingArrow(usize),
    /// The resize grab zone on a heading's right edge (#1533), by column
    /// (`project-heading-edge:Finish`).
    ProjectHeadingEdge(usize),
    /// The Project table's horizontal scrollbar strip.
    ProjectHbarTable,
    /// The Project chart's horizontal scrollbar strip.
    ProjectHbarChart,
    /// The Project's vertical scrollbar strip, shared by table and chart.
    ProjectVbar,
    /// The Project Timeline pane above the Gantt view, when it is shown.
    ProjectTimeline,
    /// The Timeline view box's left and right edge strips (#1535).
    ProjectTimelineBoxLeft,
    ProjectTimelineBoxRight,
    /// The strip under the Timeline that drags its height (#1535).
    ProjectTimelineGrip,
    /// The Project split bar between the entry table and the Gantt chart.
    ProjectSplit,
    /// The Home ribbon's Styles gallery: the well its tiles sit in.
    Gallery,
    /// The ribbon body: the groups of the tab shown (#1020).
    Ribbon,
    /// The open flyout of a collapsed ribbon group or of the chevron (#1020).
    RibbonFlyout,
    /// Group `.0` of the ribbon tab shown, as drawn: in place, or its
    /// collapsed button (#1020).
    RibbonGroup(usize),
    /// The dialog launcher of the ribbon group titled `.0` (any case), in
    /// place on the tab shown (#1164; any ribbon's group, a plugin's
    /// included, #1669).
    RibbonLaunch(&'static str),
    /// A bounded in-place swatch gallery's More button, by gallery id (#1823).
    GalleryMore(&'static str),
    /// An extension ribbon's command, by its id (#1870): a button, a split's
    /// upper half or a drop-down, in place or in an open group flyout, or a
    /// gallery tile drawn in place.
    ExtRibbonCmd(&'static str),
    /// Any ribbon command, by its id (#1869): `rs::Cmd::id` on the document
    /// and Project ribbons, `SheetCmd::id` on the sheet's, a gallery's id;
    /// a whole split, in place or in an open flyout. A command drawn twice
    /// (a swatch gallery in place and in its More flyout) is the first one
    /// on screen.
    RibbonCmd(&'static str),
    /// A side pane F1 opens the page of (#2077), by its id: `pane:navigation`,
    /// over the whole pane, while it is drawn.
    Pane(crate::help_tab::Pane),
    /// An extension page's File rail entry, by the page's id (#1923).
    BackstageExt(&'static str),
    /// An extension's Enabled switch in File's Settings (#2328), by the
    /// extension's id: `bs-ext-enabled:fixture`, `bs-ext-enabled:mail`,
    /// `bs-ext-enabled:plugin:yppx_fixture`.
    ExtEnabled(&'static str),
    /// A format plugin's setting row in File's Settings (#2328):
    /// `bs-plugset:<key>:<field>`, a number's buttons with `:down`, `:up`.
    PluginSetting(&'static str),
    /// A suite File rail item (#2195), by its id (`bs-open`), named
    /// `bs-rail:open`.
    BackstageRailItem(&'static str),
    /// The AutoFilter button on column `.0`'s header cell (#690).
    FilterButton(u32),
    /// The active cell's data-validation list arrow (`dv-arrow`), and item
    /// `.0` of its open list (`dv-item:0`), as a person clicks them (#2230).
    DvArrow,
    DvItem(usize),
    /// A part of the document tab's scrollbars (#2080), by name:
    /// [`DOC_BAR_REGIONS`].
    DocBar(&'static str),
    /// The File screen's scrolling content pane (#1028).
    BackstageContent,
    /// The File screen's left rail (#1028).
    BackstageRail,
    /// A Quick Access Toolbar button (`qat-undo`, `qat-redo`) or its
    /// split arrow (`qat-undo-arrow`, `qat-redo-arrow`), by its probe
    /// (#1149).
    Qat(&'static str),
    /// A point on a top-level body paragraph's visual row, at the row's
    /// vertical middle: the left edge of its first painted piece (a word, tab,
    /// field, picture or equation; `end` false) or the right edge of its last
    /// (`end` true) plus 4px, so it is in the blank area past the row. Addressed by block index and row (`doc-line-start:3`,
    /// `doc-line-end:3:1`); a row with no painted piece is not counted
    /// (#1472).
    DocLine {
        block: usize,
        row: usize,
        end: bool,
    },
    /// A comment balloon of the document's markup area (#2232), as last
    /// painted, by its comment id: `balloon:2` (its text, below its header
    /// row), `balloon-resolve:2` or `balloon-delete:2` (its buttons).
    Balloon(&'static str, &'static str),
}

/// The Quick Access Toolbar's probed parts [`Region::Qat`] names.
const QAT_REGIONS: [&str; 4] = ["qat-undo", "qat-redo", "qat-undo-arrow", "qat-redo-arrow"];

/// The document tab's scrollbar parts [`Region::DocBar`] names (#2080): each
/// bar, its thumb and its arrows, while that bar is shown.
const DOC_BAR_REGIONS: [&str; 8] = [
    "doc-vbar",
    "doc-vbar-thumb",
    "doc-vbar-up",
    "doc-vbar-down",
    "doc-hbar",
    "doc-hbar-thumb",
    "doc-hbar-left",
    "doc-hbar-right",
];

/// Parse a region name: `window`, `grid`, `chart-panel`, `cell:B3`,
/// `cell:A1:C5`, `chart:0`, `gantt`, `bar:3`, `project-heading:Duration`,
/// `project-hbar-table`,
/// `project-hbar-chart`, `project-vbar`, `project-timeline`, `project-split`,
/// `gallery`, `tab-chip:0`, `filter-button:B`, `dv-arrow`, `dv-item:0`,
/// `backstage-content`,
/// `backstage-rail`, `ribbon-launch:Number`, `qat-undo`, `qat-redo`,
/// `qat-undo-arrow`, `qat-redo-arrow`, `pane:navigation` (#2077).
///
/// `cell:` takes a range as readily as a single cell, so an assertion about a
/// selection border names the selection rather than its two corners.
pub fn parse_region(name: &str) -> Result<Region, String> {
    let name = name.trim();
    let (head, arg) = match name.split_once(':') {
        Some((h, a)) => (h.trim(), Some(a.trim())),
        None => (name, None),
    };
    if let Some(qat) = QAT_REGIONS
        .into_iter()
        .find(|q| q.eq_ignore_ascii_case(head))
    {
        return match arg {
            None => Ok(Region::Qat(qat)),
            Some(_) => Err(format!("'{qat}' does not take an argument; use '{qat}'")),
        };
    }
    if let Some(bar) = DOC_BAR_REGIONS
        .into_iter()
        .find(|b| b.eq_ignore_ascii_case(head))
    {
        return match arg {
            None => Ok(Region::DocBar(bar)),
            Some(_) => Err(format!("'{bar}' does not take an argument; use '{bar}'")),
        };
    }
    match head.to_ascii_lowercase().as_str() {
        "window" if arg.is_none() => Ok(Region::Window),
        "title-tabs" if arg.is_none() => Ok(Region::TitleTabs),
        "tab-prev" if arg.is_none() => Ok(Region::TabPrev),
        "tab-next" if arg.is_none() => Ok(Region::TabNext),
        "tab-more" if arg.is_none() => Ok(Region::TabMore),
        "tab-more-item" => {
            let i = arg
                .ok_or("'tab-more-item' needs an index")?
                .parse::<usize>()
                .map_err(|_| "'tab-more-item' needs a numeric index".to_string())?;
            Ok(Region::TabMoreItem(i))
        }
        "tab-chip" => {
            let i = arg
                .ok_or("'tab-chip' needs an index")?
                .parse::<usize>()
                .map_err(|_| "'tab-chip' needs a numeric index".to_string())?;
            Ok(Region::TabChip(i))
        }
        "tab-close" => {
            let i = arg
                .ok_or("'tab-close' needs an index")?
                .parse::<usize>()
                .map_err(|_| "'tab-close' needs a numeric index".to_string())?;
            Ok(Region::TabClose(i))
        }
        "grid" if arg.is_none() => Ok(Region::Grid),
        "chart-panel" if arg.is_none() => Ok(Region::ChartPanel),
        "gantt" if arg.is_none() => Ok(Region::Gantt),
        "project-hbar-table" if arg.is_none() => Ok(Region::ProjectHbarTable),
        "project-hbar-chart" if arg.is_none() => Ok(Region::ProjectHbarChart),
        "project-vbar" if arg.is_none() => Ok(Region::ProjectVbar),
        "project-timeline" if arg.is_none() => Ok(Region::ProjectTimeline),
        "project-timeline-box-left" if arg.is_none() => Ok(Region::ProjectTimelineBoxLeft),
        "project-timeline-box-right" if arg.is_none() => Ok(Region::ProjectTimelineBoxRight),
        "project-timeline-grip" if arg.is_none() => Ok(Region::ProjectTimelineGrip),
        "project-split" if arg.is_none() => Ok(Region::ProjectSplit),
        "gallery" if arg.is_none() => Ok(Region::Gallery),
        "ribbon" if arg.is_none() => Ok(Region::Ribbon),
        "ribbon-flyout" if arg.is_none() => Ok(Region::RibbonFlyout),
        "ribbon-group" => {
            let i = arg
                .ok_or("'ribbon-group' needs a group index, e.g. ribbon-group:6")?
                .parse::<usize>()
                .map_err(|_| "'ribbon-group' needs a numeric index".to_string())?;
            Ok(Region::RibbonGroup(i))
        }
        "ribbon-launch" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or("'ribbon-launch' needs a group title, e.g. ribbon-launch:Number")?;
            // Any title: a plugin's group may have one (#1669). It is
            // matched against the shown tab's groups when the region is
            // measured (`launch_title`).
            Ok(Region::RibbonLaunch(crate::plugin_ui::intern(a)))
        }
        "gallery-more" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or("'gallery-more' needs a gallery id, e.g. gallery-more:fixture.wide")?;
            Ok(Region::GalleryMore(crate::plugin_ui::intern(a)))
        }
        "ext-ribbon-cmd" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or("'ext-ribbon-cmd' needs a command id, e.g. ext-ribbon-cmd:fx.reply")?;
            Ok(Region::ExtRibbonCmd(crate::plugin_ui::intern(a)))
        }
        "ribbon-cmd" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or("'ribbon-cmd' needs a command id, e.g. ribbon-cmd:bold")?;
            Ok(Region::RibbonCmd(crate::plugin_ui::intern(a)))
        }
        "pane" => {
            let a = arg.unwrap_or("");
            crate::help_tab::Pane::from_id(a)
                .map(Region::Pane)
                .ok_or_else(|| {
                    let ids: Vec<&str> =
                        crate::help_tab::Pane::ALL.iter().map(|p| p.id()).collect();
                    format!("no pane '{a}' (pane:{})", ids.join(", pane:"))
                })
        }
        "bs-ext" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or("'bs-ext' needs a File page id, e.g. bs-ext:fx.account")?;
            Ok(Region::BackstageExt(crate::plugin_ui::intern(a)))
        }
        "bs-ext-enabled" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or("'bs-ext-enabled' needs an extension id, e.g. bs-ext-enabled:fixture")?;
            Ok(Region::ExtEnabled(crate::plugin_ui::intern(a)))
        }
        "bs-plugset" => {
            let a = arg.filter(|a| a.contains(':')).ok_or(
                "'bs-plugset' needs a plugin key and a field, e.g. bs-plugset:yppx_fixture:mode",
            )?;
            Ok(Region::PluginSetting(crate::plugin_ui::intern(a)))
        }
        "bs-rail" => {
            let a = arg.unwrap_or("");
            crate::backstage_rail_item_id(a)
                .map(Region::BackstageRailItem)
                .ok_or_else(|| {
                    format!(
                        "no File rail item '{a}' (bs-rail:{})",
                        crate::backstage_rail_names().join(", bs-rail:")
                    )
                })
        }
        "backstage-content" if arg.is_none() => Ok(Region::BackstageContent),
        "backstage-rail" if arg.is_none() => Ok(Region::BackstageRail),
        "balloon" | "balloon-resolve" | "balloon-delete" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or_else(|| format!("'{head}' needs a comment id, e.g. {head}:2"))?;
            let part = match head.to_ascii_lowercase().as_str() {
                "balloon-resolve" => "resolve",
                "balloon-delete" => "delete",
                _ => "body",
            };
            Ok(Region::Balloon(crate::plugin_ui::intern(a), part))
        }
        "doc-line-start" | "doc-line-end" => {
            let a = arg.filter(|a| !a.is_empty()).ok_or_else(|| {
                format!("'{head}' needs a block index, e.g. {head}:3 or {head}:3:1 for row 1")
            })?;
            let (b, r) = a.split_once(':').unwrap_or((a, "0"));
            let num = |n: &str| {
                n.trim()
                    .parse::<usize>()
                    .map_err(|_| format!("'{n}' is not an index (they count from 0)"))
            };
            Ok(Region::DocLine {
                block: num(b)?,
                row: num(r)?,
                end: head.eq_ignore_ascii_case("doc-line-end"),
            })
        }
        "window" | "grid" | "chart-panel" | "title-tabs" | "tab-prev" | "tab-next" | "tab-more"
        | "gantt" | "project-hbar-table" | "project-hbar-chart" | "project-vbar"
        | "project-timeline" | "project-split" | "gallery" | "ribbon" | "ribbon-flyout"
        | "backstage-content" | "backstage-rail" => {
            Err(format!("'{head}' does not take an argument; use '{head}'"))
        }
        "cell" | "cells" => {
            let a = arg.filter(|a| !a.is_empty()).ok_or_else(|| {
                format!("'{head}' needs a cell or a range, e.g. {head}:B3 or {head}:A1:C5")
            })?;
            if let Some((r0, c0, r1, c1)) = parse_range_name(a) {
                return Ok(Region::Cells(r0, c0, r1, c1));
            }
            let (r, c) = parse_cell(a)?;
            Ok(Region::Cells(r, c, r, c))
        }
        "bar" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or("'bar' needs a task ID, e.g. bar:3")?;
            let id = a
                .parse::<i32>()
                .map_err(|_| format!("'{a}' is not a task ID"))?;
            Ok(Region::Bar(id))
        }
        "project-heading" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or("'project-heading' needs a column, e.g. project-heading:Duration")?;
            project_column(a).map(Region::ProjectHeading)
        }
        "project-heading-arrow" => {
            let a = arg.filter(|a| !a.is_empty()).ok_or(
                "'project-heading-arrow' needs a column, e.g. project-heading-arrow:Finish",
            )?;
            project_column(a).map(Region::ProjectHeadingArrow)
        }
        "project-heading-edge" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or("'project-heading-edge' needs a column, e.g. project-heading-edge:Finish")?;
            project_column(a).map(Region::ProjectHeadingEdge)
        }
        "dv-arrow" => Ok(Region::DvArrow),
        "dv-item" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or("'dv-item' needs an index, e.g. dv-item:0")?;
            a.parse()
                .map(Region::DvItem)
                .map_err(|_| format!("'{a}' is not a list item index (they count from 0)"))
        }
        "filter-button" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or("'filter-button' needs a column, e.g. filter-button:B")?;
            let up = a.to_ascii_uppercase();
            match gridcore::sheet::parse_col(&up) {
                Some((c, n)) if n == up.len() => Ok(Region::FilterButton(c)),
                _ => Err(format!("'{a}' is not a column letter")),
            }
        }
        "chart" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or_else(|| "'chart' needs an index, e.g. chart:0".to_string())?;
            let i: usize = a
                .parse()
                .map_err(|_| format!("'{a}' is not a chart index (they count from 0)"))?;
            Ok(Region::Chart(i))
        }
        "picture" => {
            let a = arg
                .filter(|a| !a.is_empty())
                .ok_or_else(|| "'picture' needs an index, e.g. picture:0".to_string())?;
            let i: usize = a
                .parse()
                .map_err(|_| format!("'{a}' is not a picture index (they count from 0)"))?;
            Ok(Region::Picture(i))
        }
        other => Err(format!(
            "unknown region '{other}' (window, title-tabs, tab-prev, tab-next, tab-more, tab-more-item:0, tab-chip:0, tab-close:0, grid, chart-panel, cell:B3, cell:A1:C5, chart:0, picture:0, gantt, bar:3, project-heading:Duration, project-heading-arrow:Duration, project-heading-edge:Duration, project-hbar-table, project-hbar-chart, project-vbar, project-timeline, project-split, gallery, ribbon, ribbon-flyout, ribbon-group:0, ribbon-launch:Number, filter-button:B, dv-arrow, dv-item:0)"
        )),
    }
}

/// A Project entry-table column by its heading, in any case.
fn project_column(name: &str) -> Result<usize, String> {
    crate::COLUMNS
        .iter()
        .position(|c| c.eq_ignore_ascii_case(name.trim()))
        .ok_or_else(|| format!("no Project column '{name}' ({})", crate::COLUMNS.join(", ")))
}

/// The drawn title of the group `asked` names (any case) among the shown
/// tab's `groups` (title, draws a launcher), for its `ribbon-launch:` probe:
/// an error when that group draws no launcher. A title the tab lacks is
/// passed on as asked, so the probe lookup says it is not drawn (#1669).
pub(crate) fn launch_title(
    groups: &[(&'static str, bool)],
    asked: &'static str,
) -> Result<&'static str, String> {
    match groups.iter().find(|(t, _)| t.eq_ignore_ascii_case(asked)) {
        Some((title, true)) => Ok(title),
        Some((title, false)) => Err(format!("the ribbon group {title} draws no launcher")),
        None => Ok(asked),
    }
}

/// `ext-settings`'s reply (#2328).
fn ext_settings_json(app: &crate::Docxy, cx: &App) -> Json {
    use crate::ext_settings::{self as es, Body};
    let saved = es::saved(cx);
    let to_json = |v: &projcore::json::Json| Json::parse(&v.to_string()).unwrap_or(Json::Null);
    let sections: Vec<Json> = es::rows(cx)
        .iter()
        .map(|row| {
            let (kind, fields) = match &row.body {
                Body::View(_) if row.id == es::MAIL_ID => ("mail", Vec::new()),
                Body::View(_) => ("ext", Vec::new()),
                Body::Plugin { key, schema, .. } => ("plugin", {
                    let values = saved.plugin_json(key);
                    schema
                        .iter()
                        .flat_map(|s| s.fields())
                        .map(|f| {
                            let kind = match f.kind {
                                projcore::uiplugin::SettingsKind::Checkbox { .. } => "checkbox",
                                projcore::uiplugin::SettingsKind::Choice { .. } => "choice",
                                projcore::uiplugin::SettingsKind::Text { .. } => "text",
                                projcore::uiplugin::SettingsKind::Number { .. } => "number",
                            };
                            let v = f.value(values.get(&f.id));
                            Json::obj(vec![
                                ("id", Json::Str(f.id.clone())),
                                ("label", Json::Str(f.label.clone())),
                                ("kind", Json::Str(kind.into())),
                                ("value", to_json(&v)),
                                ("shown", Json::Str(es::shown(f, &v))),
                            ])
                        })
                        .collect()
                }),
            };
            Json::obj(vec![
                ("id", Json::Str(row.id.clone())),
                ("label", Json::Str(row.label.clone())),
                ("kind", Json::Str(kind.into())),
                ("enabled", Json::Bool(!saved.is_off(&row.id))),
                (
                    "restart_needed",
                    Json::Bool(es::restart_needed(row, &saved)),
                ),
                (
                    "has_section",
                    Json::Bool(matches!(&row.body, Body::View(Some(_)))),
                ),
                (
                    "view_made",
                    Json::Bool(app.ext_setting_views.contains_key(&row.id)),
                ),
                ("icon", Json::Bool(row.icon.is_some())),
                ("fields", Json::Arr(fields)),
            ])
        })
        .collect();
    let held: Vec<Json> = es::held(cx)
        .iter()
        .filter_map(|t| es::row_ext_id(t).map(|id| Json::Str(id.into())))
        .collect();
    let fixture = app
        .ext_setting_views
        .get(crate::ext_fixture::KIND_ID)
        .and_then(|v| {
            v.clone()
                .downcast::<crate::ext_fixture::FixtureSettings>()
                .ok()
        })
        .map_or(Json::Null, |v| {
            let f = v.read(cx);
            Json::obj(vec![
                ("renders", Json::Num(f.renders.get() as f64)),
                ("sample", Json::Bool(f.sample)),
                (
                    "themes",
                    Json::Arr(
                        f.themes
                            .iter()
                            .map(|d| Json::Str(if *d { "dark" } else { "light" }.into()))
                            .collect(),
                    ),
                ),
            ])
        });
    Json::obj(vec![
        ("count", Json::Num(sections.len() as f64)),
        ("sections", Json::Arr(sections)),
        (
            "off",
            Json::Arr(saved.off.iter().cloned().map(Json::Str).collect()),
        ),
        ("held", Json::Arr(held)),
        ("fixture", fixture),
    ])
}

/// The name a region reports itself under — [`parse_region`]'s inverse, so a
/// reply names the same thing the request did.
pub fn region_name(region: Region) -> String {
    match region {
        Region::Window => "window".into(),
        Region::TitleTabs => "title-tabs".into(),
        Region::TabPrev => "tab-prev".into(),
        Region::TabNext => "tab-next".into(),
        Region::TabMore => "tab-more".into(),
        Region::TabMoreItem(i) => format!("tab-more-item:{i}"),
        Region::TabChip(i) => format!("tab-chip:{i}"),
        Region::TabClose(i) => format!("tab-close:{i}"),
        Region::Grid => "grid".into(),
        Region::ChartPanel => "chart-panel".into(),
        Region::Cells(r0, c0, r1, c1) => format!("cell:{}", a1_range((r0, c0, r1, c1))),
        Region::Chart(i) => format!("chart:{i}"),
        Region::Picture(i) => format!("picture:{i}"),
        Region::Gantt => "gantt".into(),
        Region::Bar(id) => format!("bar:{id}"),
        Region::ProjectHeading(c) => format!(
            "project-heading:{}",
            crate::COLUMNS.get(c).copied().unwrap_or_default()
        ),
        Region::ProjectHeadingArrow(c) => format!(
            "project-heading-arrow:{}",
            crate::COLUMNS.get(c).copied().unwrap_or_default()
        ),
        Region::ProjectHeadingEdge(c) => format!(
            "project-heading-edge:{}",
            crate::COLUMNS.get(c).copied().unwrap_or_default()
        ),
        Region::ProjectHbarTable => "project-hbar-table".into(),
        Region::ProjectHbarChart => "project-hbar-chart".into(),
        Region::ProjectVbar => "project-vbar".into(),
        Region::ProjectTimeline => "project-timeline".into(),
        Region::ProjectTimelineBoxLeft => "project-timeline-box-left".into(),
        Region::ProjectTimelineBoxRight => "project-timeline-box-right".into(),
        Region::ProjectTimelineGrip => "project-timeline-grip".into(),
        Region::ProjectSplit => "project-split".into(),
        Region::Gallery => "gallery".into(),
        Region::Ribbon => "ribbon".into(),
        Region::RibbonFlyout => "ribbon-flyout".into(),
        Region::RibbonGroup(i) => format!("ribbon-group:{i}"),
        Region::RibbonLaunch(title) => format!("ribbon-launch:{title}"),
        Region::GalleryMore(id) => format!("gallery-more:{id}"),
        Region::ExtRibbonCmd(id) => format!("ext-ribbon-cmd:{id}"),
        Region::RibbonCmd(id) => crate::help_tab::ribbon_cmd_probe(id),
        Region::Pane(p) => crate::help_tab::pane_probe(p),
        Region::BackstageExt(id) => format!("bs-ext:{id}"),
        Region::ExtEnabled(id) => crate::ext_settings::enabled_probe(id),
        Region::PluginSetting(at) => format!("bs-plugset:{at}"),
        Region::BackstageRailItem(id) => crate::backstage_rail_probe(id),
        Region::BackstageContent => "backstage-content".into(),
        Region::BackstageRail => "backstage-rail".into(),
        Region::Qat(name) => name.into(),
        Region::DocLine { block, row, end } => format!(
            "doc-line-{}:{block}:{row}",
            if end { "end" } else { "start" }
        ),
        Region::FilterButton(c) => format!("filter-button:{}", gridcore::sheet::col_name(c)),
        Region::DvArrow => "dv-arrow".into(),
        Region::DvItem(i) => format!("dv-item:{i}"),
        Region::DocBar(name) => name.into(),
        Region::Balloon(id, "body") => format!("balloon:{id}"),
        Region::Balloon(id, part) => format!("balloon-{part}:{id}"),
    }
}

// ---- real pointer input (#545) ---------------------------------------------
//
// `pointer-click`/`pointer-drag` build `PlatformInput` mouse events and queue
// them on the reply; the control pump dispatches them through
// `Window::dispatch_event` after the entity borrow ends. Hit testing then
// runs against the last rendered frame exactly as an OS click would — the
// only way this harness exercises hit order (the more-tabs list over the
// sheet's fill handle) rather than calling a handler.

/// The 10 points a `pointer-drag` visits: the two ends plus 8 interpolated
/// moves strictly between them, at k/9 of the distance. gpui arms the drag on
/// the first pressed move more than 2px from the press, and `drag_events`
/// also sends a pressed move at the destination itself, so a from→to
/// distance (including `offset`) of 2px or less never arms and acts as a
/// click.
fn pointer_drag_path(from: Point<Pixels>, to: Point<Pixels>) -> Vec<Point<Pixels>> {
    let mut path = Vec::with_capacity(10);
    path.push(from);
    for step in 1..=8 {
        let t = step as f32 / 9.0;
        path.push(point(
            px(f32::from(from.x) + t * (f32::from(to.x) - f32::from(from.x))),
            px(f32::from(from.y) + t * (f32::from(to.y) - f32::from(from.y))),
        ));
    }
    path.push(to);
    path
}

/// Which more-tabs item's recorded bounds contain `p` — the drift guard a
/// `pointer-click` reply reports, or -1 when the point is over no item.
/// Candidates come from the frame that is on screen (`Probes::
/// on_screen_frame`) — the frame gpui hit-tests dispatched input against.
/// An item the on-screen frame no longer records is not reported (FIX r3 m3).
fn item_at_point(probes: &crate::Probes, p: Point<Pixels>) -> i64 {
    probes
        .on_screen_frame()
        .iter()
        .find_map(|(name, bounds)| {
            name.strip_prefix("tab-more-item:")
                .and_then(|rest| rest.parse::<usize>().ok())
                .filter(|_| bounds.contains(&p))
                .map(|i| i as i64)
        })
        .unwrap_or(-1)
}

/// A cell's fill-handle point measured against one of `fill-handle-into`'s
/// targets: `off` is its distance from that target's centre when inside it,
/// or from the target when outside.
#[derive(Debug, PartialEq)]
struct FillCorner {
    target: usize,
    cell: (u32, u32),
    at: Point<Pixels>,
    off: f32,
}

/// `fill-handle-into`'s choice (FIX r5 of #1149): of the cells' fill-handle
/// points (`corners`, each a cell's bottom-right corner), the one inside a
/// target nearest that target's centre, so a layout change never needs a
/// case retuned. The edges count as inside. With none inside, the miss is
/// the corner nearest any target, or `None` for no corners or targets.
fn pick_fill_corner(
    targets: &[Bounds<Pixels>],
    corners: &[((u32, u32), Point<Pixels>)],
) -> Result<FillCorner, Option<FillCorner>> {
    let mut best: Option<FillCorner> = None;
    let mut nearest: Option<FillCorner> = None;
    for (target, b) in targets.iter().enumerate() {
        let (l, t) = (f32::from(b.left()), f32::from(b.top()));
        let (r, bt) = (f32::from(b.right()), f32::from(b.bottom()));
        let c = b.center();
        let (cx, cy) = (f32::from(c.x), f32::from(c.y));
        for &(cell, at) in corners {
            let (x, y) = (f32::from(at.x), f32::from(at.y));
            // Distance to the rect: 0 on or inside it.
            let out = (l - x)
                .max(0.0)
                .max(x - r)
                .hypot((t - y).max(0.0).max(y - bt));
            if out == 0.0 {
                let off = (x - cx).hypot(y - cy);
                if best.as_ref().is_none_or(|f| off < f.off) {
                    best = Some(FillCorner {
                        target,
                        cell,
                        at,
                        off,
                    });
                }
            } else if nearest.as_ref().is_none_or(|f| out < f.off) {
                nearest = Some(FillCorner {
                    target,
                    cell,
                    at,
                    off: out,
                });
            }
        }
    }
    best.ok_or(nearest)
}

fn mouse_move(p: Point<Pixels>, pressed: Option<MouseButton>) -> PlatformInput {
    PlatformInput::MouseMove(MouseMoveEvent {
        position: p,
        pressed_button: pressed,
        modifiers: Modifiers::default(),
    })
}

fn mouse_down(p: Point<Pixels>) -> PlatformInput {
    mouse_down_n(p, 1)
}

/// The `n`th press of a multi-click at `p`, as the platform counts it.
fn mouse_down_n(p: Point<Pixels>, n: usize) -> PlatformInput {
    button_down(p, n, MouseButton::Left)
}

fn button_down(p: Point<Pixels>, n: usize, button: MouseButton) -> PlatformInput {
    PlatformInput::MouseDown(MouseDownEvent {
        button,
        position: p,
        modifiers: Modifiers::default(),
        click_count: n,
        first_mouse: false,
    })
}

fn mouse_up(p: Point<Pixels>) -> PlatformInput {
    mouse_up_n(p, 1)
}

fn mouse_up_n(p: Point<Pixels>, n: usize) -> PlatformInput {
    button_up(p, n, MouseButton::Left)
}

fn button_up(p: Point<Pixels>, n: usize, button: MouseButton) -> PlatformInput {
    PlatformInput::MouseUp(MouseUpEvent {
        button,
        position: p,
        modifiers: Modifiers::default(),
        click_count: n,
    })
}

/// Hold Control over `events`' presses, releases and moves.
fn with_control(events: &mut [PlatformInput]) {
    for e in events {
        match e {
            PlatformInput::MouseDown(e) => e.modifiers.control = true,
            PlatformInput::MouseUp(e) => e.modifiers.control = true,
            PlatformInput::MouseMove(e) => e.modifiers.control = true,
            _ => {}
        }
    }
}

/// The hover-press-release a `pointer-click` dispatches at `p`.
fn click_events(p: Point<Pixels>) -> Vec<PlatformInput> {
    click_events_with(p, MouseButton::Left)
}

/// The same with `button` pressed: a right-click opens a context menu.
fn click_events_with(p: Point<Pixels>, button: MouseButton) -> Vec<PlatformInput> {
    vec![
        mouse_move(p, None),
        button_down(p, 1, button),
        button_up(p, 1, button),
    ]
}

/// A double-click at `p`: the second press and release count 2, which is
/// what a handler's `click_count` reads (#1200).
fn double_click_events(p: Point<Pixels>) -> Vec<PlatformInput> {
    vec![
        mouse_move(p, None),
        mouse_down_n(p, 1),
        mouse_up_n(p, 1),
        mouse_down_n(p, 2),
        mouse_up_n(p, 2),
    ]
}

/// The wheel notch a `pointer-wheel` dispatches at `p`: the pointer moves
/// there first, as it would before a real wheel turn. A negative `dy` scrolls
/// the content down (gpui's own sign).
///
/// With `shift` the turn is horizontal, as the platforms deliver a shifted
/// wheel (#1895): X11 and Wayland swap it into `delta.x` and Windows sends
/// it as a horizontal wheel; a negative `dy` then scrolls the content right.
fn wheel_events(p: Point<Pixels>, dy: f32, ctrl: bool, shift: bool) -> Vec<PlatformInput> {
    let delta = if shift {
        point(px(dy), px(0.))
    } else {
        point(px(0.), px(dy))
    };
    vec![
        mouse_move(p, None),
        PlatformInput::ScrollWheel(ScrollWheelEvent {
            position: p,
            delta: ScrollDelta::Pixels(delta),
            modifiers: Modifiers {
                control: ctrl,
                shift,
                ..Modifiers::default()
            },
            touch_phase: TouchPhase::Moved,
        }),
    ]
}

/// The press-moves-release a `pointer-drag` dispatches along `path`: an
/// unpressed hover and the press at the start, then pressed moves (which arm
/// and carry the drag) — eight between the ends and a ninth at the
/// destination, so the drag's handlers see the final cell before the
/// release at the end.
fn drag_events(path: &[Point<Pixels>]) -> Vec<PlatformInput> {
    let mut events = Vec::with_capacity(path.len() + 2);
    events.push(mouse_move(path[0], None));
    events.push(mouse_down(path[0]));
    events.extend(
        path[1..path.len() - 1]
            .iter()
            .map(|&p| mouse_move(p, Some(MouseButton::Left))),
    );
    events.push(mouse_move(path[path.len() - 1], Some(MouseButton::Left)));
    events.push(mouse_up(path[path.len() - 1]));
    events
}

/// `backstage-layout`'s reply: the open page, the content pane's viewport and
/// content heights, its scroll offset, and the same for the rail.
fn backstage_layout_json(app: &crate::Docxy, cx: &App) -> Json {
    let pane = crate::BackstageLayout::read(&app.bs_scroll);
    let rail = crate::BackstageLayout::read(&app.bs_rail_scroll);
    let page = if app.bs_account {
        "account"
    } else if app.bs_export {
        "export"
    } else if app.bs_new {
        "new"
    } else if app.bs_info {
        "info"
    } else {
        "open"
    };
    // An extension's page (#1923) draws no `bs_scroll`: the pane fields
    // below are as the suite's page last drew them while it shows.
    let ext_page = app.shown_ext_page(cx).map(|p| p.id);
    let page = if ext_page.is_some() { "ext" } else { page };
    Json::obj(vec![
        ("page", Json::Str(page.into())),
        ("ext_page", ext_page.map_or(Json::Null, Json::Str)),
        ("viewport_h", Json::Num(f64::from(pane.viewport_h))),
        ("content_h", Json::Num(f64::from(pane.content_h))),
        ("scroll_y", Json::Num(f64::from(pane.scroll_y))),
        ("scrollable", Json::Bool(pane.scrollable())),
        ("at_top", Json::Bool(pane.scroll_y < 0.5)),
        ("scrolled", Json::Bool(pane.scroll_y > 0.5)),
        ("last_item_visible", Json::Bool(pane.last_item_visible())),
        ("rail_viewport_h", Json::Num(f64::from(rail.viewport_h))),
        ("rail_content_h", Json::Num(f64::from(rail.content_h))),
        ("rail_scrollable", Json::Bool(rail.scrollable())),
        (
            "rail_last_item_visible",
            Json::Bool(rail.last_item_visible()),
        ),
    ])
}

/// Where to click the open dialog's text field `name`: `x` pixels in from its
/// left edge, or its middle, at the box's middle height.
fn dialog_field_point(
    app: &crate::Docxy,
    name: &str,
    x: Option<f64>,
    y: Option<f64>,
) -> Result<Point<Pixels>, String> {
    if app.active_dialogs().is_none() {
        return Err(crate::dialog::NONE_OPEN.into());
    }
    let probes = app.probes.borrow();
    let b = probes
        .on_screen(&format!("dialog-field:{name}"))
        .ok_or_else(|| format!("no field '{name}' is drawn in the open dialog"))?;
    let at = x.map_or_else(|| b.center().x, |x| b.left() + px(x as f32));
    // A multiline's probe scrolls with its lines (#1609), so `y` counts from
    // its first line and reaches a line of a scrolled box; without `y` the
    // click lands mid-height of the box as drawn (`dialog-field-box`), not of
    // the scrolled content, so a scrolled memo is still hit (r7).
    let down = match y {
        Some(y) => b.top() + px(y as f32),
        None => probes
            .on_screen(&format!("dialog-field-box:{name}"))
            .map_or(b.center().y, |box_b| box_b.center().y),
    };
    Ok(point(at, down))
}

/// The centre of the open dialog's `{key}:{name}` probe: a tab, a button
/// (by its label as drawn, `&` and all) or a control row.
fn dialog_probe_point(app: &crate::Docxy, key: &str, name: &str) -> Result<Point<Pixels>, String> {
    if app.active_dialogs().is_none() {
        return Err(crate::dialog::NONE_OPEN.into());
    }
    let what = key.trim_start_matches("dialog-");
    let probes = app.probes.borrow();
    // A label is matched as drawn: its access-key `&` is not.
    probes
        .on_screen(&format!("{key}:{name}"))
        .or_else(|| {
            probes
                .on_screen_frame()
                .iter()
                .find(|(n, _)| {
                    n.strip_prefix(key)
                        .and_then(|n| n.strip_prefix(':'))
                        .is_some_and(|n| n.replace('&', "") == name)
                })
                .map(|(_, b)| *b)
        })
        .map(|b| b.center())
        .ok_or_else(|| format!("no {what} '{name}' is drawn in the open dialog"))
}

/// The centre of a named region's recorded bounds — where a pointer verb
/// presses or releases. Errors name the region. Probe-backed regions read
/// the frame that is on screen now (see `Docxy::region_bounds_live`), the
/// one dispatched input hit-tests against.
fn region_point(
    app: &crate::Docxy,
    name: &str,
    window: &Window,
    cx: &App,
) -> Result<Point<Pixels>, String> {
    // The test extension's embedded document view (#1873): read from the
    // view itself, which the suite's probes do not see.
    if let Some(part) = name.trim().strip_prefix("ext-doc-") {
        return ext_doc_point(app, part, cx).map_err(|e| format!("{name}: {e}"));
    }
    // The Close tab button of a test extension's File page (#1923), where
    // it last painted.
    if let Some(id) = name.trim().strip_prefix("ext-page-close:") {
        let page = ext_fixture_page(app, id, cx).map_err(|e| format!("{name}: {e}"))?;
        return page
            .read(cx)
            .close_bounds
            .get()
            .map(|b| b.center())
            .ok_or_else(|| format!("{name}: the page's Close tab button is not drawn yet"));
    }
    // The Show button of a test extension's File page (#2204), which opens
    // the other page through `ext::ShowBackstagePage`.
    if let Some(id) = name.trim().strip_prefix("ext-page-show:") {
        let page = ext_fixture_page(app, id, cx).map_err(|e| format!("{name}: {e}"))?;
        return page
            .read(cx)
            .show_bounds
            .get()
            .map(|b| b.center())
            .ok_or_else(|| format!("{name}: the page's Show button is not drawn yet"));
    }
    // A PDF view's part (#2245): `pdf-text:<page>:<start|end>:<text>` is
    // the first or last glyph of `text` on that page; any other `pdf-<x>`
    // is the view's `pdf-<x>` probe (`pdf-zoom-in`, `pdf-bookmark:2`, …).
    if let Some(part) = name.trim().strip_prefix("pdf-") {
        return pdf_point(app, part).map_err(|e| format!("{name}: {e}"));
    }
    let region = parse_region(name)?;
    let bounds = app
        .region_bounds_live(region, window)
        .map_err(|e| format!("{name}: {e}"))?;
    Ok(bounds.center())
}

/// The window point at the middle of widget `w` of field `f` (#2255).
pub(crate) fn pdf_widget_point(
    v: &crate::pdf_view::PdfView,
    f: usize,
    w: usize,
) -> Option<Point<Pixels>> {
    let widget = v.form.fields.get(f)?.widgets.get(w)?;
    pdf_rect_point(v, widget.page?, widget.rect)
}

/// The window point at the middle of `rect` (view space) on `page`.
fn pdf_rect_point(v: &crate::pdf_view::PdfView, page: usize, r: [f32; 4]) -> Option<Point<Pixels>> {
    let pr = *v.layout().pages.get(page)?;
    let k = v.zoom * crate::pdf_view::PX_PER_PT;
    Some(crate::pdf_view::render::window_point(
        v,
        pr.x + (r[0] + r[2]) / 2. * k,
        pr.y + (r[1] + r[3]) / 2. * k,
    ))
}

/// [`region_point`]'s `pdf-` names on the active PDF view (#2245):
/// `pdf-field:<name>[:<widget>]` a form field's widget (#2255),
/// `pdf-link:<page>:<n>` a page's link and `pdf-annot:<page>:<n>` a
/// comment with text (both from 1), `pdf-text:…` a glyph, anything else a
/// probe (`pdf-option:<n>` an open combo box's option).
fn pdf_point(app: &crate::Docxy, part: &str) -> Result<Point<Pixels>, String> {
    let v = app.active_pdf().ok_or("the active tab is not a PDF view")?;
    if let Some(spec) = part.strip_prefix("field:") {
        let (name, w) = match spec.rsplit_once(':') {
            Some((n, w)) if w.parse::<usize>().is_ok() => (n, w.parse::<usize>().unwrap_or(0)),
            _ => (spec, 0),
        };
        let f = v
            .form
            .fields
            .iter()
            .position(|f| f.name == name)
            .ok_or_else(|| format!("the form has no field '{name}'"))?;
        return pdf_widget_point(v, f, w)
            .ok_or_else(|| format!("'{name}' has no widget {w} on a page"));
    }
    for (prefix, notes) in [("link:", false), ("annot:", true)] {
        if let Some(spec) = part.strip_prefix(prefix) {
            let mut it = spec.splitn(2, ':');
            let num = |s: Option<&str>| s.and_then(|s| s.parse::<usize>().ok()).filter(|n| *n >= 1);
            let (Some(page), Some(n)) = (num(it.next()), num(it.next())) else {
                return Err(format!("use pdf-{prefix}<page>:<n>, both from 1"));
            };
            let rect = if notes {
                v.notes
                    .get(page - 1)
                    .and_then(|l| l.get(n - 1))
                    .map(|x| x.rect)
            } else {
                v.links.get(page - 1).and_then(|l| l.get(n - 1)).map(|x| {
                    // A link active over its quads: the first one's middle.
                    x.quads.first().map_or(x.rect, |q| {
                        let xs = [q[0], q[2], q[4], q[6]];
                        let ys = [q[1], q[3], q[5], q[7]];
                        let lo = |a: [f32; 4]| a.iter().copied().fold(f32::MAX, f32::min);
                        let hi = |a: [f32; 4]| a.iter().copied().fold(f32::MIN, f32::max);
                        [lo(xs), lo(ys), hi(xs), hi(ys)]
                    })
                })
            };
            let rect = rect.ok_or_else(|| format!("page {page} has no {prefix}{n}"))?;
            return pdf_rect_point(v, page - 1, rect).ok_or_else(|| "no such page".to_string());
        }
    }
    let Some(spec) = part.strip_prefix("text:") else {
        return app
            .probes
            .borrow()
            .on_screen(&format!("pdf-{part}"))
            .map(|b| b.center())
            .ok_or_else(|| "the PDF view draws no such part now".to_string());
    };
    let mut it = spec.splitn(3, ':');
    let (Some(page), Some(end), Some(text)) = (it.next(), it.next(), it.next()) else {
        return Err("use pdf-text:<page>:<start|end>:<text>".into());
    };
    let page: usize = page
        .parse::<usize>()
        .ok()
        .filter(|p| *p >= 1)
        .ok_or("the page is a number from 1")?
        - 1;
    let t = v
        .texts
        .get(page)
        .and_then(Option::as_ref)
        .ok_or("that page's text is not read yet (pdf-read until_text)")?;
    let hit = t
        .find_opts(text, true, false)
        .into_iter()
        .next()
        .ok_or_else(|| format!("'{text}' is not on page {}", page + 1))?;
    let glyph = match end {
        "start" => hit.start,
        "end" => hit.end - 1,
        _ => return Err("say start or end".into()),
    };
    let r = t.glyph_rect(glyph).ok_or("that glyph is not on the page")?;
    let l = v.layout();
    let pr = l.pages[page];
    let k = v.zoom * crate::pdf_view::PX_PER_PT;
    // Just inside the glyph, at its middle height: the start's left edge or
    // the end's right edge.
    let x = if end == "start" {
        r[0] + (r[2] - r[0]) * 0.25
    } else {
        r[2] - (r[2] - r[0]) * 0.25
    };
    let y = (r[1] + r[3]) / 2.;
    Ok(crate::pdf_view::render::window_point(
        v,
        pr.x + x * k,
        pr.y + y * k,
    ))
}

/// `pdf-read`: the active PDF view (`{"open": false}` on any other tab).
/// `until_drawn` (page numbers) asks again until those pages are drawn or
/// failed, `until_text` until their text is read or failed, `until_idle`
/// until the worker has nothing out and nothing waits (a Copy, Find's
/// pages, a form operation or a save, #2255), for up to `within_ms` (default and at most the pump's
/// `RETRY_MAX`, 5 s); a timeout is no error, the reply says where it got.
fn pdf_read(app: &crate::Docxy, args: &Json) -> Result<Done, String> {
    let Some(v) = app.active_pdf() else {
        let tab = app.tabs.get(app.active);
        return Done::ok(Json::obj(vec![
            ("open", Json::Bool(false)),
            (
                "pdf_tab",
                Json::Bool(tab.is_some_and(|t| t.kind == crate::Kind::Pdf)),
            ),
            // A PDF that could not be opened: why, as its body says (#2256).
            (
                "failed",
                tab.and_then(crate::pdf_view::host::pdf_failed_reason)
                    .map_or(Json::Null, Json::Str),
            ),
        ]));
    };
    let pages = |key: &str| -> Result<Vec<usize>, String> {
        match args.get(key) {
            None => Ok(Vec::new()),
            Some(Json::Arr(items)) => items
                .iter()
                .map(|n| match n {
                    Json::Num(n) if *n >= 1. && n.fract() == 0. => Ok(*n as usize - 1),
                    _ => Err(format!("'{key}' must be page numbers from 1")),
                })
                .collect(),
            Some(_) => Err(format!("'{key}' must be a list of page numbers")),
        }
    };
    let drawn = pages("until_drawn")?;
    let text = pages("until_text")?;
    let idle = arg_flag(args, "until_idle")?;
    let within = match args.get("within_ms") {
        None => 5_000.,
        Some(Json::Num(ms)) if *ms >= 0. => *ms,
        Some(_) => return Err("'within_ms' must be a number of milliseconds".into()),
    };
    let n = v.page_count();
    let settled = drawn
        .iter()
        .all(|p| *p >= n || v.rasters[*p].is_some() || v.failed.contains_key(p))
        && text.iter().all(|p| !v.text_owed(*p))
        && (!idle
            || (!v.busy()
                && !v.copy_waits()
                && v.pending_save.is_none()
                && (v.find.field.text.is_empty() && !v.want_all_text || v.unread_pages() == 0)));
    let mut json = v.read_json();
    if let Json::Obj(pairs) = &mut json {
        // The last print job this harness instance wrote (#2258), and an
        // export waiting for its save-as.
        pairs.push(("printed".into(), last_print_job()));
        let waiting = v
            .export_waiting
            .as_ref()
            .map_or(Json::Null, |e| Json::Str(e.extension().into()));
        pairs.push(("export_waiting".into(), waiting));
        let names = v
            .exported
            .iter()
            .map(|p| {
                Json::Str(
                    p.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                )
            })
            .collect();
        pairs.push(("exported".into(), Json::Arr(names)));
    }
    let mut done = Done::ok(json)?;
    done.retry = (!settled).then(|| std::time::Duration::from_millis(within as u64));
    Ok(done)
}

/// The last job a harness instance printed (#2258): its `job-<n>.json`, as
/// the worker wrote it, with `jobs`, how many there are; `null` before the
/// first.
fn last_print_job() -> Json {
    let dir = crate::pdf_view::print::harness_spool(&crate::config_root());
    let jobs = (1..)
        .take_while(|n| dir.join(format!("job-{n}.json")).exists())
        .count();
    if jobs == 0 {
        return Json::Null;
    }
    let read = std::fs::read_to_string(dir.join(format!("job-{jobs}.json")))
        .ok()
        .and_then(|t| Json::parse(&t).ok());
    match read {
        Some(Json::Obj(mut pairs)) => {
            pairs.push(("jobs".into(), Json::Num(jobs as f64)));
            Json::Obj(pairs)
        }
        _ => Json::Null,
    }
}

/// The test extension's view on the active tab (#1873): refused unless the
/// tab is a Mail tab the harness's test extension draws.
pub(crate) fn ext_fixture_view(
    app: &crate::Docxy,
) -> Result<gpui::Entity<crate::ext_fixture::FixtureView>, String> {
    let Some(crate::Surface::Ext(e)) = app.tabs.get(app.active).map(|t| &t.surface) else {
        return Err("the active tab is not an extension's (open File > New > Mail in a case that starts with 'ext fixture')".into());
    };
    e.view()
        .downcast::<crate::ext_fixture::FixtureView>()
        .map_err(|_| "the active tab is not the test extension's".to_string())
}

/// A File page of the test extension's on the active tab (#1923), by id:
/// reached through the surface's own `backstage_pages`, as the suite does.
fn ext_fixture_page(
    app: &crate::Docxy,
    id: &str,
    cx: &App,
) -> Result<gpui::Entity<crate::ext_fixture::FixturePage>, String> {
    ext_fixture_view(app)?;
    let pages = app.active_ext_pages(cx);
    let page = pages.iter().find(|p| p.id == id).ok_or_else(|| {
        let ids: Vec<&str> = pages.iter().map(|p| p.id.as_str()).collect();
        format!(
            "the test extension has no File page '{id}' ({})",
            ids.join(", ")
        )
    })?;
    page.view
        .clone()
        .downcast::<crate::ext_fixture::FixturePage>()
        .map_err(|_| format!("the File page '{id}' is not the test extension's"))
}

/// `ext-ribbon-read`'s reply (#1870): `ribbon` (whether the extension
/// describes one), `actions` (the ids the suite ran), `flag`,
/// `archive_enabled`, `density` (the checked gallery item's index),
/// `theme_calls` and `theme` (the last told: `dark` and each colour as
/// `rrggbb`, null before any); the verb adds `header_focused`.
fn ext_ribbon_json(
    (state, themes): &(
        Option<std::rc::Rc<crate::ext_fixture::RibbonState>>,
        Vec<crate::ext::SuiteTheme>,
    ),
) -> Json {
    let hex = |c| Json::Str(crate::doc_view::ink_hex(c));
    let theme = themes.last().map_or(Json::Null, |t| {
        Json::obj(vec![
            ("dark", Json::Bool(t.dark)),
            ("background", hex(t.background)),
            ("panel", hex(t.panel)),
            ("border", hex(t.border)),
            ("accent", hex(t.accent)),
            ("text", hex(t.text)),
            ("muted_text", hex(t.muted_text)),
            ("selection", hex(t.selection)),
        ])
    });
    let mut fields = vec![("ribbon", Json::Bool(state.is_some()))];
    if let Some(s) = state {
        let actions = s
            .actions
            .borrow()
            .iter()
            .map(|a| Json::Str(a.clone()))
            .collect();
        fields.push(("actions", Json::Arr(actions)));
        fields.push(("flag", Json::Bool(s.flag.get())));
        fields.push(("archive_enabled", Json::Bool(s.archive_enabled.get())));
        fields.push(("density", Json::Num(s.density.get() as f64)));
    }
    fields.push(("theme_calls", Json::Num(themes.len() as f64)));
    fields.push(("theme", theme));
    Json::obj(fields)
}

/// `ext-doc-set`'s page inset and background, each `None` when not given
/// and `Some(None)` for `null`.
type ExtDocPage = (Option<Option<Edges<Pixels>>>, Option<Option<Hsla>>);

/// What `ext-doc-set` has the view's host set for its page (#2003), each
/// `None` when not given: `page_inset`, `null` (the default) or
/// `{"top","right","bottom","left"}` in px, every edge given; and
/// `page_background`, `null` (the theme's) or `"rrggbb"` (a `#` before it
/// is allowed; `ext-doc-read` reports it without, as a case's `#` starts a
/// comment).
fn ext_doc_page_args(args: &Json) -> Result<ExtDocPage, String> {
    const INSET: &str =
        "'page_inset' must be null or {\"top\",\"right\",\"bottom\",\"left\"} in px";
    let inset = match args.get("page_inset") {
        None => None,
        Some(Json::Null) => Some(None),
        Some(v @ Json::Obj(_)) => {
            let edge = |k: &str| {
                v.get(k)
                    .and_then(Json::as_f64)
                    .map(|n| px(n as f32))
                    .ok_or_else(|| INSET.to_string())
            };
            Some(Some(Edges {
                top: edge("top")?,
                right: edge("right")?,
                bottom: edge("bottom")?,
                left: edge("left")?,
            }))
        }
        Some(_) => return Err(INSET.into()),
    };
    const BG: &str = "'page_background' must be null or \"rrggbb\"";
    let bg = match args.get("page_background") {
        None => None,
        Some(Json::Null) => Some(None),
        Some(Json::Str(s)) => Some(Some(crate::hsla_u(crate::hex_rgb(s).ok_or(BG)?))),
        Some(_) => return Err(BG.into()),
    };
    Ok((inset, bg))
}

/// A host call `ext-doc-call` makes on the test extension's view (#1947).
#[derive(Debug, PartialEq)]
enum ExtDocCall {
    Format(crate::ext::DocFormat),
    Undo,
    Redo,
    /// `insert_text` (#1977).
    InsertText(String),
    Copy,
    Cut,
    /// `insert_picture` (#1953): the bytes and their content type.
    InsertPicture(Vec<u8>, String),
    /// `paste` (#1953).
    Paste,
}

/// Bytes given as hex (`89504e47...`, any case, no separators), for a
/// picture a script hands the app (#1953).
fn hex_bytes(hex: &str, what: &str) -> Result<Vec<u8>, String> {
    let hex = hex.trim();
    if !hex.len().is_multiple_of(2) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("'{what}' must be hex digits, two per byte"));
    }
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|e| e.to_string()))
        .collect()
}

/// The test extension's link-under-the-pointer reports (`hover_count`,
/// `hover_calls`, `null` off every link) and each followed link's text
/// (`link_texts`), #1916.
fn ext_link_reports(f: &crate::ext_fixture::FixtureView) -> Vec<(String, Json)> {
    let hovers = f
        .hover_calls
        .borrow()
        .iter()
        .map(|h| {
            h.as_ref()
                .map_or(Json::Null, crate::doc_view::link_hover_json)
        })
        .collect::<Vec<_>>();
    let texts = f
        .link_texts
        .borrow()
        .iter()
        .map(crate::doc_view::link_hover_json)
        .collect();
    vec![
        ("hover_count".into(), Json::Num(hovers.len() as f64)),
        ("hover_calls".into(), Json::Arr(hovers)),
        ("link_texts".into(), Json::Arr(texts)),
    ]
}

/// `ext-doc-call`'s arguments: exactly one of `{"format": <command>}` (bold,
/// italic, underline, bullets, numbering, indent, outdent, align-left,
/// align-center, align-right, align-justify), `{"font": <name>}`,
/// `{"size": <points>}`, `{"color": <RRGGBB or null>}`, `{"highlight":
/// <name or null>}`, `{"undo": true}`, `{"redo": true}`, `{"insert_text":
/// <text>}`, `{"copy": true}` or `{"cut": true}` (#1977), `{"insert_link":
/// {"text": <text>, "url": <url>}}`, `{"edit_link": {"text": <text>, "url":
/// <url>}}` or `{"remove_link": true}` (#1952), `{"insert_picture": {"hex":
/// <bytes as hex>, "content_type": <type>}}` or `{"paste": true}` (#1953).
fn ext_doc_call(args: &Json) -> Result<ExtDocCall, String> {
    use crate::ext::DocFormat as F;
    use docxcore::model::Align;
    const USAGE: &str = "ext-doc-call takes one of 'format', 'font', 'size', 'color', 'highlight', 'undo', 'redo', 'insert_text', 'copy', 'cut', 'insert_link', 'edit_link', 'remove_link', 'insert_picture' or 'paste'";
    let keys = [
        "format",
        "font",
        "size",
        "color",
        "highlight",
        "undo",
        "redo",
        "insert_text",
        "copy",
        "cut",
        "insert_link",
        "edit_link",
        "remove_link",
        "insert_picture",
        "paste",
    ];
    let given: Vec<&str> = keys
        .iter()
        .copied()
        .filter(|k| args.get(k).is_some())
        .collect();
    let [key] = given[..] else {
        return Err(USAGE.into());
    };
    let value = args.get(key).expect("given");
    let text_or_null = |v: &Json| match v {
        Json::Null => Ok(None),
        Json::Str(s) => Ok(Some(s.clone())),
        _ => Err(format!("'{key}' must be a string or null")),
    };
    Ok(ExtDocCall::Format(match key {
        "format" => match value.as_str() {
            Some("bold") => F::Bold,
            Some("italic") => F::Italic,
            Some("underline") => F::Underline,
            Some("bullets") => F::Bullets,
            Some("numbering") => F::Numbering,
            Some("indent") => F::Indent,
            Some("outdent") => F::Outdent,
            Some("align-left") => F::Align(Align::Left),
            Some("align-center") => F::Align(Align::Center),
            Some("align-right") => F::Align(Align::Right),
            Some("align-justify") => F::Align(Align::Justify),
            _ => return Err(format!("'format' is not a command: {value:?}")),
        },
        "font" => F::Font(value.as_str().ok_or("'font' must be a string")?.to_string()),
        "size" => match value {
            Json::Num(n) => F::Size(*n as f32),
            _ => return Err("'size' must be a number of points".into()),
        },
        "color" => F::Color(text_or_null(value)?),
        "highlight" => F::Highlight(text_or_null(value)?),
        "undo" | "redo" | "copy" | "cut" | "paste" => {
            if *value != Json::Bool(true) {
                return Err(format!("'{key}' must be true"));
            }
            return Ok(match key {
                "undo" => ExtDocCall::Undo,
                "redo" => ExtDocCall::Redo,
                "copy" => ExtDocCall::Copy,
                "paste" => ExtDocCall::Paste,
                _ => ExtDocCall::Cut,
            });
        }
        "insert_picture" => {
            const TAKES: &str =
                "'insert_picture' takes {\"hex\": <bytes as hex>, \"content_type\": <type>}";
            let field = |name: &str| value.get(name).and_then(Json::as_str).ok_or(TAKES);
            let bytes = hex_bytes(field("hex")?, "hex")?;
            return Ok(ExtDocCall::InsertPicture(
                bytes,
                field("content_type")?.to_string(),
            ));
        }
        "insert_text" => {
            let text = value.as_str().ok_or("'insert_text' must be a string")?;
            return Ok(ExtDocCall::InsertText(text.to_string()));
        }
        "insert_link" | "edit_link" => {
            let field = |name: &str| {
                value
                    .get(name)
                    .and_then(Json::as_str)
                    .map(str::to_string)
                    .ok_or_else(|| format!("'{key}' takes {{\"text\": <text>, \"url\": <url>}}"))
            };
            let (text, url) = (field("text")?, field("url")?);
            if key == "insert_link" {
                F::InsertLink { text, url }
            } else {
                F::EditLink { text, url }
            }
        }
        "remove_link" => {
            if *value != Json::Bool(true) {
                return Err("'remove_link' must be true".into());
            }
            F::RemoveLink
        }
        _ => unreachable!("a listed key"),
    }))
}

/// `ext-doc-document`'s reply: the document's top-level paragraphs (a table
/// is `{"table": true}`), each with its text, list (`num_id`, `ilvl`),
/// alignment and runs (text, bold, italic, underline, colour; a link's runs
/// among them, with its URL or `#` and bookmark as `link`, #1952) and its
/// inline pictures' relationship ids (`pictures`, #1953), whether the
/// package has a numbering part, whether there is a package
/// (`has_package`), and the media the top-level pictures name (`media`:
/// `rid`, the part it resolves to through the body's relationships, that
/// part's content type and byte count; `null`s for one that does not
/// resolve).
fn ext_doc_document_json(
    doc: &docxcore::model::Document,
    pkg: Option<&docxcore::package::Package>,
) -> Json {
    use docxcore::model::{Block, Inline, Run};
    fn run_json(r: &Run, link: Option<String>) -> Json {
        Json::obj(vec![
            ("text", Json::Str(r.text.clone())),
            ("bold", Json::Bool(r.props.bold)),
            ("italic", Json::Bool(r.props.italic)),
            ("underline", Json::Bool(r.props.underline)),
            ("color", r.props.color.clone().map_or(Json::Null, Json::Str)),
            ("link", link.map_or(Json::Null, Json::Str)),
        ])
    }
    let blocks = doc
        .body
        .iter()
        .map(|b| match b {
            Block::Paragraph(p) => {
                let runs = p
                    .content
                    .iter()
                    .flat_map(|c| match c {
                        Inline::Run(r) => vec![run_json(r, None)],
                        Inline::Hyperlink(h) => {
                            let url = h
                                .target
                                .clone()
                                .or_else(|| h.anchor.as_ref().map(|a| format!("#{a}")))
                                .unwrap_or_default();
                            let content = h.content.iter().filter_map(|c| match c {
                                Inline::Run(r) => Some(r),
                                _ => None,
                            });
                            h.runs
                                .iter()
                                .chain(content)
                                .map(|r| run_json(r, Some(url.clone())))
                                .collect()
                        }
                        _ => Vec::new(),
                    })
                    .collect();
                let pictures = p
                    .content
                    .iter()
                    .filter_map(|c| match c {
                        Inline::Raw(raw) => docxcore::image::inline_embed(raw),
                        _ => None,
                    })
                    .map(Json::Str)
                    .collect();
                Json::obj(vec![
                    ("text", Json::Str(p.plain_text())),
                    ("pictures", Json::Arr(pictures)),
                    (
                        "num_id",
                        p.props
                            .num_id
                            .map_or(Json::Null, |n| Json::Num(f64::from(n))),
                    ),
                    ("ilvl", Json::Num(f64::from(p.props.ilvl))),
                    (
                        "align",
                        Json::Str(crate::doc_view::align_name(p.props.align).into()),
                    ),
                    ("runs", Json::Arr(runs)),
                ])
            }
            _ => Json::obj(vec![("table", Json::Bool(true))]),
        })
        .collect();
    let mut rids: Vec<String> = Vec::new();
    for b in &doc.body {
        if let Block::Paragraph(p) = b {
            for c in &p.content {
                if let Inline::Raw(raw) = c {
                    rids.extend(docxcore::image::inline_embed(raw));
                }
            }
        }
    }
    let media = rids
        .into_iter()
        .map(|rid| {
            let target = pkg.and_then(|p| p.part_rel_target("word/document.xml", &rid));
            let part = pkg.zip(target.as_deref());
            let bytes = part.and_then(|(p, t)| p.part(t));
            let ty = part.and_then(|(p, t)| p.part_content_type(t));
            Json::obj(vec![
                ("rid", Json::Str(rid)),
                ("target", str_or_null(target.clone())),
                ("content_type", str_or_null(ty)),
                (
                    "bytes",
                    bytes.map_or(Json::Null, |b| Json::Num(b.len() as f64)),
                ),
            ])
        })
        .collect();
    Json::obj(vec![
        ("blocks", Json::Num(doc.body.len() as f64)),
        ("paragraphs", Json::Arr(blocks)),
        (
            "package_has_numbering",
            Json::Bool(pkg.is_some_and(|p| p.part("word/numbering.xml").is_some())),
        ),
        ("has_package", Json::Bool(pkg.is_some())),
        ("media", Json::Arr(media)),
    ])
}

/// A point of the test extension's document view: `view` (its middle),
/// `find:<field|prev|next|close>` (the open Find box's part, #1887),
/// `link:<n>` (the n-th painted link span's middle; `link:<n>:left` 8 px left
/// of it) or `word:<text>` (the
/// first painted word whose text, trimmed, is `<text>`; `:start` after it is
/// one pixel inside its left edge, `:end` one pixel past its last character,
/// at mid-height).
fn ext_doc_point(app: &crate::Docxy, part: &str, cx: &App) -> Result<Point<Pixels>, String> {
    let fixture = ext_fixture_view(app)?;
    let view = fixture.read(cx).doc.read(cx);
    if part == "view" {
        return view
            .viewport()
            .map(|b| b.center())
            .ok_or_else(|| "the view is not drawn yet".to_string());
    }
    if part.starts_with("vbar") || part.starts_with("hbar") {
        // The view's scrollbars (#2080).
        return view.bar_region(part).map(|b| b.center());
    }
    if let Some(at) = part.strip_prefix("find:") {
        // The open Find box's field, ↑, ↓ or × (#1887).
        return view.find_region(at).map(|b| b.center());
    }
    if part == "header" {
        // The fixture's header line, just above the view (#2003).
        return view
            .viewport()
            .map(|b| point(b.left() + px(20.), b.top() - px(6.)))
            .ok_or_else(|| "the view is not drawn yet".to_string());
    }
    if let Some(at) = part.strip_prefix("inset:left") {
        // The middle of the left padding (#2003), clear of the scroll bars
        // along the right and bottom edges: at the view's mid-height, or
        // (`:<word>`) beside the painted word `<word>`'s row.
        let left = crate::doc_view::resolve_page_inset(view.page_inset()).left;
        let b = view
            .viewport()
            .ok_or_else(|| "the view is not drawn yet".to_string())?;
        let y = match at.strip_prefix(':') {
            Some(word) => {
                view.word_bounds(word.trim())
                    .ok_or_else(|| format!("no painted word '{}'", word.trim()))?
                    .0
                    .center()
                    .y
            }
            None if at.is_empty() => b.center().y,
            None => return Err(format!("unknown region part 'inset:left{at}'")),
        };
        return Ok(point(b.left() + left / 2., y));
    }
    if let Some(n) = part.strip_prefix("picture:") {
        // The middle of the n-th painted inline picture (#1998).
        let n: usize = n
            .trim()
            .parse()
            .map_err(|_| "'ext-doc-picture' needs a numeric index".to_string())?;
        let pictures = view.picture_bounds();
        return pictures
            .get(n)
            .map(|b| b.center())
            .ok_or_else(|| format!("no picture {n}; {} drawn", pictures.len()));
    }
    if let Some(n) = part.strip_prefix("link:") {
        // `:left`: 8 px left of the span, at mid-height (the blank beside a
        // row that starts with the link).
        let (n, left) = match n.rsplit_once(':') {
            Some((n, "left")) => (n, true),
            _ => (n, false),
        };
        let n: usize = n
            .trim()
            .parse()
            .map_err(|_| "'ext-doc-link' needs a numeric index".to_string())?;
        let spans = view.link_spans();
        let (_, b) = spans
            .get(n)
            .ok_or_else(|| format!("no link {n}; {} drawn", spans.len()))?;
        return Ok(if left {
            point(b.left() - px(8.), b.center().y)
        } else {
            b.center()
        });
    }
    if let Some(word) = part.strip_prefix("word:") {
        let (text, edge) = match word.rsplit_once(':') {
            Some((t, e @ ("start" | "end"))) => (t, Some(e)),
            _ => (word, None),
        };
        let (b, text_end) = view
            .word_bounds(text.trim())
            .ok_or_else(|| format!("no painted word '{}'", text.trim()))?;
        let y = b.center().y;
        // A press resolves to the character under it, so the end is a pixel
        // past the last character: in the word's trailing space, or beside
        // the line (its end) for a word with none.
        return Ok(match edge {
            Some("start") => point(b.left() + px(1.), y),
            Some(_) => point(text_end + px(1.), y),
            None => b.center(),
        });
    }
    Err("the test extension's regions are ext-doc-view, ext-doc-header, ext-doc-inset:left[:<word>], ext-doc-find:<field|prev|next|close>, ext-doc-link:<n>[:left], ext-doc-picture:<n> and ext-doc-word:<text>[:start|:end]".into())
}

/// How long `ext-doc-read` asks again for (#1998): `None` once the view
/// has built `until_alt_tips` tooltips (`built`), or with no
/// `until_alt_tips`.
fn ext_doc_read_retry(args: &Json, built: usize) -> Result<Option<std::time::Duration>, String> {
    let until = match args.get("until_alt_tips") {
        None => return Ok(None),
        Some(Json::Num(n)) if *n >= 0. && n.fract() == 0. => *n as usize,
        Some(_) => return Err("'until_alt_tips' must be a whole number".into()),
    };
    let within = match args.get("within_ms") {
        None => 2000.,
        Some(Json::Num(ms)) if *ms >= 0. => *ms,
        Some(_) => return Err("'within_ms' must be a number of milliseconds".into()),
    };
    Ok((built < until).then(|| std::time::Duration::from_millis(within as u64)))
}

/// The active sheet's fill-handle point: the bottom-right corner of its
/// selection, which is where the grid centres the handle's hitbox.
fn fill_handle_point(app: &crate::Docxy) -> Result<Point<Pixels>, String> {
    let v = app
        .active_sheet()
        .ok_or_else(|| "the active tab is not a spreadsheet".to_string())?;
    let br = (v.sel.0.max(v.anchor.0), v.sel.1.max(v.anchor.1));
    Ok(app.cells_bounds(br, br)?.bottom_right())
}

/// The keystrokes of `key`'s and `real-key`'s arguments: `"key"`, or `"keys"`
/// as a list. All are parsed before any is pressed, so a typo in the third
/// does not leave the app half way through the sequence.
fn key_args(args: &Json) -> Result<Vec<Keystroke>, String> {
    let specs: Vec<String> = match args.get("keys") {
        Some(Json::Arr(items)) => items
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| "'keys' must be an array of strings".to_string())
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("'keys' must be an array of strings".to_string()),
        None => vec![arg_str(args, "key")?.to_string()],
    };
    if specs.is_empty() {
        return Err("'keys' is empty; there is nothing to press".to_string());
    }
    specs.iter().map(|s| parse_key(s)).collect()
}

/// `real-key`'s `"to-field"`: the field Tab moves the focus to (#1029). It
/// presses Tab only, so it takes no other key (`"key":"tab"` may say so) and
/// no `"keys"` or `"times"`.
fn to_field_arg(args: &Json) -> Result<Option<&str>, String> {
    let Some(field) = args.get("to-field") else {
        return Ok(None);
    };
    let name = field.as_str().ok_or("'to-field' must be a field name")?;
    if args.get("keys").is_some() || args.get("times").is_some() {
        return Err("'to-field' presses Tab only: it takes no 'keys' or 'times'".into());
    }
    match args.get("key") {
        None => {}
        Some(k) if k.as_str() == Some("tab") => {}
        Some(_) => return Err("'to-field' presses Tab only: 'key' may only be \"tab\"".into()),
    }
    Ok(Some(name))
}

/// The targets `pointer-click` takes; a call names exactly one (#1029).
const POINTER_TARGETS: [&str; 11] = [
    "region",
    "at",
    "dialog-field",
    "dialog-tab",
    "dialog-button",
    "dialog-control",
    "dialog-calendar",
    "dialog-cell",
    "dialog-richtool",
    "input",
    // A part of the Help tab (#1855).
    "help",
];

fn one_pointer_target(args: &Json) -> Result<(), String> {
    let named: Vec<&str> = POINTER_TARGETS
        .into_iter()
        .filter(|k| args.get(k).is_some())
        .collect();
    match named.len() {
        0 | 1 => Ok(()),
        _ => Err(format!(
            "pointer-click takes one target, not {}",
            named.join(" and ")
        )),
    }
}

/// `pointer-click`'s optional `"button"` (#1207): `"left"` (the default) or
/// `"right"`. A right-click names a `region`, where a context menu opens;
/// the dialog, input and `at` targets are left-click only.
fn pointer_button(args: &Json) -> Result<MouseButton, String> {
    let Some(b) = args.get("button") else {
        return Ok(MouseButton::Left);
    };
    match b.as_str() {
        Some("left") => Ok(MouseButton::Left),
        Some("right") if args.get("region").is_some() => Ok(MouseButton::Right),
        Some("right") => Err("a right-click names a 'region'".into()),
        _ => Err(r#"'button' must be "left" or "right""#.into()),
    }
}

/// The optional number `key` of a dialog-field click (`x` from the field's
/// left edge, `y` from its top, #1609).
fn field_num(args: &Json, key: &str) -> Result<Option<f64>, String> {
    args.get(key)
        .map(|v| {
            v.as_f64()
                .ok_or_else(|| format!("'{key}' must be a number"))
        })
        .transpose()
}

/// The optional `"offset":[dx,dy]` on `pointer-drag`: logical pixels added to
/// the resolved `to` point, for a drop that lands near — not on — its
/// target's centre (e.g. a drag that ends back on its own chip).
fn drag_offset(args: &Json) -> Result<Option<(f32, f32)>, String> {
    let Some(raw) = args.get("offset") else {
        return Ok(None);
    };
    let nums = raw.as_array().ok_or("'offset' must be [dx, dy]")?;
    if nums.len() != 2 {
        return Err("'offset' must be [dx, dy]".into());
    }
    let axis = |i: usize| {
        nums[i]
            .as_f64()
            .map(|n| n as f32)
            .ok_or_else(|| "'offset' entries must be numbers".to_string())
    };
    Ok(Some((axis(0)?, axis(1)?)))
}

/// A rectangle in physical screen pixels: what a harness crops a window capture
/// to. `x`/`y` are signed because a window on a monitor to the left of the
/// primary one has negative screen coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenRect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

impl ScreenRect {
    /// As the `rect` verb reports it.
    pub fn json(&self) -> Vec<(&'static str, Json)> {
        vec![
            ("x", Json::Num(self.x as f64)),
            ("y", Json::Num(self.y as f64)),
            ("w", Json::Num(self.w as f64)),
            ("h", Json::Num(self.h as f64)),
        ]
    }
}

/// Turn a window-relative logical rectangle into physical screen pixels.
///
/// `rect` is `(x, y, w, h)` from the client area's top-left; `origin` is where
/// that corner sits on the desktop, in the same logical units; `scale` is the
/// display's scale factor.
///
/// Both EDGES are rounded, rather than the origin being rounded and the size
/// scaled separately. Adjacent regions therefore keep sharing an edge in the
/// result exactly as they do on screen: rounding each size independently would
/// leave a one-pixel seam between two cells at some scroll positions and an
/// overlap at others, and a probe that samples a border would read the wrong
/// side of it.
pub fn screen_rect(rect: (f32, f32, f32, f32), origin: (f32, f32), scale: f32) -> ScreenRect {
    // A scale factor of zero or worse would collapse every rect onto a point;
    // 1.0 is the only sane fallback and matches an unscaled display.
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let (x, y, w, h) = rect;
    let left = ((origin.0 + x) * s).round();
    let top = ((origin.1 + y) * s).round();
    let right = ((origin.0 + x + w.max(0.0)) * s).round();
    let bottom = ((origin.1 + y + h.max(0.0)) * s).round();
    ScreenRect {
        x: left as i32,
        y: top as i32,
        w: (right - left).max(0.0) as u32,
        h: (bottom - top).max(0.0) as u32,
    }
}

/// The reference fields a test can name, and the target each one is.
pub fn parse_field(name: &str) -> Result<RefTarget, String> {
    let name = name.trim();
    let (head, index) = match name.split_once(':') {
        Some((h, i)) => {
            let n: usize = i.trim().parse().map_err(|_| {
                format!("'{name}': '{i}' is not a series number (they count from 0)")
            })?;
            (h.trim(), Some(n))
        }
        None => (name, None),
    };
    let indexed = |t: fn(usize) -> RefTarget| match index {
        Some(i) => Ok(t(i)),
        None => Err(format!("'{head}' needs a series number, e.g. {head}:0")),
    };
    match head.to_ascii_lowercase().as_str() {
        "chart-range" => Ok(RefTarget::ChartRange),
        "chart-title" => Ok(RefTarget::ChartTitle),
        "categories" => Ok(RefTarget::Categories),
        "series-name" => indexed(RefTarget::SeriesName),
        "series-values" => indexed(RefTarget::SeriesValues),
        "cond-format" => Ok(RefTarget::CondFormat),
        other => Err(format!(
            "unknown field '{other}' (chart-range, chart-title, categories, \
             series-name:N, series-values:N, cond-format)"
        )),
    }
}

/// The name a field reports itself under — [`parse_field`]'s inverse, so a
/// reply can be fed straight back into the next verb.
pub fn field_name(target: RefTarget) -> String {
    match target {
        RefTarget::ChartRange => "chart-range".into(),
        RefTarget::ChartTitle => "chart-title".into(),
        RefTarget::Categories => "categories".into(),
        RefTarget::SeriesName(i) => format!("series-name:{i}"),
        RefTarget::SeriesValues(i) => format!("series-values:{i}"),
        RefTarget::CondFormat => "cond-format".into(),
    }
}

/// `A1` for a cell.
fn a1(cell: (u32, u32)) -> String {
    cell_name(cell.0, cell.1)
}

/// `A1:C5` for a range (`A1` when it is one cell).
fn a1_range((r0, c0, r1, c1): (u32, u32, u32, u32)) -> String {
    if (r0, c0) == (r1, c1) {
        a1((r0, c0))
    } else {
        format!("{}:{}", a1((r0, c0)), a1((r1, c1)))
    }
}

fn str_or_null(v: Option<String>) -> Json {
    v.map(Json::Str).unwrap_or(Json::Null)
}

fn num_or_null(v: Option<usize>) -> Json {
    v.map(|n| Json::Num(n as f64)).unwrap_or(Json::Null)
}

// ---- reading the app ------------------------------------------------------

/// Snapshot of view controls needed to serialize a document without a window.
#[derive(Clone, Copy)]
struct ViewFlags {
    hf_edit: bool,
    page: bool,
    marks: bool,
    ruler: bool,
    navigation: bool,
    comments: bool,
    notes: bool,
    zoom: f32,
    dark: bool,
    gridlines: bool,
    /// Display for Review (#625), by its control name.
    display_mode: &'static str,
    /// The table pen on (#763): `pen` or `eraser`.
    draw: Option<&'static str>,
    /// Field codes shown, Alt+F9 (#1241).
    field_codes: bool,
}

impl ViewFlags {
    fn live(app: &crate::Docxy) -> Self {
        Self {
            hf_edit: app.hf_active(),
            page: app.page_view,
            marks: app.show_marks,
            ruler: app.show_ruler,
            navigation: app.show_nav,
            comments: app.show_comments,
            notes: app.show_notes,
            zoom: app.zoom,
            dark: app.theme_pref.resolve(app.os_appearance) == gpui_component::ThemeMode::Dark,
            gridlines: app.view_gridlines,
            display_mode: app.markup.name(),
            draw: app.draw_tool().map(crate::table_draw::Tool::name),
            field_codes: app.tabs.get(app.active).is_some_and(|t| t.field_codes),
        }
    }
}

fn signed(n: i32) -> Json {
    Json::Num(n as f64)
}
fn optional_signed(n: Option<i32>) -> Json {
    n.map(signed).unwrap_or(Json::Null)
}
fn optional_u32(n: Option<u32>) -> Json {
    n.map(|v| Json::Num(v as f64)).unwrap_or(Json::Null)
}
fn endpoint(position: &StoryOffset) -> Json {
    Json::obj(vec![
        ("story", Json::Str(position.story.clone())),
        ("offset", Json::Num(position.offset as f64)),
    ])
}

/// The document-only reply, shared by `state` and the `doc` verb.
fn doc_state(editor: &Editor, flags: &ViewFlags) -> Json {
    let flat = FlatDocument::new(&editor.doc);
    let caret = flat.locate(&editor.caret);
    let anchor = editor
        .anchor
        .as_ref()
        .and_then(|c| flat.locate(c))
        .or_else(|| caret.clone());
    let cross_story = matches!((&caret, &anchor), (Some(c), Some(a)) if c.story != a.story);
    let sel = match (&caret, &anchor) {
        (Some(c), Some(a)) if c.story == a.story => Json::obj(vec![
            ("story", Json::Str(c.story.clone())),
            ("start", Json::Num(c.offset.min(a.offset) as f64)),
            ("end", Json::Num(c.offset.max(a.offset) as f64)),
        ]),
        _ => Json::Null,
    };
    let p = editor.caret_para_props();
    let r = editor.caret_props();
    // Over the table, paragraph and character styles (#1427).
    let shown = editor.caret_props_shown();
    let alignment = crate::doc_view::align_name(p.align);
    let vert_align = match r.vert_align {
        VertAlign::Baseline => "baseline",
        VertAlign::Superscript => "superscript",
        VertAlign::Subscript => "subscript",
    };
    let para_index = caret.as_ref().and_then(|c| {
        flat.story(&c.story)
            .and_then(|s| s.paragraph_index(&editor.caret))
    });
    let para = Json::obj(vec![
        ("index", num_or_null(para_index)),
        ("style", str_or_null(p.style_id)),
        ("alignment", Json::Str(alignment.into())),
        (
            "ind",
            Json::obj(vec![
                ("left", signed(p.indent)),
                ("right", signed(p.indent_right)),
                ("first_line", signed(p.first_line)),
            ]),
        ),
        (
            "spacing",
            Json::obj(vec![
                ("before", optional_signed(p.spacing.before)),
                ("after", optional_signed(p.spacing.after)),
                ("line", optional_signed(p.spacing.line)),
                ("rule", str_or_null(p.spacing.line_rule)),
            ]),
        ),
        (
            "list",
            p.num_id
                .map(|id| Json::obj(vec![("num_id", signed(id)), ("level", signed(p.ilvl))]))
                .unwrap_or(Json::Null),
        ),
    ]);
    let run = Json::obj(vec![
        ("bold", Json::Bool(r.bold)),
        ("italic", Json::Bool(r.italic)),
        ("shown_bold", Json::Bool(shown.bold)),
        ("shown_italic", Json::Bool(shown.italic)),
        ("underline", Json::Bool(r.underline)),
        ("strike", Json::Bool(r.strike)),
        ("font", str_or_null(r.font)),
        ("size_half_pts", optional_u32(r.size_half_pts)),
        ("color", str_or_null(r.color)),
        ("highlight", str_or_null(r.highlight)),
        ("vert_align", Json::Str(vert_align.into())),
        // The target of the hyperlink holding the caret's character (#1950);
        // a document tab follows no picture links (#1999), so no rels.
        (
            "link",
            str_or_null(
                docxcore::editor::resolve_para(&editor.doc.body, &editor.caret.path).and_then(
                    |p| crate::doc_view::link_at(p, editor.caret.offset, &Default::default()),
                ),
            ),
        ),
    ]);
    let view = Json::obj(vec![
        (
            "layout",
            Json::Str(if flags.page { "print" } else { "web" }.into()),
        ),
        ("marks", Json::Bool(flags.marks)),
        ("ruler", Json::Bool(flags.ruler)),
        ("navigation", Json::Bool(flags.navigation)),
        ("comments_pane", Json::Bool(flags.comments)),
        ("notes_pane", Json::Bool(flags.notes)),
        ("zoom", Json::Num(flags.zoom as f64)),
        (
            "theme",
            Json::Str(if flags.dark { "dark" } else { "light" }.into()),
        ),
        ("gridlines", Json::Bool(flags.gridlines)),
        ("draw", str_or_null(flags.draw.map(str::to_string))),
        ("display_mode", Json::Str(flags.display_mode.into())),
        ("field_codes", Json::Bool(flags.field_codes)),
    ]);
    Json::obj(vec![
        ("text", Json::Str(flat.main().text.clone())),
        (
            "textboxes",
            Json::Arr(
                flat.stories
                    .iter()
                    .skip(1)
                    .map(|s| {
                        Json::obj(vec![
                            ("story", Json::Str(s.id.clone())),
                            ("text", Json::Str(s.text.clone())),
                        ])
                    })
                    .collect(),
            ),
        ),
        ("sel", sel),
        (
            "anchor",
            anchor.as_ref().map(endpoint).unwrap_or(Json::Null),
        ),
        ("caret", caret.as_ref().map(endpoint).unwrap_or(Json::Null)),
        ("cross_story", Json::Bool(cross_story)),
        ("hf_edit", Json::Bool(flags.hf_edit)),
        ("para", para),
        ("run", run),
        ("view", view),
        ("table", table_state(editor)),
    ])
}

/// `state.preview` (#764): what a frame drew in place of the document.
fn preview_json(drawn: Option<&crate::table_tab::DrawnPreview>) -> Json {
    use crate::table_tab::PreviewKind;
    let Some(d) = drawn else {
        return Json::Null;
    };
    let mut out = match d.kind {
        PreviewKind::Grid { cols, rows } => vec![
            ("kind", Json::Str("grid".into())),
            ("cols", Json::Num(cols as f64)),
            ("rows", Json::Num(rows as f64)),
        ],
        PreviewKind::Style(_) => vec![("kind", Json::Str("style".into()))],
    };
    out.push(("tables", Json::Num(d.tables as f64)));
    out.push(("style", d.style.clone().map_or(Json::Null, Json::Str)));
    // Pages are drawn in Print Layout only: null in Draft.
    out.push(("pages", d.pages.map_or(Json::Null, |p| Json::Num(p as f64))));
    Json::obj(out)
}

/// The caret's innermost table (#705), or null: its row count, the caret's
/// row and cell, its style and style options, the caret cell's shading and
/// text direction, the cell-range selection when it lies in this table, and
/// each cell's paragraphs as text (a tab shows as `⇥`, as the issues write
/// it, so a script can name it). Every field describes this one table, even
/// while a selection reaches out of it into an enclosing table.
fn table_state(editor: &Editor) -> Json {
    let Some(pos) = editor.table_at_caret() else {
        return Json::Null;
    };
    let Some(t) = editor.table(&pos.table) else {
        return Json::Null;
    };
    let cells = t
        .rows
        .iter()
        .map(|row| {
            Json::Arr(
                row.cells
                    .iter()
                    .map(|cell| {
                        Json::Arr(
                            cell.blocks
                                .iter()
                                .map(|b| Json::Str(b.plain_text().replace('\t', "⇥")))
                                .collect(),
                        )
                    })
                    .collect(),
            )
        })
        .collect();
    let props = docxcore::table::table_props(t);
    let look = props
        .get("w:tblLook")
        .map(docxcore::table_props::TblLook::parse)
        .unwrap_or_default();
    let range = editor.cell_range().filter(|r| r.table == pos.table);
    let range = range.map_or(Json::Null, |r| {
        Json::obj(vec![
            ("top", Json::Num(r.top as f64)),
            ("bottom", Json::Num(r.bottom as f64)),
            ("left", Json::Num(r.left as f64)),
            ("right", Json::Num(r.right as f64)),
        ])
    });
    let map = docxcore::table::GridMap::of(t);
    Json::obj(vec![
        ("rows", Json::Num(t.rows.len() as f64)),
        ("columns", Json::Num(map.width(t) as f64)),
        ("row", Json::Num(pos.row as f64)),
        ("cell", Json::Num(pos.cell as f64)),
        ("style", str_or_null(props.attr("w:tblStyle", "w:val"))),
        ("look", Json::Str(format!("{:04X}", look.bits()))),
        ("shading", str_or_null(editor.cell_shading())),
        ("text_direction", str_or_null(editor.cell_text_direction())),
        ("range", range),
        ("cells", Json::Arr(cells)),
        // The table's shape (#763): each cell's grid span and vertical
        // merge, and each row's set height (twips, or null).
        ("spans", Json::Arr(t.rows.iter().map(row_spans).collect())),
        ("vmerge", Json::Arr(t.rows.iter().map(row_vmerge).collect())),
        (
            "heights",
            Json::Arr(
                t.rows
                    .iter()
                    .map(|row| {
                        docxcore::table_props::row_height(&row.raw_props)
                            .map_or(Json::Null, |(h, _)| Json::Num(h as f64))
                    })
                    .collect(),
            ),
        ),
    ])
}

fn row_spans(row: &docxcore::model::Row) -> Json {
    Json::Arr(
        row.cells
            .iter()
            .map(|c| Json::Num(c.grid_span.max(1) as f64))
            .collect(),
    )
}

fn row_vmerge(row: &docxcore::model::Row) -> Json {
    use docxcore::model::VMerge;
    Json::Arr(
        row.cells
            .iter()
            .map(|c| {
                Json::Str(
                    match c.v_merge {
                        VMerge::None => "none",
                        VMerge::Restart => "restart",
                        VMerge::Continue => "continue",
                    }
                    .into(),
                )
            })
            .collect(),
    )
}

/// A window point, px.
type WinPoint = (f32, f32);

/// `table-draw`'s `from` and `to` as window points (see the verb).
fn table_draw_points(app: &crate::Docxy, args: &Json) -> Result<(WinPoint, WinPoint), String> {
    let point = |key: &str| -> Result<(f32, f32), String> {
        let a = args
            .get(key)
            .and_then(Json::as_array)
            .filter(|a| a.len() == 2)
            .ok_or_else(|| format!("'{key}' must be [x, y]"))?;
        let n = |j: &Json| j.as_f64().map(|v| v as f32);
        match (n(&a[0]), n(&a[1])) {
            (Some(x), Some(y)) => Ok((x, y)),
            _ => Err(format!("'{key}' must be [x, y] numbers")),
        }
    };
    let frac = matches!(args.get("frac"), Some(Json::Bool(true)));
    let (ox, oy, w, h) = match args.get_str("in").unwrap_or("page") {
        "table" => {
            let path = app
                .edit_target_ref()
                .and_then(|e| e.table_at_caret())
                .ok_or("the caret is not in a table")?
                .table;
            let hf = app.hf_active();
            let geom = app.draw_geom.borrow();
            let t = geom
                .on_screen()
                .tables
                .iter()
                .find(|t| t.hf == hf && t.path == path)
                .ok_or(
                    "the table is not drawn with a pen on yet: turn a pen on and settle a frame",
                )?;
            let top = t.rows.first().map_or(0.0, |r| r.top);
            let bottom = t.rows.last().map_or(0.0, |r| r.bottom);
            let w = crate::tw_px(t.grid.last().copied().unwrap_or(0) as i32, t.zoom);
            (t.left, top, w, bottom - top)
        }
        "page" => {
            let page = args.get_usize("page").unwrap_or(1).max(1);
            let probe = app.ruler_probe.borrow();
            let r = if probe.draft {
                // Draft's text column, from the top of the view.
                let (col, view) = probe
                    .draft_column
                    .zip(probe.viewport)
                    .ok_or("the view is not drawn")?;
                crate::ScreenRect {
                    x: col.x,
                    y: view.y,
                    w: col.w,
                    h: view.h,
                }
            } else {
                probe
                    .contents
                    .get(page - 1)
                    .copied()
                    .flatten()
                    .ok_or("that page is not drawn")?
            };
            (r.x, r.y, r.w, r.h)
        }
        other => return Err(format!("'in' is table or page, not {other}")),
    };
    let at = |(x, y): (f32, f32)| {
        if frac {
            (ox + x * w, oy + y * h)
        } else {
            (ox + x, oy + y)
        }
    };
    Ok((at(point("from")?), at(point("to")?)))
}

/// The line numbers Print Layout painted last frame (#746): one
/// `{page, n, x, y}` per drawn number; `page` is 1-based, `x`/`y` window
/// px rounded to a tenth. Empty in Draft/Web layout and when the document
/// has no `w:lnNumType`.
fn line_numbers_state(app: &crate::Docxy) -> Json {
    let probe = app.line_probe.borrow();
    let tenth = |n: f32| Json::Num(((n * 10.0).round() / 10.0) as f64);
    Json::Arr(
        probe
            .painted
            .iter()
            .map(|p| {
                Json::obj(vec![
                    ("page", Json::Num(p.page as f64 + 1.0)),
                    ("n", Json::Num(p.n as f64)),
                    ("x", tenth(p.x)),
                    ("y", tenth(p.y)),
                ])
            })
            .collect(),
    )
}

/// Ruler coordinates come from the last painted frame, in logical pixels.
fn ruler_state(app: &crate::Docxy) -> Json {
    if !app.show_ruler {
        return Json::Null;
    }
    let probe = app.ruler_probe.borrow();
    let Some(g) = probe.painted.as_ref() else {
        return Json::Null;
    };
    let tenth = |n: f32| Json::Num(((n * 10.0).round() / 10.0) as f64);
    let mut fields = vec![
        ("frame", Json::Num(app.frame as f64)),
        ("first_offset", tenth(g.first_x - g.content_x)),
        ("left_offset", tenth(g.left_x - g.content_x)),
        ("right_offset", tenth(g.content_right - g.right_x)),
    ];
    if g.draft {
        fields.push(("column_inset", tenth(g.content_x - g.viewport.x)));
        fields.push(("text_inset", Json::Null));
        fields.push(("vtop_inset", Json::Null));
        fields.push(("vbottom_inset", Json::Null));
        fields.push(("tracked_page", Json::Null));
    } else {
        fields.push(("column_inset", Json::Null));
        fields.push(("text_inset", tenth(g.content_x - g.page_x)));
        fields.push(("vtop_inset", tenth(g.content_y - g.page_y)));
        fields.push(("vbottom_inset", tenth(g.page_bottom - g.content_bottom)));
        fields.push((
            "tracked_page",
            g.tracked_page
                .map(|i| Json::Num(i as f64))
                .unwrap_or(Json::Null),
        ));
    }
    // The tab stops the ruler draws, in twips from the text's left edge.
    let tabs = app
        .ruler_para()
        .1
        .iter()
        .map(|t| {
            Json::obj(vec![
                ("pos", Json::Num(t.pos as f64)),
                ("align", Json::Str(format!("{:?}", t.align).to_lowercase())),
            ])
        })
        .collect();
    fields.push(("tabs", Json::Arr(tabs)));
    Json::obj(fields)
}

fn live_doc_state(app: &crate::Docxy, _window: &Window) -> Result<Json, String> {
    let mut doc = doc_state(active_doc(app)?, &ViewFlags::live(app));
    if let Json::Obj(fields) = &mut doc {
        fields.push(("ruler".into(), ruler_state(app)));
        fields.push(("line_numbers".into(), line_numbers_state(app)));
        fields.push(("flow".into(), flow_state(app)));
        fields.push(("page".into(), page_state(app)));
        fields.push(("scroll".into(), scroll_state(app)));
        // The page the document last drew on (#2079): Word's dark mode
        // (`dark`) or not (`light`), its colour (Print Layout's sheet, Web
        // Layout's ground), and the body's runs' inks on what they sit on.
        let page = app.painted_page.get();
        fields.push((
            "page_mode".into(),
            page.map_or(Json::Null, |(_, dark)| {
                Json::Str(if dark { "dark" } else { "light" }.into())
            }),
        ));
        fields.push((
            "page_color".into(),
            page.map_or(Json::Null, |(c, _)| Json::Str(format!("{c:06x}"))),
        ));
        fields.push((
            "inks".into(),
            crate::painted_inks_json(&app.painted_inks.borrow()),
        ));
        fields.push(("comments".into(), comments_state(app)));
        if let Some(tab) = app.tabs.get(app.active) {
            fields.push(("mail".into(), mail_state(tab)));
        }
    }
    Ok(doc)
}

/// The comment balloons' markup area as the last frame painted it (#2232),
/// in window coordinates (px, rounded): `markup` (shown), `view` (`print`,
/// `web` or `null`), `area` (`{x, w}`: the markup area's left and width),
/// `balloons` (in body order: `id`, `author`, `date` as shown (`w:date` as
/// written, or Word's true UTC date in the local zone when the package has
/// one: `balloons::shown_date`), `text`, `fill` / `ink` / `edge`
/// (`rrggbb`), `selected`, `page` (1-based in Print Layout, else `null`),
/// `rect` / `anchor` (`{kind, x, y, line_top, line_h}`: the connector's
/// start, the marker it was painted by (`reference`, else the range's `end`
/// or `start`) and its line) / `connector` (its three points), each `null` until painted,
/// `pushed` (its top below its anchor's line top), `in_view` (wholly inside
/// the view)), `count` (the balloons painted), `resolved_hidden` (the
/// listed comments that are resolved, so have none), `stacked_ok` (the
/// painted balloons follow the stacking rule against their painted
/// anchors: [`crate::balloons::stacked_ok`]), `connectors_ok` (each painted
/// balloon has a painted anchor and a connector; the connector turns, within
/// a pixel, on the page's (Print Layout) or the text column's (Web Layout)
/// right edge as the ruler probe painted it, not as the markup area's own
/// probes did; and the anchor lies left of that edge and the balloon right
/// of it. The connector's ends are computed from the painted anchor and
/// balloon, so they are not checked against them) and `all_readable` (every
/// balloon's text reads on its fill at 4.5:1).
fn comments_state(app: &crate::Docxy) -> Json {
    use crate::balloons::{Rect, stacked_ok};
    let st = app.balloon_state.borrow();
    let probe = app.ruler_probe.borrow();
    let num = |v: f32| Json::Num(f64::from(v.round()));
    let hex = |c: u32| Json::Str(format!("{c:06x}"));
    let rect_json = |r: &Rect| {
        Json::obj(vec![
            ("x", num(r.x)),
            ("y", num(r.y)),
            ("w", num(r.w)),
            ("h", num(r.h)),
        ])
    };
    let near = |a: f32, b: f32| (a - b).abs() <= 1.0;
    let view_rect = probe.viewport;
    let mut painted = Vec::new();
    let mut connectors_ok = true;
    let mut readable = true;
    let mut balloons = Vec::new();
    for d in &st.drawn {
        let rect = st
            .balloons
            .iter()
            .find(|(id, _)| *id == d.id)
            .map(|(_, r)| *r);
        let anchor = st.painted_anchor(&d.id);
        let line_top = anchor.map(|m| m.mid - m.line_h / 2.0);
        let conn = st
            .connectors
            .iter()
            .find(|(id, _)| *id == d.id)
            .map(|(_, c)| *c);
        readable &= crate::dark_page::contrast(d.look.ink, d.look.fill) >= 4.5;
        if let (Some(r), Some(top)) = (rect, line_top) {
            painted.push((r, top));
        }
        if let Some(r) = rect {
            // The right edge, from the ruler probe's painted page or column,
            // not from the markup area's own probes.
            let edge = match st.view {
                Some(crate::balloons::View::Print) => probe
                    .pages
                    .get(d.page)
                    .copied()
                    .flatten()
                    .map(|p| p.x + p.w),
                _ => probe.draft_column.map(|c| c.x + c.w),
            };
            connectors_ok &= match (conn, anchor, edge) {
                (Some(c), Some(m), Some(edge)) => {
                    near(c[1].0, edge) && m.x < edge + 1.0 && r.x > edge - 1.0
                }
                _ => false,
            };
        }
        balloons.push(Json::obj(vec![
            ("id", Json::Str(d.id.clone())),
            ("author", Json::Str(d.author.clone())),
            ("date", Json::Str(d.date.clone())),
            ("text", Json::Str(d.text.clone())),
            ("fill", hex(d.look.fill)),
            ("ink", hex(d.look.ink)),
            ("edge", hex(d.look.edge)),
            ("selected", Json::Bool(d.selected)),
            (
                "page",
                match st.view {
                    Some(crate::balloons::View::Print) => Json::Num(d.page as f64 + 1.0),
                    _ => Json::Null,
                },
            ),
            ("rect", rect.as_ref().map_or(Json::Null, rect_json)),
            (
                "anchor",
                anchor.map_or(Json::Null, |m| {
                    Json::obj(vec![
                        (
                            "kind",
                            Json::Str(
                                match m.kind {
                                    crate::balloons::Mark::Reference => "reference",
                                    crate::balloons::Mark::End => "end",
                                    crate::balloons::Mark::Start => "start",
                                }
                                .into(),
                            ),
                        ),
                        ("x", num(m.x)),
                        ("y", num(m.mid)),
                        ("line_top", num(m.mid - m.line_h / 2.0)),
                        ("line_h", num(m.line_h)),
                    ])
                }),
            ),
            (
                "connector",
                conn.map_or(Json::Null, |c| {
                    Json::Arr(
                        c.iter()
                            .map(|(x, y)| Json::Arr(vec![num(*x), num(*y)]))
                            .collect(),
                    )
                }),
            ),
            (
                "pushed",
                Json::Bool(matches!((rect, line_top), (Some(r), Some(t)) if r.y > t + 1.0)),
            ),
            (
                "in_view",
                match (rect, view_rect) {
                    (Some(r), Some(v)) => {
                        Json::Bool(r.y >= v.y - 0.5 && r.bottom() <= v.y + v.h + 0.5)
                    }
                    _ => Json::Null,
                },
            ),
        ]));
    }
    let area = match st.view {
        Some(crate::balloons::View::Print) => st
            .strips
            .first()
            .copied()
            .flatten()
            .map(|s| Json::obj(vec![("x", num(s.x)), ("w", num(st.area_w))])),
        Some(crate::balloons::View::Web) => st
            .column_right
            .map(|x| Json::obj(vec![("x", num(x)), ("w", num(st.area_w))])),
        None => None,
    };
    Json::obj(vec![
        ("markup", Json::Bool(st.view.is_some())),
        (
            "view",
            match st.view {
                Some(crate::balloons::View::Print) => Json::Str("print".into()),
                Some(crate::balloons::View::Web) => Json::Str("web".into()),
                None => Json::Null,
            },
        ),
        ("area", area.unwrap_or(Json::Null)),
        ("count", Json::Num(st.balloons.len() as f64)),
        ("resolved_hidden", Json::Num(st.resolved_hidden as f64)),
        ("stacked_ok", Json::Bool(stacked_ok(&painted))),
        (
            "connectors_ok",
            Json::Bool(connectors_ok && st.connectors.len() == st.balloons.len()),
        ),
        ("all_readable", Json::Bool(readable)),
        ("balloons", Json::Arr(balloons)),
    ])
}

/// The document view's scroll and scrollbars (#2080): `scroll_y` /
/// `max_scroll_y` and `scroll_x` / `max_scroll_x` (px, within what the last
/// frame allowed), `vbar` / `hbar` (`null` while that bar is not shown, else
/// its `track` and the thumb on it, `thumb_start` / `thumb_len`, px:
/// `crate::doc_scrollbar::bar_json`), `page_tip` (the `Page N of M` tip a
/// dragged Print Layout thumb shows, else `null`), and in Print Layout
/// (`null` in the flow view) `page_count`, `top_page` (1-based: the page
/// at the view's top, the last at the end) and `page_left_in_view` /
/// `page_right_in_view` (page 1's painted left / right edge inside the
/// view, half a pixel of slack), and `caret_in_view`: the painted piece the
/// caret is in or after lies inside the view (`null` when it is not
/// painted).
fn scroll_state(app: &crate::Docxy) -> Json {
    let probe = app.ruler_probe.borrow();
    let num = |v: f32| Json::Num(f64::from(v.round()));
    let handle = &app.doc_scroll;
    let max = handle.max_offset();
    let (max_x, max_y) = (f32::from(max.x).max(0.), f32::from(max.y).max(0.));
    let (x, y) = (
        (-f32::from(handle.offset().x)).clamp(0., max_x),
        (-f32::from(handle.offset().y)).clamp(0., max_y),
    );
    let view = probe.viewport;
    let print = !probe.draft;
    let page1 = probe.pages.first().copied().flatten();
    let edge_in = |at: f32| {
        view.map_or(Json::Null, |v| {
            Json::Bool(at >= v.x - 0.5 && at <= v.x + v.w + 0.5)
        })
    };
    let (left, right) = match (print, page1) {
        (true, Some(p)) => (edge_in(p.x), edge_in(p.x + p.w)),
        _ => (Json::Null, Json::Null),
    };
    let caret = active_doc(app)
        .ok()
        .and_then(|ed| crate::caret_piece_bounds(&ed.caret.path, ed.caret.offset));
    let caret_in_view = match (caret, view) {
        (Some(c), Some(v)) => {
            let (cx0, cy0) = (f32::from(c.left()), f32::from(c.top()));
            let (cx1, cy1) = (f32::from(c.right()), f32::from(c.bottom()));
            Json::Bool(
                cx0 >= v.x - 0.5
                    && cx1 <= v.x + v.w + 0.5
                    && cy0 >= v.y - 0.5
                    && cy1 <= v.y + v.h + 0.5,
            )
        }
        _ => Json::Null,
    };
    let pages = probe.pages.len();
    Json::obj(vec![
        ("scroll_y", num(y)),
        ("max_scroll_y", num(max_y)),
        ("scroll_x", num(x)),
        ("max_scroll_x", num(max_x)),
        ("vbar", crate::doc_scrollbar::bar_json(&app.doc_vbar)),
        ("hbar", crate::doc_scrollbar::bar_json(&app.doc_hbar)),
        ("page_tip", app.doc_vbar.tip().map_or(Json::Null, Json::Str)),
        (
            "page_count",
            if print {
                Json::Num(pages as f64)
            } else {
                Json::Null
            },
        ),
        (
            "top_page",
            if print {
                app.print_pages()
                    .top(handle)
                    .map_or(Json::Null, |(n, _)| Json::Num((n + 1) as f64))
            } else {
                Json::Null
            },
        ),
        ("page_left_in_view", left),
        ("page_right_in_view", right),
        ("caret_in_view", caret_in_view),
    ])
}

/// The document view's horizontal scroll and painted tables (#1895):
/// `scroll_x` / `max_scroll_x` (px), `text_width` (the flow view's text
/// column as last painted, px; `null` before Web Layout has drawn),
/// `text_column` (#1922: [`text_column`]'s `left` from the view's left and
/// `width`, px; `null` before it is painted), and `tables`, each top-level
/// table the last frame painted (`block`, `width`, its `left` / `right`
/// edges from the view's left, px, `fits_text`, `right_in_view` and
/// `place` across `text_column`, `null` without one:
/// `crate::painted_tables_json`), and `pictures`, each body inline picture
/// the last frame built (`width`, `height`, clip `radius`, `shape`, `round`:
/// `crate::pictures::drawn_pictures_json`, #1926), and `layout`, the flow
/// view's paragraphs (`crate::doc_view::painted_layout_json`, #1986; `null`
/// in Print Layout).
fn flow_state(app: &crate::Docxy) -> Json {
    let probe = app.ruler_probe.borrow();
    let num = |v: f32| Json::Num(f64::from(v.round()));
    let max_x = f32::from(app.doc_scroll.max_offset().x).max(0.);
    Json::obj(vec![
        // Within what the last frame allowed: gpui clamps a wheel's offset
        // only as it paints.
        (
            "scroll_x",
            num((-f32::from(app.doc_scroll.offset().x)).clamp(0., max_x)),
        ),
        ("max_scroll_x", num(max_x)),
        ("text_width", probe.draft_text_w.map_or(Json::Null, num)),
        // The text column the tables' `place` is read against (#1922):
        // its left from the view's left, and its width.
        (
            "text_column",
            text_column(&probe).map_or(Json::Null, |(x, w)| {
                let x0 = probe.viewport.map_or(0., |v| v.x);
                Json::obj(vec![("left", num(x - x0)), ("width", num(w))])
            }),
        ),
        (
            "tables",
            crate::painted_tables_json(
                &app.painted_tables,
                probe.draft_text_w,
                probe.viewport.map(|v| (v.x, v.w)),
                text_column(&probe),
            ),
        ),
        // The body's inline pictures as last drawn (#1926).
        (
            "pictures",
            crate::pictures::drawn_pictures_json(&app.drawn_pictures),
        ),
        // The flow view's paragraphs as last painted (#1986), as the test
        // extension's `ext-doc-layout` reads them; `null` in Print Layout
        // or before Web Layout has drawn.
        (
            "layout",
            match (probe.draft, probe.draft_column) {
                (true, Some(column)) => {
                    crate::doc_view::painted_layout_json(&app.painted_paras.borrow(), column.x)
                }
                _ => Json::Null,
            },
        ),
    ])
}

/// Print Layout's paragraphs as last painted (#2231), as `flow.layout`
/// reports the flow view's: x from the first page's text column, each
/// paragraph's marker, lines, highlighted runs and border sides; `null`
/// in a flow view or before Print Layout has drawn.
fn page_state(app: &crate::Docxy) -> Json {
    let probe = app.ruler_probe.borrow();
    let layout = match (probe.draft, text_column(&probe)) {
        (false, Some((x, _))) => {
            crate::doc_view::painted_layout_json(&app.painted_paras.borrow(), x)
        }
        _ => Json::Null,
    };
    Json::obj(vec![("layout", layout)])
}

/// The text column a document tab drew its body in (#1922), its x and
/// width in window coordinates: Web Layout's, else Print Layout's first
/// page's first band.
fn text_column(probe: &crate::RulerProbe) -> Option<(f32, f32)> {
    if probe.draft {
        probe.draft_column
    } else {
        probe.contents.first().copied().flatten()
    }
    .map(|c| (c.x, c.w))
}

/// The tab's mail merge (#628): the main document type (`null` for a Normal
/// Word Document), the attached list's rows and columns, the previewed
/// record (1-based), the Preview and Highlight toggles, the data source the
/// document names but has not read, and the body's text as it shows: a
/// field as its value or placeholder, paragraphs joined by `¶`.
fn mail_state(tab: &crate::DocTab) -> Json {
    let m = &tab.mail;
    let text = match &tab.surface {
        crate::Surface::Doc(ed) => ed
            .doc
            .plain_text()
            .replace(docxcore::merge::preview::EMPTY_PREVIEW, "")
            .trim_end_matches('\n')
            .replace('\n', "\u{b6}"),
        _ => String::new(),
    };
    Json::obj(vec![
        (
            "doc_type",
            m.doc_type.map_or(Json::Null, |t| {
                Json::Str(crate::mailings_tab::doc_type_name(t).into())
            }),
        ),
        (
            "rows",
            Json::Num(m.recipients.as_ref().map_or(0, |r| r.rows.len()) as f64),
        ),
        (
            "columns",
            Json::Arr(
                m.recipients
                    .iter()
                    .flat_map(|r| r.headers.iter().cloned().map(Json::Str))
                    .collect(),
            ),
        ),
        ("record", Json::Num((m.record + 1) as f64)),
        ("preview", Json::Bool(m.preview)),
        ("highlight", Json::Bool(m.highlight)),
        ("pending", str_or_null(m.pending_source.clone())),
        ("text", Json::Str(text)),
    ])
}

pub(crate) fn active_doc(app: &crate::Docxy) -> Result<&Editor, String> {
    match app.tabs.get(app.active).map(|t| &t.surface) {
        Some(crate::Surface::Doc(ed)) => Ok(ed),
        _ => Err("the active tab is not a document".into()),
    }
}

/// Which ribbon the active tab draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RibbonSurface {
    /// The declarative ribbonspec model: the document's and Project's
    /// (`ribbon_for`), or an extension's tab's (#1870, `ext_ribbon`).
    Model,
    /// The spreadsheet ribbon (`sheet_ribbon::SHEET_RIBBON`).
    Sheet,
}

/// Ribbon verbs address only a ribbon the window is drawing.
fn ribbon_surface(app: &crate::Docxy) -> Result<RibbonSurface, String> {
    if app.backstage {
        return Err("the ribbon is hidden while File (backstage) is open".into());
    }
    if app.ribbon_min {
        return Err("the ribbon is collapsed".into());
    }
    match app.tabs.get(app.active).map(|t| &t.surface) {
        Some(crate::Surface::Doc(_) | crate::Surface::Project(_)) => Ok(RibbonSurface::Model),
        // An extension's tab whose surface describes a ribbon (#1870).
        Some(crate::Surface::Ext(_)) if app.active_ext_ribbon().is_some() => {
            Ok(RibbonSurface::Model)
        }
        Some(crate::Surface::Sheet(_)) => Ok(RibbonSurface::Sheet),
        _ => Err("the active tab has no ribbon".into()),
    }
}

/// One sheet ribbon command, in the document ribbon's reply shape. A sheet
/// button has no screentip or KeyTip, so the tip title is the label.
///
/// `menu` is the id of the drop-down button whose menu lists the command, as
/// a document ribbon split's items carry it.
fn sheet_command_json(
    app: &crate::Docxy,
    cmd: &crate::sheet_ribbon::SheetCmd,
    menu: Option<&str>,
) -> Json {
    let label = cmd.label(app.sheet_act_toggled(cmd.act));
    let mut fields = vec![
        ("id", Json::Str(cmd.id.into())),
        ("label", Json::Str(label.into())),
        (
            "tip",
            Json::obj(vec![
                ("title", Json::Str(label.into())),
                ("body", Json::Str(String::new())),
            ]),
        ),
        ("key_tip", Json::Str(String::new())),
        (
            "checked",
            Json::Bool(
                crate::sheet_ribbon::act_on(cmd.act, &app.active_xf())
                    || app.sheet_act_checked(cmd.act),
            ),
        ),
        ("enabled", Json::Bool(cmd.enabled())),
    ];
    if let Some(menu) = menu {
        fields.push(("menu", Json::Str(menu.into())));
    }
    // The Number Format combo shows the cell's format name (#1140).
    if matches!(cmd.shape, crate::sheet_ribbon::Shape::NumFmt) {
        fields.push(("value", Json::Str(app.active_numfmt_name().into())));
    }
    Json::obj(fields)
}

/// A dialog verb's reply (#1609): `dialog-read`'s JSON with the scroll of
/// each scrolling grid (`first_visible_row`) and filling multiline
/// (`first_visible_line`) of the top dialog, from the handles the window
/// keeps and the row height each was drawn with; the scroll lands at the
/// next frame, so settle with a `shot` before reading it.
fn dialog_json(app: &mut crate::Docxy) -> Json {
    let mut json = app.active_dialogs_mut().to_json();
    let Some(epoch) = app.active_dialogs().and_then(|s| s.top()).map(|d| d.epoch) else {
        return json;
    };
    let grids = app.dialog_grids.borrow();
    let Json::Obj(pairs) = &mut json else {
        return json;
    };
    let Some(Json::Arr(controls)) = pairs
        .iter_mut()
        .find(|(k, _)| k == "controls")
        .map(|(_, v)| v)
    else {
        return json;
    };
    for control in controls.iter_mut() {
        let name = control.get_str("name").unwrap_or("").to_string();
        let kind = control.get_str("kind").unwrap_or("").to_string();
        let Some(entry) = grids
            .iter()
            .find(|((e, n), _)| *e == epoch && **n == *name)
            .map(|(_, v)| v)
        else {
            continue;
        };
        // A filling multiline whose lines fit its box scrolls nothing and
        // reports no line (#1609 r5).
        let Some(first) = crate::dialog_host::first_visible(entry) else {
            continue;
        };
        let key = if kind == "grid" {
            "first_visible_row"
        } else {
            "first_visible_line"
        };
        if let Json::Obj(fields) = control {
            fields.push((key.into(), Json::Num(first as f64)));
        }
    }
    json
}

/// `last-url`: the URL, the page it opens (before `?`), and whether its
/// decoded body names this build's commit and leaves the host out (#1021).
fn last_url_json(url: Option<&str>) -> Json {
    let Some(url) = url else {
        return Json::obj(vec![
            ("url", Json::Null),
            ("page", Json::Null),
            ("has_commit", Json::Bool(false)),
            ("has_host", Json::Bool(false)),
        ]);
    };
    let (page, query) = url.split_once('?').unwrap_or((url, ""));
    let body = percent_decode(query.strip_prefix("body=").unwrap_or(query));
    // Whole rows by their label: a PR title may hold "host:" or a SHA.
    let commit = format!("commit:      {}", crate::about::info().commit);
    Json::obj(vec![
        ("url", Json::Str(url.into())),
        ("page", Json::Str(page.into())),
        ("has_commit", Json::Bool(body.lines().any(|l| l == commit))),
        (
            "has_host",
            Json::Bool(body.lines().any(|l| l.starts_with("host:"))),
        ),
    ])
}

/// Undo `%XX` escapes (a malformed one is kept as written).
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%')
            .then(|| s.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The spreadsheet ribbon as `ribbon-read` reports it: File, then every tab
/// the sheet strip offers with the groups `sheet_ribbon_body` draws for it.
fn sheet_ribbon_json(app: &crate::Docxy) -> Json {
    let kind = crate::Kind::Xlsx;
    let mut tabs = vec![file_tab_json(kind)];
    for (tab, name, key_tip) in crate::ribbon_tab_set(kind) {
        let Some(tab) = tab else { continue };
        let def = crate::sheet_ribbon::tab_def(*tab);
        let groups = def
            .groups
            .iter()
            .map(|g| {
                Json::obj(vec![
                    ("title", Json::Str(g.title.into())),
                    ("launcher", Json::Bool(g.launcher)),
                    (
                        "commands",
                        Json::Arr(
                            g.commands()
                                .into_iter()
                                .map(|c| {
                                    sheet_command_json(app, c, g.menu_owner(c).map(|m| m.button.id))
                                })
                                .collect(),
                        ),
                    ),
                    ("galleries", Json::Arr(Vec::new())),
                ])
            })
            .collect();
        tabs.push(Json::obj(vec![
            ("name", Json::Str((*name).into())),
            ("key_tip", Json::Str((*key_tip).into())),
            ("kind", Json::Str("ribbon".into())),
            ("groups", Json::Arr(groups)),
        ]));
    }
    // The Quick Access Toolbar names a sheet's steps (#1149).
    let mut json = ribbon_reply(tabs);
    set_live_qat(&mut json, app.qat_state());
    json
}

/// Find a command on the sheet ribbon tab `tab_name`, as drawn now.
fn resolve_sheet_command(
    app: &crate::Docxy,
    tab_name: &str,
    query: &str,
) -> Result<(crate::RibbonTab, &'static crate::sheet_ribbon::SheetCmd), String> {
    if tab_name == "File" {
        return Err("File is backstage; use the backstage verb".into());
    }
    let tab = ribbon_tab_by_name(crate::Kind::Xlsx, tab_name)?;
    let cmd = crate::sheet_ribbon::resolve_on(
        crate::sheet_ribbon::tab_def(tab),
        tab_name,
        query,
        |act| app.sheet_act_toggled(act),
    )?;
    Ok((tab, cmd))
}

/// Press sheet ribbon command `cmd` as a person would. A drop-down's button
/// opens its menu; an item of a menu opens the menu and clicks the item, both
/// through the entry points `menu-open` and `menu-click` use.
fn click_sheet_command(
    app: &mut crate::Docxy,
    tab: crate::RibbonTab,
    cmd: &'static crate::sheet_ribbon::SheetCmd,
    window: &mut Window,
    cx: &mut Context<crate::Docxy>,
) -> Result<(), String> {
    let def = crate::sheet_ribbon::tab_def(tab);
    let owner = def.menu_owner(cmd);
    let opens = owner
        .map(|m| m.button.id)
        .or_else(|| matches!(cmd.shape, crate::sheet_ribbon::Shape::Menu(_)).then_some(cmd.id));
    let Some(id) = opens else {
        app.run_sheet_act(cmd.act, window, cx);
        return Ok(());
    };
    open_ribbon_split_menu(app, id, window, cx)?;
    if let Some(m) = owner {
        let i = m
            .items
            .iter()
            .position(|c| c.id == cmd.id)
            .ok_or("the drop-down does not list its own item")?;
        app.menu_activate(&[i], window, cx)?;
    }
    Ok(())
}

/// `menu-open {"ribbon":[tab, group, label]}` on the sheet ribbon: the
/// drop-down button `label` in `group`.
fn sheet_menu_open(
    app: &mut crate::Docxy,
    tab: &str,
    group: &str,
    label: &str,
    window: &mut Window,
    cx: &mut Context<crate::Docxy>,
) -> Result<(), String> {
    let ribbon_tab = ribbon_tab_by_name(crate::Kind::Xlsx, tab)?;
    let def = crate::sheet_ribbon::tab_def(ribbon_tab);
    let g = def
        .groups
        .iter()
        .find(|g| g.title == group)
        .ok_or_else(|| format!("no group '{group}' on tab '{tab}'"))?;
    let cmd = g
        .commands()
        .into_iter()
        .find(|c| g.menu_owner(c).is_none() && c.label == label)
        .ok_or_else(|| format!("no command '{label}' in group '{group}'"))?;
    // A command whose menu is a `SheetMenu` (#707): Paste's arrow, Fill, Clear,
    // Find & Select.
    let sheet_menu = match (cmd.shape, cmd.act) {
        (crate::sheet_ribbon::Shape::Split { menu, .. }, _) => Some(menu),
        (_, crate::SheetAct::Menu(m)) => Some(m),
        _ => None,
    };
    if let Some(m) = sheet_menu {
        app.select_ribbon_tab(ribbon_tab, window, cx);
        let at = menu_point(app, window, None, |b| b.center());
        app.open_sheet_menu(m, at, cx);
        return Ok(());
    }
    let id = cmd.id;
    if g.dropdown(id).is_none() {
        return Err(format!("sheet command '{label}' opens no menu"));
    }
    app.select_ribbon_tab(ribbon_tab, window, cx);
    open_ribbon_split_menu(app, id, window, cx)
}

/// `ribbon-flyout`'s reply: whether a flyout is open, and whose; and, from
/// the last frame, whether the flyout drawn there lies inside the window's
/// width (the ribbon's edges), `null` before it is drawn.
fn flyout_json(app: &crate::Docxy) -> Json {
    let (open, group, overflow) = match app.ribbon_flyout.map(|f| f.target) {
        None => (false, Json::Null, false),
        Some(crate::FlyoutTarget::Overflow) => (true, Json::Null, true),
        Some(crate::FlyoutTarget::Group(t)) => (true, Json::Str(t.into()), false),
        Some(crate::FlyoutTarget::Gallery(_)) => (true, Json::Null, false),
    };
    let gallery = match app.ribbon_flyout.map(|f| f.target) {
        Some(crate::FlyoutTarget::Gallery(id)) => Json::Str(id.into()),
        _ => Json::Null,
    };
    let probes = app.probes.borrow();
    let inside = match (
        open.then(|| probes.get("ribbon-flyout")).flatten(),
        crate::ribbon_layout::body(&probes.last),
    ) {
        (Some(f), Some(body)) => {
            Json::Bool(f.origin.x >= body.origin.x - px(0.5) && f.right() <= body.right() + px(0.5))
        }
        _ => Json::Null,
    };
    Json::obj(vec![
        ("open", Json::Bool(open)),
        ("group", group),
        ("overflow", Json::Bool(overflow)),
        ("gallery", gallery),
        ("inside", inside),
    ])
}

/// The title of the group on the model ribbon's tab `tab` that holds
/// `command` (a label or id `ribbon-click` resolves), if any.
fn ribbon_group_of(app: &crate::Docxy, tab: &str, command: &str) -> Option<&'static str> {
    let def = ribbon_tab_def(app, tab).ok()?;
    def.groups.iter().find_map(|g| {
        let mut commands = Vec::new();
        for control in &g.items {
            control_commands(control, &mut commands);
        }
        resolve_commands(&commands, tab, command)
            .is_ok()
            .then_some(g.title)
    })
}

/// `ribbon-click` on a command of a collapsed group: the group's flyout opens
/// first, as a person's click on the collapsed button does, and the command is
/// clicked in it (#1020). A group drawn in place opens nothing.
fn open_flyout_of(app: &mut crate::Docxy, group: Option<&'static str>, window: &Window) {
    let Some(group) = group else { return };
    let now = app.ribbon_fit_now(window);
    if let Some(i) = now.titles.iter().position(|t| *t == group) {
        if now.fit.in_flyout(i) {
            app.open_ribbon_flyout(crate::FlyoutTarget::Group(now.titles[i]));
        }
    }
}

/// Give every group of every tab in a `ribbon-read` reply its `state` at the
/// window's width now (#1020): `full`, `icon-only` or `collapsed`. A tab
/// fits as it would if it were shown, under the active ribbon's policy
/// (#1608: a Project tab's states are `ribbon_fit_now`'s).
fn add_group_states(json: &mut Json, app: &crate::Docxy, window: &Window) {
    let tw = crate::ribbon_text_width(window);
    let width = crate::ribbon_width(window);
    let Json::Obj(fields) = json else { return };
    let Some((_, Json::Arr(tabs))) = fields.iter_mut().find(|(k, _)| k == "tabs") else {
        return;
    };
    for tab in tabs {
        let name = tab.get_str("name").unwrap_or_default().to_string();
        let specs: Vec<crate::ribbon_fit::Spec> = if app.active_is_sheet() {
            let Ok(t) = ribbon_tab_by_name(crate::Kind::Xlsx, &name) else {
                continue;
            };
            let def = crate::sheet_ribbon::tab_def(t);
            if crate::ribbon_tab_name(def.tab) != name {
                continue;
            }
            def.groups
                .iter()
                .map(|g| {
                    crate::ribbon_fit::sheet_spec(g, def.titles, &|a| app.sheet_act_toggled(a), &tw)
                })
                .collect()
        } else {
            let Ok(def) = ribbon_tab_def(app, &name) else {
                continue;
            };
            def.groups
                .iter()
                .map(|g| crate::ribbon_fit::model_spec(g, &tw))
                .collect()
        };
        let fit = crate::ribbon_fit::fit_with(&specs, width, app.ribbon_policy());
        let Json::Obj(tab) = tab else { continue };
        let Some((_, Json::Arr(groups))) = tab.iter_mut().find(|(k, _)| k == "groups") else {
            continue;
        };
        for (i, g) in groups.iter_mut().enumerate() {
            let (Json::Obj(g), Some(state)) = (g, fit.states.get(i)) else {
                continue;
            };
            g.push(("state".into(), Json::Str(state.name().into())));
        }
    }
}

/// Open split button or drop-down `id`'s menu where its arrow is drawn (the
/// pointer's anchor), else mid-window.
fn open_ribbon_split_menu(
    app: &mut crate::Docxy,
    id: &str,
    window: &mut Window,
    cx: &mut Context<crate::Docxy>,
) -> Result<(), String> {
    let anchor = crate::split_menu_anchor(&app.probes.borrow(), id);
    let at = anchor.unwrap_or_else(|| menu_point(app, window, None, |b| b.center()));
    app.open_split_menu(id, at, cx)
}

/// The live status-line items in the order the app draws them.
fn status_json(items: &[(&str, String)]) -> Json {
    Json::obj(vec![(
        "items",
        Json::Arr(
            items
                .iter()
                .map(|(id, text)| {
                    Json::obj(vec![
                        ("id", Json::Str((*id).into())),
                        ("text", Json::Str(text.clone())),
                    ])
                })
                .collect(),
        ),
    )])
}

/// Validate both main-story offsets before changing the editor's selection.
fn select_offsets(editor: &mut Editor, start: usize, end: usize) -> Result<(), String> {
    let flat = FlatDocument::new(&editor.doc);
    let limit = flat.main().len();
    let validate = |n| {
        flat.main().caret(n).ok_or_else(|| format!("offset {n} is not addressable in the main story (valid: 0..{}; final paragraph mark has no following caret)", limit.saturating_sub(1)))
    };
    let anchor = validate(start)?;
    let caret = validate(end)?;
    editor.clear_selection();
    editor.set_caret(anchor);
    editor.extend_selection(true);
    editor.set_caret(caret);
    Ok(())
}

/// Owned command data extracted from one ribbonspec control.
#[derive(Clone)]
struct RibbonCommand {
    id: String,
    label: String,
    tip_title: String,
    tip_body: String,
    key_tip: String,
    act: crate::Act,
    gallery: bool,
    /// The id of the split button or drop-down whose menu holds it.
    menu: Option<String>,
    /// Contributed by a UI plugin (#1532): `ribbon-read` says `"plugin": true`.
    plugin: bool,
    /// A gallery tile's section header and, for a palette tile, the palette's
    /// id and its marks (#1761).
    section: String,
    palette: Option<(String, usize)>,
}

impl RibbonCommand {
    fn from_cmd(cmd: &crate::rs::Cmd<crate::Act>) -> Self {
        Self {
            id: cmd.id.into(),
            label: cmd.label.into(),
            tip_title: cmd.tip.title.into(),
            tip_body: cmd.tip.body.into(),
            key_tip: cmd.key_tip.into(),
            act: cmd.act,
            gallery: false,
            menu: None,
            plugin: crate::plugin_ui::is_plugin(cmd.act),
            section: String::new(),
            palette: None,
        }
    }
    fn in_menu(cmd: &crate::rs::Cmd<crate::Act>, owner: &crate::rs::Cmd<crate::Act>) -> Self {
        Self {
            menu: Some(owner.id.into()),
            ..Self::from_cmd(cmd)
        }
    }
    fn json(
        &self,
        checked: &impl Fn(&RibbonCommand) -> bool,
        enabled: &impl Fn(crate::Act) -> bool,
    ) -> Json {
        let mut fields = vec![
            ("id", Json::Str(self.id.clone())),
            ("label", Json::Str(self.label.clone())),
            (
                "tip",
                Json::obj(vec![
                    ("title", Json::Str(self.tip_title.clone())),
                    ("body", Json::Str(self.tip_body.clone())),
                ]),
            ),
            ("key_tip", Json::Str(self.key_tip.clone())),
            ("checked", Json::Bool(checked(self))),
            // The predicate the button draws with (#397).
            ("enabled", Json::Bool(enabled(self.act))),
        ];
        if let Some(menu) = &self.menu {
            fields.push(("menu", Json::Str(menu.clone())));
        }
        if self.plugin {
            fields.push(("plugin", Json::Bool(true)));
        }
        if !self.section.is_empty() {
            fields.push(("section", Json::Str(self.section.clone())));
        }
        if let Some((id, marks)) = &self.palette {
            fields.push(("palette", Json::Str(id.clone())));
            fields.push(("marks", Json::Num(*marks as f64)));
        }
        Json::obj(fields)
    }
}

/// Flatten all command-bearing control shapes in visual order.
fn control_commands(control: &crate::Control<crate::Act>, out: &mut Vec<RibbonCommand>) {
    use crate::rs::{Cell, Control};
    match control {
        Control::Large(c) | Control::Toggle(c) => out.push(RibbonCommand::from_cmd(c)),
        Control::Column(cs) => out.extend(cs.iter().map(RibbonCommand::from_cmd)),
        Control::Split { primary, menu } => {
            out.push(RibbonCommand::from_cmd(primary));
            out.extend(menu.iter().map(|c| RibbonCommand::in_menu(c, primary)));
        }
        Control::Dropdown { cmd, items } => {
            out.push(RibbonCommand::from_cmd(cmd));
            out.extend(items.iter().map(|c| RibbonCommand::in_menu(c, cmd)));
        }
        Control::Gallery(g) => out.extend(g.items.iter().map(|item| RibbonCommand {
            id: format!("{}:{}", g.id, item.label),
            label: item.label.into(),
            tip_title: g.tip.title.into(),
            tip_body: g.tip.body.into(),
            key_tip: String::new(),
            act: item.act,
            gallery: true,
            menu: None,
            plugin: crate::plugin_ui::is_plugin(item.act),
            section: item.section.into(),
            palette: crate::plugin_ui::tile_palette(item.preview).map(|p| {
                let (w, h) = crate::plugin_ui::tile_body();
                (
                    p.id.clone(),
                    crate::plugin_ui::palette_tile_marks(&p, w, h).len(),
                )
            }),
        })),
        Control::Rows(rows) => {
            for cell in rows.iter().flatten() {
                match cell {
                    Cell::Btn(c) | Cell::Combo { cmd: c, .. } => {
                        out.push(RibbonCommand::from_cmd(c))
                    }
                }
            }
        }
        Control::Separator => {}
    }
}

/// Commands offered on one tab, used by click resolution.
fn tab_commands(tab: &crate::rs::Tab<crate::Act>) -> Vec<RibbonCommand> {
    let mut out = Vec::new();
    for group in &tab.groups {
        for control in &group.items {
            control_commands(control, &mut out);
        }
    }
    out
}

/// Groups and controls as the renderer presents one tab.
fn tab_json(
    tab: &crate::rs::Tab<crate::Act>,
    checked: &impl Fn(&RibbonCommand) -> bool,
    enabled: &impl Fn(crate::Act) -> bool,
) -> Json {
    let groups = tab
        .groups
        .iter()
        .map(|group| {
            let mut commands = Vec::new();
            let mut galleries = Vec::new();
            for control in &group.items {
                let first = commands.len();
                control_commands(control, &mut commands);
                if let crate::Control::Gallery(g) = control {
                    // A swatch gallery in place shows a window of its tiles,
                    // the checked one in it, and a More button (#1823).
                    let swatch = crate::plugin_ui::is_swatch_gallery(g);
                    let checked_at = commands[first..].iter().position(checked);
                    let window = if swatch {
                        crate::plugin_ui::in_place_window(g.items.len(), checked_at)
                    } else {
                        0..g.items.len()
                    };
                    let more = swatch && crate::plugin_ui::in_place_more(g.items.len());
                    galleries.push(Json::obj(vec![
                        ("id", Json::Str(g.id.into())),
                        ("key_tip", Json::Str(g.key_tip.into())),
                        ("shown", Json::Num(window.len() as f64)),
                        ("first_shown", Json::Num(window.start as f64)),
                        ("more", Json::Bool(more)),
                        (
                            "items",
                            Json::Arr(g.items.iter().map(|i| Json::Str(i.label.into())).collect()),
                        ),
                    ]));
                }
            }
            let mut obj = Json::obj(vec![
                ("title", Json::Str(group.title.into())),
                ("launcher", Json::Bool(group.launcher.is_some())),
                (
                    "commands",
                    Json::Arr(commands.iter().map(|c| c.json(checked, enabled)).collect()),
                ),
                ("galleries", Json::Arr(galleries)),
            ]);
            // A plugin launcher's tip and KeyTip, when it names them (#1669).
            if let (Some(_), Json::Obj(pairs)) = (group.launcher, &mut obj) {
                for (key, value) in [
                    ("launcher_tip", group.launcher_tip),
                    ("launcher_key_tip", group.launcher_key),
                ] {
                    if !value.is_empty() {
                        pairs.push((key.into(), Json::Str(value.into())));
                    }
                }
            }
            obj
        })
        .collect();
    Json::obj(vec![
        ("name", Json::Str(tab.name.into())),
        ("key_tip", Json::Str(tab.key_tip.into())),
        ("kind", Json::Str("ribbon".into())),
        ("groups", Json::Arr(groups)),
    ])
}

/// Pure ribbon snapshot for a tab kind and its table and Gantt contexts.
#[cfg(test)]
fn ribbon_json_for(
    kind: crate::Kind,
    in_table: bool,
    in_gantt: bool,
    in_hf: bool,
    checked: impl Fn(&RibbonCommand) -> bool,
) -> Json {
    ribbon_json_with(kind, in_table, in_gantt, in_hf, checked, crate::act_enabled)
}

/// [`ribbon_json_for`] with the enabled predicate the buttons draw with.
fn ribbon_json_with(
    kind: crate::Kind,
    in_table: bool,
    in_gantt: bool,
    in_hf: bool,
    checked: impl Fn(&RibbonCommand) -> bool,
    enabled: impl Fn(crate::Act) -> bool,
) -> Json {
    let ribbon = crate::ribbon_for(kind);
    let mut tabs = vec![file_tab_json(kind)];
    tabs.extend(ribbon.tabs.iter().map(|t| tab_json(t, &checked, &enabled)));
    if kind == crate::Kind::Docx && in_hf {
        tabs.push(tab_json(&crate::hf_tab::hf_tab(), &checked, &enabled));
    }
    if kind == crate::Kind::Docx && in_table {
        tabs.push(tab_json(
            &crate::table_tab::table_design_tab(),
            &checked,
            &enabled,
        ));
        tabs.push(tab_json(
            &crate::table_tab::table_layout_tab(),
            &checked,
            &enabled,
        ));
    }
    if kind == crate::Kind::Project && in_gantt {
        tabs.push(tab_json(&crate::gantt_format_tab(), &checked, &enabled));
    }
    ribbon_reply(tabs)
}

/// The File tab entry every ribbon reply starts with.
fn file_tab_json(kind: crate::Kind) -> Json {
    let (_, file_name, file_tip) = crate::ribbon_tab_set(kind)[0];
    Json::obj(vec![
        ("name", Json::Str(file_name.into())),
        ("key_tip", Json::Str(file_tip.into())),
        ("kind", Json::Str("backstage".into())),
        ("groups", Json::Arr(Vec::new())),
    ])
}

/// A ribbon reply: the tabs, their count and the Quick Access Toolbar as a
/// tab without live state shows it ([`set_live_qat`] gives the live one).
fn ribbon_reply(tabs: Vec<Json>) -> Json {
    let tab_count = tabs.len();
    Json::obj(vec![
        ("tabs", Json::Arr(tabs)),
        ("tab_count", Json::Num(tab_count as f64)),
        ("qat", qat_json(crate::QatState::Plain)),
    ])
}

/// The Quick Access Toolbar as drawn in `state`: a document's redo button
/// reads Redo or Repeat (#618), and its Undo reports its drop-down (#619).
fn qat_json(state: crate::QatState) -> Json {
    Json::Arr(
        crate::qat_entries(state)
            .into_iter()
            .map(|entry| {
                Json::obj(vec![
                    ("id", Json::Str(entry.id.into())),
                    ("label", Json::Str(entry.label.into())),
                    (
                        "tip",
                        Json::obj(vec![
                            ("title", Json::Str(entry.tip.into())),
                            ("body", Json::Str(String::new())),
                        ]),
                    ),
                    ("key_tip", Json::Str(String::new())),
                    ("checked", Json::Bool(false)),
                    ("enabled", Json::Bool(entry.enabled)),
                    ("menu", Json::Bool(entry.menu)),
                ])
            })
            .collect(),
    )
}

/// Replace a ribbon reply's Quick Access Toolbar with the one `state` draws.
fn set_live_qat(json: &mut Json, state: crate::QatState) {
    let Json::Obj(fields) = json else { return };
    if let Some((_, qat)) = fields.iter_mut().find(|(k, _)| k == "qat") {
        *qat = qat_json(state);
    }
}

/// Ribbon snapshot using the active tab and live checked states.
fn ribbon_json(app: &crate::Docxy) -> Json {
    let (kind, in_table) = (app.ribbon_kind(), app.caret_in_table());
    // An extension's ribbon (#1870): File, then its tabs.
    if let Some(r) = app.active_ext_ribbon() {
        let checked = |command: &RibbonCommand| app.act_active(command.act);
        let enabled = |act| app.act_enabled_now(act);
        let mut tabs = vec![file_tab_json(kind)];
        tabs.extend(r.tabs.iter().map(|t| tab_json(t, &checked, &enabled)));
        let mut json = ribbon_reply(tabs);
        set_live_qat(&mut json, app.qat_state());
        add_drawn_galleries(&mut json, &app.drawn_galleries.borrow());
        return json;
    }
    let mut json = ribbon_json_with(
        kind,
        in_table,
        app.project_gantt_showing(),
        app.hf_active(),
        |command| {
            if command.gallery && !matches!(command.act, crate::Act::Table(_)) {
                app.gallery_item_selected(command.act)
            } else {
                app.act_active(command.act)
            }
        },
        |act| app.act_enabled_now(act),
    );
    add_combo_values(&mut json, app);
    set_live_qat(&mut json, app.qat_state());
    add_drawn_galleries(&mut json, &app.drawn_galleries.borrow());
    json
}

/// What the last frame drew of each swatch gallery in place (#1823):
/// `drawn_first`, `drawn_shown` and `drawn_more` beside the model's window,
/// null for a gallery not drawn in place then (another tab, a collapsed group).
fn add_drawn_galleries(json: &mut Json, drawn: &crate::DrawnGalleries) {
    let Json::Obj(top) = json else { return };
    let Some((_, Json::Arr(tabs))) = top.iter_mut().find(|(k, _)| k == "tabs") else {
        return;
    };
    for tab in tabs {
        let Json::Obj(tab) = tab else { continue };
        let Some((_, Json::Arr(groups))) = tab.iter_mut().find(|(k, _)| k == "groups") else {
            continue;
        };
        for group in groups {
            let Json::Obj(group) = group else { continue };
            let Some((_, Json::Arr(gals))) = group.iter_mut().find(|(k, _)| k == "galleries")
            else {
                continue;
            };
            for gal in gals {
                let Json::Obj(gal) = gal else { continue };
                let id = gal.iter().find_map(|(k, v)| match (k.as_str(), v) {
                    ("id", Json::Str(id)) => Some(id.clone()),
                    _ => None,
                });
                let seen = id.and_then(|id| drawn.get(id.as_str()).cloned());
                let num = |n: usize| Json::Num(n as f64);
                gal.push((
                    "drawn_first".into(),
                    seen.as_ref().map_or(Json::Null, |(w, _)| num(w.start)),
                ));
                gal.push((
                    "drawn_shown".into(),
                    seen.as_ref().map_or(Json::Null, |(w, _)| num(w.len())),
                ));
                gal.push((
                    "drawn_more".into(),
                    seen.as_ref().map_or(Json::Null, |(_, m)| Json::Bool(*m)),
                ));
            }
        }
    }
}

/// Give the Header from Top / Footer from Bottom boxes the value they show
/// (inches, as drawn: `0.5"`).
fn add_combo_values(json: &mut Json, app: &crate::Docxy) {
    let Json::Obj(fields) = json else { return };
    let Some((_, Json::Arr(tabs))) = fields.iter_mut().find(|(k, _)| k == "tabs") else {
        return;
    };
    for tab in tabs {
        let Json::Obj(tab) = tab else { continue };
        let Some((_, Json::Arr(groups))) = tab.iter_mut().find(|(k, _)| k == "groups") else {
            continue;
        };
        for group in groups {
            let Json::Obj(group) = group else { continue };
            let Some((_, Json::Arr(commands))) = group.iter_mut().find(|(k, _)| k == "commands")
            else {
                continue;
            };
            for command in commands {
                let Json::Obj(command) = command else {
                    continue;
                };
                let id = command.iter().find_map(|(k, v)| match (k.as_str(), v) {
                    ("id", Json::Str(id)) => Some(id.clone()),
                    _ => None,
                });
                let Some(menu) = id.as_deref().and_then(crate::hf_tab::menu_of) else {
                    continue;
                };
                let is_header = match menu {
                    crate::hf_tab::HfMenu::HeaderFromTop => true,
                    crate::hf_tab::HfMenu::FooterFromBottom => false,
                    _ => continue,
                };
                let value = app
                    .tabs
                    .get(app.active)
                    .and_then(|t| crate::hf_tab::distance_text(t, is_header))
                    .map_or(Json::Null, Json::Str);
                command.push(("value".into(), value));
            }
        }
    }
}

/// The ribbon tab `name` names on the active tab: an extension's own
/// (#1870), else one of its kind's.
fn ribbon_tab_named(app: &crate::Docxy, name: &str) -> Result<crate::RibbonTab, String> {
    if app.active_ext_ribbon().is_some() {
        return app
            .ribbon_tab_names()
            .into_iter()
            .find_map(|(tab, label, _)| (label == name).then_some(tab).flatten())
            .ok_or_else(|| format!("'{name}' is not a ribbon tab of the extension"));
    }
    ribbon_tab_by_name(app.ribbon_kind(), name)
}

/// Resolve a currently valid tab name before a synthetic ribbon click.
fn ribbon_tab_by_name(kind: crate::Kind, name: &str) -> Result<crate::RibbonTab, String> {
    crate::ribbon_tab_set(kind)
        .iter()
        .find_map(|(tab, label, _)| (*label == name).then_some(*tab).flatten())
        .or_else(|| match name {
            crate::table_tab::DESIGN_TAB if kind == crate::Kind::Docx => {
                Some(crate::RibbonTab::TableDesign)
            }
            crate::table_tab::LAYOUT_TAB if kind == crate::Kind::Docx => {
                Some(crate::RibbonTab::TableLayout)
            }
            _ => None,
        })
        .or_else(|| {
            (kind == crate::Kind::Docx
                && name == crate::ribbon_tab_name(crate::RibbonTab::HeaderFooter))
            .then_some(crate::RibbonTab::HeaderFooter)
        })
        .or_else(|| {
            (kind == crate::Kind::Project
                && name == crate::ribbon_tab_name(crate::RibbonTab::GanttFormat))
            .then_some(crate::RibbonTab::GanttFormat)
        })
        .ok_or_else(|| format!("'{name}' is not a ribbon tab for the active document"))
}

/// Find a command on the actual active-kind ribbon definition.
fn resolve_ribbon_command(
    app: &crate::Docxy,
    tab_name: &str,
    query: &str,
) -> Result<crate::Act, String> {
    if tab_name == "File" {
        return Err("File is backstage; use the backstage verb".into());
    }
    let tab = ribbon_tab_def(app, tab_name)?;
    let commands = tab_commands(&tab);
    resolve_commands(&commands, tab_name, query)
}

/// A ribbon tab's definition as the active document shows it, contextual
/// tabs included only while they show.
fn ribbon_tab_def(
    app: &crate::Docxy,
    tab_name: &str,
) -> Result<crate::rs::Tab<crate::Act>, String> {
    let kind = app.ribbon_kind();
    // An extension's tab (#1870).
    if let Some(r) = app.active_ext_ribbon() {
        return r
            .tabs
            .iter()
            .find(|t| t.name == tab_name)
            .cloned()
            .ok_or_else(|| format!("'{tab_name}' is not a ribbon tab of the extension"));
    }
    ribbon_tab_by_name(kind, tab_name)?;
    let in_table = app.caret_in_table();
    let tab = if tab_name == crate::table_tab::DESIGN_TAB
        || tab_name == crate::table_tab::LAYOUT_TAB
    {
        if !in_table {
            return Err(format!("{tab_name} tab is not active outside a table"));
        }
        if tab_name == crate::table_tab::DESIGN_TAB {
            crate::table_tab::table_design_tab()
        } else {
            crate::table_tab::table_layout_tab()
        }
    } else if tab_name == crate::ribbon_tab_name(crate::RibbonTab::HeaderFooter) {
        if !app.hf_active() {
            return Err("Header & Footer tab is not active outside a header or footer".into());
        }
        crate::hf_tab::hf_tab()
    } else if tab_name == crate::ribbon_tab_name(crate::RibbonTab::GanttFormat) {
        if !app.project_gantt_showing() {
            return Err("Gantt Chart Format tab is not active without a Gantt view".into());
        }
        crate::gantt_format_tab()
    } else {
        crate::ribbon_for(kind)
            .tabs
            .into_iter()
            .find(|t| t.name == tab_name)
            .ok_or_else(|| format!("'{tab_name}' is not a ribbon tab for the active document"))?
    };
    Ok(tab)
}

/// The split button a `menu-open {"ribbon": [tab, group, label]}` names:
/// the id of its primary command, found by the primary's label as drawn.
fn split_primary(
    tab: &crate::rs::Tab<crate::Act>,
    group: &str,
    label: &str,
) -> Result<&'static str, String> {
    let g = tab
        .groups
        .iter()
        .find(|g| g.title == group)
        .ok_or_else(|| format!("no group '{group}' on tab '{}'", tab.name))?;
    for control in &g.items {
        match control {
            crate::Control::Split { primary: cmd, .. } | crate::Control::Dropdown { cmd, .. }
                if cmd.label == label =>
            {
                return Ok(cmd.id);
            }
            // A box that opens a menu (Mailings' record box, #628).
            crate::Control::Rows(rows) => {
                for cell in rows.iter().flatten() {
                    if let crate::rs::Cell::Combo { cmd, .. } = cell {
                        if cmd.label == label && crate::mailings_tab::menu_of(cmd.id).is_some() {
                            return Ok(cmd.id);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let mut commands = Vec::new();
    for control in &g.items {
        control_commands(control, &mut commands);
    }
    Err(if commands.iter().any(|c| c.label == label) {
        format!("'{label}' has no menu")
    } else {
        format!(
            "no command '{label}' in group '{group}' on tab '{}'",
            tab.name
        )
    })
}

/// Where `menu-open` opens a menu: on the target's own probe when the last
/// frame drew it (a cell's middle; a split button uses the pointer's own
/// `split_menu_anchor`), else the middle of the window. The menu keeps
/// itself inside the window.
fn menu_point(
    app: &crate::Docxy,
    window: &Window,
    probe: Option<&str>,
    at: impl Fn(gpui::Bounds<Pixels>) -> Point<Pixels>,
) -> Point<Pixels> {
    probe
        .and_then(|name| app.probes.borrow().get(name))
        .map(at)
        .unwrap_or_else(|| {
            let size = window.viewport_size();
            point(size.width / 2., size.height / 2.)
        })
}

/// `menu-open`: open the menu on `target` through the opener its pointer
/// gesture uses. An unknown target is refused by name, never mapped to
/// another menu.
fn menu_open(
    app: &mut crate::Docxy,
    target: &Json,
    window: &mut Window,
    cx: &mut Context<crate::Docxy>,
) -> Result<(), String> {
    match target {
        Json::Str(name) if name == "cell" => {
            if !app.active_is_sheet() {
                return Err("the cell menu opens on a sheet tab".into());
            }
            let at = menu_point(app, window, None, |b| b.center());
            app.open_cell_menu(at, cx);
            Ok(())
        }
        // Pick From Drop-down List (#665): Alt+Down's menu over the selected
        // cell, through the same opener.
        Json::Str(name) if name == "pick-list" => {
            if !app.active_is_sheet() {
                return Err("the pick list opens on a sheet tab".into());
            }
            app.open_pick_menu(cx)
        }
        // The Flash Fill Options button's menu (#666): there is one only
        // while the last fill stands.
        Json::Str(name) if name == "flash-fill" => app.open_flash_menu(cx),
        // The ribbon's own right-click menu (#590): the tab strip or the
        // body, through the same opener the pointer press calls.
        // The Gantt chart's own menu (#1532): a right-press beside the bars.
        Json::Str(name) if name == "chart" => {
            if !app.active_is_project() {
                return Err("the chart menu opens on a Project tab".into());
            }
            let at = menu_point(app, window, Some("project-body"), |b| b.center());
            app.open_chart_menu(at, cx);
            Ok(())
        }
        Json::Str(name) if name == "ribbon-bar" => {
            let at = menu_point(app, window, Some("ribbon-body"), |b| b.center());
            app.open_ribbon_bar_menu(at, cx);
            Ok(())
        }
        Json::Str(name) if name == "document" => {
            if app.active_is_project() {
                return Err(
                    r#"the document menu does not open on a Project tab; a task row's is {"row": uid}"#
                        .into(),
                );
            }
            // A right-click on a sheet's body opens the cell menu instead.
            if app.active_is_sheet() {
                return Err(
                    r#"the document menu does not open on a sheet tab; a cell's is {"cell": "D7"}"#
                        .into(),
                );
            }
            let at = menu_point(app, window, None, |b| b.center());
            app.open_document_menu(at, cx);
            Ok(())
        }
        Json::Obj(fields) if fields.len() == 1 => match fields[0].0.as_str() {
            // A right-click on that cell: outside the selection it selects
            // it, then the cell menu opens (#690, #691).
            "cell" => {
                if !app.active_is_sheet() {
                    return Err("the cell menu opens on a sheet tab".into());
                }
                let name = fields[0]
                    .1
                    .as_str()
                    .ok_or("'cell' must be a cell, e.g. D7")?;
                let (r, c) = parse_cell(name)?;
                let at = menu_point(app, window, None, |b| b.center());
                app.cell_right_click(r, c, at, window, cx);
                Ok(())
            }
            "row" => {
                let uid = match &fields[0].1 {
                    Json::Null => None,
                    other => Some(
                        other
                            .as_i64()
                            .ok_or("'row' must be a task uid, or null for the entry row")?,
                    ),
                };
                let Some(crate::Surface::Project(v)) = app.tabs.get(app.active).map(|t| &t.surface)
                else {
                    return Err("a row menu needs a Project tab".into());
                };
                let tasks = &v.ed.project().tasks;
                // The entry row below the last task: a right-click there
                // opens the same menu, for no task.
                let Some(uid) = uid else {
                    let probe = format!("project-cell:entry:{}", v.col);
                    let row = tasks.len();
                    let at = menu_point(app, window, Some(&probe), |b| b.center());
                    return app.open_row_menu(row, None, at, window, cx);
                };
                let row = tasks
                    .iter()
                    .position(|t| i64::from(t.uid) == uid)
                    .ok_or_else(|| format!("no task with uid {uid}"))?;
                if !v.ed.display_rows().contains(&row) {
                    return Err(format!(
                        "task {uid} is hidden under a collapsed summary or by the AutoFilter; there is no row to right-click"
                    ));
                }
                let probe = format!("project-cell:{}:{}", tasks[row].id, v.col);
                let at = menu_point(app, window, Some(&probe), |b| b.center());
                app.open_row_menu(row, None, at, window, cx)
            }
            // A right-click on a task's Gantt bar (#1207), by the task's
            // uid. It presses where the pointer would, so a bar out of the
            // chart's view is refused as one no pointer can press.
            "bar" => {
                let uid = fields[0].1.as_i64().ok_or("'bar' must be a task uid")?;
                let Some(crate::Surface::Project(v)) = app.tabs.get(app.active).map(|t| &t.surface)
                else {
                    return Err("a bar menu needs a Project tab".into());
                };
                let tasks = &v.ed.project().tasks;
                let row = tasks
                    .iter()
                    .position(|t| i64::from(t.uid) == uid)
                    .ok_or_else(|| format!("no task with uid {uid}"))?;
                if !v.ed.display_rows().contains(&row) {
                    return Err(format!(
                        "task {uid} is hidden under a collapsed summary or by the AutoFilter; there is no bar to right-click"
                    ));
                }
                let task = &tasks[row];
                if task.is_null || crate::gantt_bar(&v.ed, task, v.scale).is_none() {
                    return Err(format!("task uid {uid} has no bar"));
                }
                // The region names the task by ID; the target is by uid.
                let at = app
                    .region_bounds_live(Region::Bar(task.id), window)
                    .map_err(|e| format!("task uid {uid}: {e}"))?
                    .center();
                app.open_bar_menu(row, at, window, cx)
            }
            // A right-click on a heading of the Project's entry table
            // (#1208), by the heading's name. It presses where the pointer
            // would, so a heading scrolled out of the table's view is
            // refused as one no pointer can press.
            "column" => {
                let name = fields[0]
                    .1
                    .as_str()
                    .ok_or("'column' must be a column name")?;
                let col = project_column(name)?;
                if !matches!(
                    app.tabs.get(app.active).map(|t| &t.surface),
                    Some(crate::Surface::Project(_))
                ) {
                    return Err("a column menu needs a Project tab".into());
                }
                let at = app
                    .region_bounds_live(Region::ProjectHeading(col), window)?
                    .center();
                app.open_column_menu(col, at, window, cx)
            }
            // That heading's AutoFilter drop-down (#1533), as its arrow opens
            // it, whether or not the heading is scrolled into view: it opens
            // as a dialog (read it with `dialog-read`), as the sheet's filter
            // button's does.
            "filter" => {
                let name = fields[0]
                    .1
                    .as_str()
                    .ok_or("'filter' must be a column name")?;
                let col = project_column(name)?;
                if !matches!(
                    app.tabs.get(app.active).map(|t| &t.surface),
                    Some(crate::Surface::Project(_))
                ) {
                    return Err("a filter menu needs a Project tab".into());
                }
                app.open_project_filter(col, window, cx)
            }
            "ribbon" => {
                let path: Vec<&str> = fields[0]
                    .1
                    .as_array()
                    .map(|a| a.iter().filter_map(Json::as_str).collect())
                    .unwrap_or_default();
                let [tab, group, label] = path.as_slice() else {
                    return Err("'ribbon' must be [tab, group, command]".into());
                };
                if ribbon_surface(app)? == RibbonSurface::Sheet {
                    return sheet_menu_open(app, tab, group, label, window, cx);
                }
                let def = ribbon_tab_def(app, tab)?;
                let id = split_primary(&def, group, label)?;
                app.select_ribbon_tab(ribbon_tab_named(app, tab)?, window, cx);
                // Where the pointer's press on the arrow opens it too.
                open_ribbon_split_menu(app, id, window, cx)
            }
            "grid" => {
                let name = fields[0].1.as_str().unwrap_or_default();
                let kind = crate::menu::GridMenu::from_name(name).ok_or_else(|| {
                    format!(
                        "no grid menu '{name}' (fill-options, paste-options, fill-drop, border-drop)"
                    )
                })?;
                sheet(app)?;
                let at = menu_point(app, window, None, |b| b.center());
                app.open_grid_menu(kind, at, cx)
            }
            // The Quick Access Toolbar Undo arrow (#619), and a sheet's Redo
            // arrow (#1149).
            "qat" => {
                let id = fields[0].1.as_str().unwrap_or_default();
                if !matches!(id, crate::menu::QAT_UNDO_ID | crate::menu::QAT_REDO_ID) {
                    return Err(format!(
                        "'qat' names a Quick Access Toolbar split button: \"{}\" or (on a sheet) \"{}\"",
                        crate::menu::QAT_UNDO_ID,
                        crate::menu::QAT_REDO_ID
                    ));
                }
                let anchor = crate::qat_arrow_anchor(&app.probes.borrow(), id);
                let at = anchor.unwrap_or_else(|| menu_point(app, window, None, |b| b.center()));
                if id == crate::menu::QAT_REDO_ID {
                    app.open_redo_menu(at, cx)
                } else {
                    app.open_undo_menu(at, cx)
                }
            }
            other => Err(format!(
                "no menu target '{other}' (document, cell, pick-list, flash-fill, ribbon-bar, row, bar, column, filter, ribbon, grid and qat)"
            )),
        },
        _ => Err(r#"'target' must be "document" or one key such as {"row": uid}"#.into()),
    }
}

/// Refuse a menu verb while the window draws no menu: the backstage covers
/// the tab, and the more-tabs list hides an open menu.
fn refuse_under_cover(app: &crate::Docxy) -> Result<(), String> {
    cover_refusal(app.backstage, app.tab_more_open)
}

fn cover_refusal(backstage: bool, tab_more_open: bool) -> Result<(), String> {
    if backstage {
        return Err("File (backstage) is open; no menu shows".into());
    }
    if tab_more_open {
        return Err("the more-tabs list is open; no menu shows".into());
    }
    Ok(())
}

/// The `inspect` verb's reading: `{comments:{found,count}, revisions:…,
/// hidden:{found,count,unremovable}, properties:{found}}`. Hidden's `count`
/// includes the `unremovable` runs left in raw XML.
fn inspection_json(found: &crate::inspector::Inspection) -> Json {
    Json::obj(
        crate::inspector::InspectCategory::ALL
            .into_iter()
            .map(|category| {
                let mut fields = vec![("found", Json::Bool(found.found(category)))];
                if let Some(n) = found.count(category) {
                    fields.push(("count", Json::Num(n as f64)));
                }
                if category == crate::inspector::InspectCategory::Hidden {
                    let n = found.hidden_unremovable;
                    fields.push(("unremovable", Json::Num(n as f64)));
                }
                (category.key(), Json::obj(fields))
            })
            .collect(),
    )
}

/// `account`'s reply: whether the Account page is open and what it shows.
/// `badge` is whether the "Manual build" badge was drawn in the last frame (its
/// own probe), not a copy of `manual`.
fn account_json(app: &crate::Docxy) -> Json {
    let info = crate::about::info();
    let open = app.backstage && app.bs_account;
    Json::obj(vec![
        ("open", Json::Bool(open)),
        ("line", Json::Str(info.short_line())),
        ("manual", Json::Bool(info.manual())),
        (
            "badge",
            Json::Bool(open && app.probes.borrow().get("account-manual-badge").is_some()),
        ),
    ])
}

/// Whether `verb` queues pointer input that gpui hit-tests against the
/// rendered frame (#1121), so the pump draws the window before it runs: the
/// point aimed at and the hitboxes it lands on then both come from the
/// current state. gpui draws a dirty window before a key-down but never
/// before a mouse event, so without this a pointer verb after a verb that
/// changed the view hit-tested whichever frame the platform's tick last drew.
/// `fill-handle-into` aims the next `pointer-click`, so it reads the same
/// fresh frame (FIX r5 of #1149).
fn hit_tests_rendered_frame(verb: &str) -> bool {
    matches!(
        verb,
        "pointer-click" | "pointer-drag" | "pointer-move" | "pointer-wheel" | "fill-handle-into"
    )
}

/// Whether `verb` stands for a press outside an open menu, which closes it
/// (#397). Reads leave it open, `key` and `type` reach the menu's own key
/// gate, the `menu-*` verbs act on it, and a control-pipe verb closes it
/// when it changes the plan or the focus (`dispatch_project`).
fn closes_menu(verb: &str, args: &Json) -> bool {
    // Reading the backstage is a read; opening or closing it is a press.
    if verb == "backstage" {
        return args.get_str("action") != Some("read");
    }
    // Reading the Account page is a read; the rest press it (#1023).
    if verb == "account" {
        return args.get_str("action") != Some("read");
    }
    // Inspecting is a read; a Remove All is a press (#627).
    if verb == "inspect" {
        return args.get_str("remove").is_some();
    }
    // Showing another ribbon tab is a press on its tab; reading is not.
    if verb == "ribbon-layout" {
        return args.get("tab").is_some();
    }
    // Reading the Office Clipboard is a read; its buttons are presses.
    if verb == "office-clipboard" {
        return args.get_str("action").is_some_and(|a| a != "read");
    }
    matches!(
        verb,
        "click-cell"
            | "drag"
            | "border-drag"
            | "fill-drag"
            | "save-as"
            | "new-from-template"
            | "convert"
            | "mail-attach"
            | "hf-insert-picture"
            | "select-chart"
            | "focus-field"
            | "ribbon-click"
            | "title-tab"
            | "close-tab"
            | "close-window"
            | "window-new"
            | "window-select"
            | "selection-set"
            | "doc-click"
            | "open"
            | "backstage-close"
            | "theme-set"
            | "ask-on-close"
            | "autorecover"
            | "keep-drafts"
            | "agent-control"
            | "user-name"
            | "autocorrect"
            | "trusted-clear"
            | "open-draft"
            | "recent-open"
            | "dialog-set"
            | "dialog-select"
            | "dialog-tab"
            | "dialog-click"
            | "enable-editing"
            | "edit-anyway"
            | "help-open"
    )
}

/// `help-read`: the active Help tab's page, history, search and contents
/// ([`crate::help_view::HelpView::read_json`]), else `{"open":false}`.
fn help_read_json(app: &crate::Docxy) -> Json {
    match app.active_help() {
        Some(v) => {
            let mut j = v.read_json(crate::help_view::host::top_block(&v.scroll));
            if let Json::Obj(pairs) = &mut j {
                let y = -f32::from(v.scroll.offset().y);
                pairs.push(("scroll_y".into(), Json::Num(f64::from(y.round()))));
            }
            j
        }
        None => Json::obj(vec![("open", Json::Bool(false))]),
    }
}

/// `help-open`: one of `{"page", "anchor"?}`, `{"command", "area"?}`,
/// `{"dialog", "area"?}` or none (the manual's root), in the manual of
/// `"editor"` (`word`, `excel`, `project`), else of the active tab's kind
/// (a Help tab's own); `area` defaults to the ribbon tab shown. Refused
/// under a dialog, without a manual for the editor, and for a page the
/// manual lacks.
fn help_open(
    app: &mut crate::Docxy,
    args: &Json,
    window: &mut Window,
    cx: &mut Context<crate::Docxy>,
) -> Result<(), String> {
    use crate::help_manual::Editor;
    use crate::help_tab::HelpAsk;
    use crate::help_view::Loc;
    app.refuse_under_dialog()?;
    let editor = match args.get("editor") {
        Some(e) => {
            let name = e
                .as_str()
                .ok_or("'editor' must be word, excel or project")?;
            Editor::from_name(name).ok_or_else(|| {
                format!("'{name}' has no manual: the editors are word, excel and project")
            })?
        }
        None => match app.active_help() {
            Some(v) => v.editor(),
            None => crate::help_view::host::editor_for(app.tabs.get(app.active).map(|t| t.kind)),
        },
    };
    let bundle = app
        .help_bundle(editor)
        .ok_or_else(|| format!("no help manual is installed for {}", editor.name()))?;
    let given: Vec<&str> = ["page", "command", "dialog"]
        .into_iter()
        .filter(|k| args.get(k).is_some())
        .collect();
    if given.len() > 1 {
        return Err(format!(
            "help-open takes one of page, command or dialog, not {}",
            given.join(" and ")
        ));
    }
    let text = |key: &str| -> Result<Option<String>, String> {
        args.get(key)
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| format!("'{key}' must be a string"))
            })
            .transpose()
    };
    let area = match text("area")? {
        Some(a) => a,
        None => app.ribbon_tab_label(app.ribbon_tab).to_string(),
    };
    let (at, via) = if let Some(page) = text("page")? {
        if bundle.manual.page(&page).is_none() {
            return Err(format!("the {} manual has no page '{page}'", editor.name()));
        }
        let anchor = text("anchor")?;
        (Loc { page, anchor }, None)
    } else {
        let id = match (text("command")?, text("dialog")?) {
            (Some(c), _) => Some(c),
            (None, Some(d)) => Some(format!("dialog:{d}")),
            (None, None) => None,
        };
        let ask = HelpAsk {
            editor,
            area: id.as_ref().map(|_| area),
            id,
        };
        let t = ask
            .resolve(&bundle.manual)
            .ok_or_else(|| format!("the {} manual has no page", editor.name()))?;
        (Loc::page(&t.page), Some(t.via))
    };
    app.open_help_at(bundle, at, via, window, cx);
    Ok(())
}

/// `menu-click`'s `{label}` or `{path}`, as the labels to walk.
fn menu_path(args: &Json) -> Result<Vec<&str>, String> {
    match (args.get("label"), args.get("path")) {
        (Some(label), None) => Ok(vec![label.as_str().ok_or("'label' must be a string")?]),
        (None, Some(path)) => path
            .as_array()
            .ok_or("'path' must be an array of labels")?
            .iter()
            .map(|l| {
                l.as_str()
                    .ok_or_else(|| "'path' must be an array of labels".to_string())
            })
            .collect(),
        _ => Err("menu-click takes 'label', 'path' or 'index'".into()),
    }
}

/// Resolve by id first, then by label, then by screentip title, each tier
/// tried only when the one before matched nothing and used only when unique.
/// The screentip tier lets instructions that name an icon-only command by its
/// screentip ("Indent Task") find it, as they would in Microsoft Project.
fn resolve_commands(
    commands: &[RibbonCommand],
    tab_name: &str,
    query: &str,
) -> Result<crate::Act, String> {
    let tiers: [fn(&RibbonCommand) -> &str; 3] = [|c| &c.id, |c| &c.label, |c| &c.tip_title];
    let matches: Vec<_> = tiers
        .iter()
        .map(|field| {
            commands
                .iter()
                .filter(|c| field(c) == query)
                .collect::<Vec<_>>()
        })
        .find(|m| !m.is_empty())
        .unwrap_or_default();
    match matches.as_slice() {
        [only] => Ok(only.act),
        [] => Err(format!("command '{query}' is not on tab '{tab_name}'")),
        many => Err(format!(
            "command '{query}' is ambiguous on tab '{tab_name}': {}",
            many.iter()
                .map(|c| c.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// What the active tab's paste would take besides the clipboard's text and
/// RTF: the document's rich clip while a document paste would take it
/// (`doc_clip_ours`: the clipboard still holds its text, and is not an RTF
/// with no text, #1074), or the sheet's grid clip while the clipboard still
/// holds its text (`clip_still_ours`) and copy mode is on
/// (`GridClip::live`); otherwise `none`, and a paste takes the RTF (a
/// document's) or `text` (or, over a spent grid clip's own text, nothing).
/// In a sheet, `none` also covers another app's HTML table, else its RTF
/// table, which a paste takes before `text` (#1248), an HTML-only copy
/// included.
/// `rich` is whether the clipboard holds an RTF.
fn clipboard_app_json(
    surface: Option<&crate::Surface>,
    doc: Option<&crate::DocClip>,
    grid: Option<&crate::GridClip>,
    now: &crate::ClipRead,
    rich: bool,
) -> Json {
    match surface {
        Some(crate::Surface::Doc(_)) => {
            if let Some(clip) = doc.filter(|c| crate::doc_clip_ours(c, now, rich)) {
                return Json::obj(vec![
                    ("kind", Json::Str("doc".into())),
                    ("text", Json::Str(clip.text.clone())),
                ]);
            }
        }
        Some(crate::Surface::Sheet(_)) => {
            if let Some(clip) = grid.filter(|c| c.live(now)) {
                return Json::obj(vec![
                    ("kind", Json::Str("grid".into())),
                    ("text", Json::Str(clip.text.clone())),
                    ("rows", Json::Num(clip.block.cells.len() as f64)),
                    (
                        "cols",
                        Json::Num(clip.block.cells.first().map_or(0, Vec::len) as f64),
                    ),
                ]);
            }
        }
        _ => {}
    }
    Json::obj(vec![("kind", Json::Str("none".into()))])
}

/// The `clipboard` reply: the clipboard's text (the harness's private one),
/// its RTF and the text of the RTF's bold runs (#1074), its HTML table and
/// the texts of that table's bold cells (#1248), and what the active tab's
/// paste would use.
fn clipboard_json(app: &crate::Docxy, cx: &App) -> Json {
    let now = app.clipboard_read(cx);
    let rtf = app.clipboard_read_rtf();
    let html = app.clipboard_read_html();
    let surface = app.tabs.get(app.active).map(|t| &t.surface);
    // A grid clip whose workbook was edited since is over (#664).
    let used = clipboard_app_json(
        surface,
        app.clip.as_ref(),
        app.grid_clip_current(),
        &now,
        // An RTF, or an HTML with no text beside it, is another app's copy
        // (`doc_paste_from`, #1950).
        rtf.is_some() || (now.text().is_none() && html.is_some()),
    );
    let bold = rtf
        .as_deref()
        .and_then(|rtf| docxcore::editor::Clip::from_rtf(rtf, now.text()))
        .map(|clip| rtf_bold_text(&clip));
    Json::obj(vec![
        ("text", str_or_null(now.text().map(str::to_string))),
        (
            "rtf",
            str_or_null(rtf.map(|r| String::from_utf8_lossy(&r).into_owned())),
        ),
        ("rtf_bold", str_or_null(bold)),
        (
            "image_bytes",
            app.clipboard
                .read_item(app.harness, || cx.read_from_clipboard())
                .1
                .map_or(Json::Null, |b| Json::Num(b.len() as f64)),
        ),
        ("html", str_or_null(html.clone())),
        ("html_bold", str_or_null(html.map(|h| html_bold_text(&h)))),
        ("app", used),
    ])
}

/// The texts of an HTML table's bold cells (a `<td>` or `<th>` whose style
/// says `font-weight` 700 or bold), in order, one per line: what the table
/// pastes as bold (#1248).
fn html_bold_text(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(i) = lower[at..].find("<t").map(|n| at + n) {
        let Some(open_end) = lower[i..].find('>').map(|n| i + n) else {
            break;
        };
        at = open_end + 1;
        let tag = lower[i..open_end].replace(' ', "");
        let cell = tag.starts_with("<td") || tag.starts_with("<th");
        if cell && (tag.contains("font-weight:700") || tag.contains("font-weight:bold")) {
            let close = lower[at..].find("</t").map_or(lower.len(), |n| at + n);
            let table = format!("<table><tr><td>{}</td></tr></table>", &html[at..close]);
            if let Some(rows) = gridcore::clip_html::parse_html_table(&table) {
                out.push(rows[0][0].clone());
            }
        }
    }
    out.join("\n")
}

/// The text of `clip`'s bold runs, in order, each paragraph's on a line of
/// its own: what an RTF on the clipboard pastes as bold.
fn rtf_bold_text(clip: &docxcore::editor::Clip) -> String {
    clip.paras
        .iter()
        .map(|p| {
            p.iter()
                .filter_map(|i| match i {
                    docxcore::model::Inline::Run(r) if r.props.bold => Some(r.text.as_str()),
                    _ => None,
                })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The active Project plan, or the refusal a Project input needs.
pub(crate) fn project(app: &crate::Docxy) -> Result<&crate::ProjectView, String> {
    match app.tabs.get(app.active).map(|t| &t.surface) {
        Some(crate::Surface::Project(v)) => Ok(v),
        _ => Err("the active tab is not a Project plan".into()),
    }
}

/// The active spreadsheet, or the refusal every cell verb needs.
pub(crate) fn sheet(app: &crate::Docxy) -> Result<&SheetView, String> {
    app.active_sheet()
        .ok_or_else(|| "the active tab is not a spreadsheet".to_string())
}

/// Whether a tab's status line says the load did not happen.
///
/// The loaders answer `loaded`, `loaded (markdown)` or `loaded — N sheets` when
/// they read the file, and `read error: …` / `load error: …` / `xlsx load
/// error: …` when they did not — and the failing branches hand back a real tab
/// either way (an empty document, or a placeholder surface). So "it starts with
/// `loaded`" is the whole test, and anything else is the app saying it did not
/// open the file, except Recover Text's `recovered text …` (#633), which is
/// the text it could read.
fn load_failed(status: &str) -> bool {
    !(status.starts_with("loaded") || status.starts_with("recovered text"))
}

/// Settings' Sheet editing options (#672), by their `session.json` keys.
fn sheet_editing_json(o: &gridcore::options::EditOptions) -> Json {
    use gridcore::options as k;
    Json::obj(vec![
        (k::KEY_FIXED_DECIMAL, Json::Bool(o.fixed_decimal)),
        (k::KEY_PLACES, Json::Num(f64::from(o.places))),
        (k::KEY_MOVE_AFTER_ENTER, Json::Bool(o.move_after_enter)),
        (
            k::KEY_MOVE_DIRECTION,
            Json::Str(o.enter_move.label().to_ascii_lowercase()),
        ),
        (k::KEY_EDIT_IN_CELL, Json::Bool(o.edit_in_cell)),
        (k::KEY_AUTOCOMPLETE, Json::Bool(o.autocomplete)),
        (k::KEY_FILL_HANDLE, Json::Bool(o.fill_handle)),
        (k::KEY_FLASH_FILL_AUTO, Json::Bool(o.flash_fill_auto)),
        (
            k::KEY_FORMULA_AUTOCOMPLETE,
            Json::Bool(o.formula_autocomplete),
        ),
    ])
}

/// The active tab's reason for not being the file that was asked for, if it is
/// not.
fn load_failure(app: &crate::Docxy) -> Option<String> {
    let t = app.tabs.get(app.active)?;
    // An encrypted PDF that asks for its password (#2256) opened as far as
    // it can without it: its prompt is the tab.
    if matches!(&t.surface, crate::Surface::Pdf(v) if v.lock.is_some()) {
        return None;
    }
    load_failed(&t.status).then(|| t.status.to_string())
}

/// Everything a cell verb's caller might assert on, in one reply: what is
/// selected, what is being edited, which chart owns the selection, which field
/// has the keyboard, and the previews the grid would be drawing.
///
/// One shape for every driving verb, so a test reads the same keys whichever
/// one it just sent. The sheet half is absent when the active tab is not a
/// spreadsheet (`type` and `key` reach the document surface too).
fn state(app: &crate::Docxy, window: &Window, cx: &App) -> Json {
    let mut out = vec![
        ("tab", Json::Num(app.active as f64)),
        ("tabs", Json::Num(app.tabs.len() as f64)),
        // The run's windows (#587): how many are open, and which one the
        // harness targets now (window-new selects the new window,
        // window-select switches). A single-window run reports 1 and its
        // own id.
        ("windows", Json::Num(windows::count(cx) as f64)),
        (
            "window",
            Json::Num(windows::selected(cx).unwrap_or(0) as f64),
        ),
        ("ask_on_close", Json::Bool(app.ask_on_close)),
        (
            "autorecover_minutes",
            Json::Num(f64::from(app.autorecover_minutes)),
        ),
        ("keep_drafts", Json::Bool(app.keep_drafts)),
        ("agent_control", Json::Bool(app.agent_control)),
        ("user_name", Json::Str(app.user_name.clone())),
        ("user_initials", Json::Str(app.user_initials.clone())),
        ("sheet_editing", sheet_editing_json(&app.edit_opts)),
        ("fx_expanded", Json::Bool(app.fx_expanded)),
        (
            "ribbon_tab",
            Json::Str(app.ribbon_tab_label(app.valid_ribbon_tab_now()).into()),
        ),
        (
            "title",
            Json::Str(
                app.tabs
                    .get(app.active)
                    .map(|t| t.title.to_string())
                    .unwrap_or_default(),
            ),
        ),
        (
            "dirty",
            Json::Bool(app.tabs.get(app.active).is_some_and(|t| t.dirty)),
        ),
        // `arm-task`'s ticks so far (#2195).
        ("harness_task_runs", Json::Num(app.harness_task_runs as f64)),
        // The live preview (#764) the last frame drew in place of the
        // document, or null: settle a frame (`shot window`) after a hover.
        ("preview", preview_json(app.drawn_preview.borrow().as_ref())),
        // The active tab's caption and open mode (#610).
        (
            "caption",
            Json::Str(
                app.tabs
                    .get(app.active)
                    .map(|t| t.caption())
                    .unwrap_or_default(),
            ),
        ),
        (
            "read_only",
            Json::Bool(app.tabs.get(app.active).is_some_and(|t| t.access.read_only)),
        ),
        (
            "protected",
            Json::Bool(app.tabs.get(app.active).is_some_and(|t| t.access.protected)),
        ),
        // A document Word marked as final, until Edit Anyway (#617).
        (
            "final",
            Json::Bool(
                app.tabs
                    .get(app.active)
                    .is_some_and(|t| t.access.marked_final),
            ),
        ),
        (
            "repaired",
            Json::Bool(app.tabs.get(app.active).is_some_and(|t| t.access.repaired)),
        ),
        // What the tab's status line says. Reported because a refusal a modal
        // dialog would otherwise have made is written here (that is what the
        // `harness.is_none()` gates leave behind), and because a document that
        // failed to load is still a tab with a title — the status is the only
        // place the failure shows.
        (
            "status",
            Json::Str(
                app.tabs
                    .get(app.active)
                    .map(|t| t.status.to_string())
                    .unwrap_or_default(),
            ),
        ),
        ("sheet_tab", Json::Bool(app.active_is_sheet())),
        // The status bar's Ready / Enter / Edit / Busy; null only on a placeholder.
        (
            "app_state",
            app.tabs
                .get(app.active)
                .and_then(|t| crate::tab_app_state(t, app.app_dialogs.is_open()))
                .map_or(Json::Null, |s| Json::Str(s.label().into())),
        ),
        // The open menu's target, or null; `menu-read` has its items.
        (
            "menu",
            app.menu.as_ref().map_or(Json::Null, |m| {
                Json::obj(vec![("target", m.target.to_json())])
            }),
        ),
        // The top dialog's id (the app's own, else the active tab's), or `none`;
        // `dialog-read` has the rest.
        (
            "dialog",
            Json::Str(app.active_dialogs().map_or("none", |d| d.top_id()).into()),
        ),
    ];
    if let Some(v) = app.active_sheet() {
        out.extend([
            ("sheet", Json::Str(v.sheet().name.clone())),
            ("sel", Json::Str(a1(v.sel))),
            ("anchor", Json::Str(a1(v.anchor))),
            ("range", Json::Str(a1_range(v.range()))),
            // Every area of the selection, the active one last (#670).
            (
                "areas",
                Json::Arr(
                    v.areas_all()
                        .into_iter()
                        .map(|a| Json::Str(a1_range(a)))
                        .collect(),
                ),
            ),
            ("editing", Json::Bool(v.editing.is_some())),
            ("edit", str_or_null(v.editing.clone())),
            // The active cell's data-validation list is open (#2230).
            ("dv_open", Json::Bool(app.sheet_dv_open)),
            // The row list's top item (the first scrolled row, counted past
            // the frozen ones and the hidden ones): a wheel over the grid, a
            // picture on it included (#2228), moves it.
            (
                "sheet_scroll",
                Json::Num(v.vlist.logical_scroll_top().item_ix as f64),
            ),
            // The text spills the last frame drew (#2240): each run from its
            // first to its last column, in sheet columns, row by row; null
            // when no text runs on. Settle a frame (`shot`) after a verb.
            (
                "spill",
                str_or_null({
                    let runs: Vec<String> = v
                        .spills
                        .borrow()
                        .iter()
                        .map(|&(r, lo, hi)| a1_range((r, lo, r, hi)))
                        .collect();
                    (!runs.is_empty()).then(|| runs.join(" "))
                }),
            ),
            // The active cell's row as the last frame laid it out, its height
            // to the whole px (#2240): a text gives its row a line's height,
            // spilling or not. Null for a frozen row (not in the row list)
            // or a row off screen.
            (
                "sel_row_px",
                if v.sel.0 < v.sheet().freeze.0 {
                    Json::Null
                } else {
                    v.vlist
                        .bounds_for_item(v.row_list_index(v.sel.0))
                        .map_or(Json::Null, |b| {
                            Json::Num(f32::from(b.size.height).round() as f64)
                        })
                },
            ),
            // Flash Fill's greyed preview (#666): the range it covers and the
            // values Enter would write, or null.
            (
                "flash_preview",
                v.live_preview().map_or(Json::Null, |p| {
                    let span = p.fill.span().unwrap_or_default();
                    Json::obj(vec![
                        (
                            "range",
                            Json::Str(a1_range((span.0, p.fill.col, span.1, p.fill.col))),
                        ),
                        (
                            "values",
                            Json::Arr(
                                p.fill
                                    .fills
                                    .iter()
                                    .map(|(_, t)| {
                                        Json::Str(t.strip_prefix('\'').unwrap_or(t).to_string())
                                    })
                                    .collect(),
                            ),
                        ),
                    ])
                }),
            ),
            // Formula AutoComplete's list (#686): its labels and highlighted
            // index, or null while none shows.
            (
                "completions",
                v.complete_view().map_or(Json::Null, |c| {
                    Json::obj(vec![
                        (
                            "items",
                            Json::Arr(
                                c.list
                                    .items
                                    .into_iter()
                                    .map(|i| Json::Str(i.label))
                                    .collect(),
                            ),
                        ),
                        ("sel", Json::Num(c.sel as f64)),
                    ])
                }),
            ),
            // The sheet comment editor New Comment opens, and its text.
            ("comment_edit", str_or_null(app.sheet_comment_edit.clone())),
            // The cell the comment editor writes to — its anchor — as an A1
            // name (null while the bar is closed).
            (
                "comment_cell",
                str_or_null(app.sheet_comment_cell.map(|(_, r, c)| a1((r, c)))),
            ),
            // The comment text on the selected cell, if it has one.
            ("comment", str_or_null(app.selected_comment())),
        ]);
        // The option buttons a fill or a paste leaves (#668, #669), and
        // the Office Clipboard's count.
        out.extend([
            (
                "fill_options",
                str_or_null(app.fill_options_live().map(|o| o.kind.label().to_string())),
            ),
            (
                "paste_options",
                str_or_null(app.paste_options_live().map(|o| o.item.label().to_string())),
            ),
            (
                "office_clipboard",
                Json::Num(app.office_clip.items.len() as f64),
            ),
        ]);
    }
    let ov = app.grid_overlay();
    out.extend([
        ("chart_sel", num_or_null(app.chart_sel)),
        // The selected floating picture (#2228), by its index on the sheet.
        ("picture_sel", num_or_null(app.picture_sel)),
        ("panel_chart", num_or_null(app.panel_chart_shown())),
        ("charts", Json::Num(app.chart_count() as f64)),
        (
            "field",
            str_or_null(app.range_edit.as_ref().map(|f| field_name(f.target))),
        ),
        (
            "field_text",
            str_or_null(app.range_edit.as_ref().map(|f| f.buf.clone())),
        ),
        // The two the auto-fill regression is about: whether a sweep armed the
        // fill handle, and the box it would write.
        ("filling", Json::Bool(app.sheet_fill.is_some())),
        ("fill_preview", str_or_null(ov.fill_preview.map(a1_range))),
        ("dragging", Json::Bool(app.sheet_dragging)),
        // Point mode: the grid is picking cells into a field, which is what
        // makes the selection border dashed rather than solid.
        ("picking", Json::Bool(ov.picking)),
        ("range_preview", str_or_null(ov.range_preview.map(a1_range))),
        ("sel_hidden", Json::Bool(ov.sel_hidden)),
        // The find bar's two fields (Ctrl+F; Down moves to Replace).
        ("find_open", Json::Bool(app.find_open)),
        ("find_query", Json::Str(app.find_query.clone())),
        ("replace_text", Json::Str(app.replace_text.clone())),
        // Format Cells is the active tab's top dialog (#1161, #1165).
        (
            "format_cells_open",
            Json::Bool(
                app.active_dialogs()
                    .and_then(|s| s.top())
                    .is_some_and(|d| d.id == crate::dialog::catalog::FORMAT_CELLS),
            ),
        ),
        // The Alt / F10 access-key overlay, at either level.
        ("keytips_up", Json::Bool(app.keytips != crate::KeyTip::Off)),
        // The input handler's marked text (#1072), typed nowhere yet.
        (
            "ime_marked",
            str_or_null(app.ime.marked().map(str::to_string)),
        ),
        // The WM_CHAR characters typed, withheld and waiting keys still owe
        // (#1139, #1277).
        ("wm_char_owed", Json::Num(app.ime.owed() as f64)),
    ]);
    let mut out: Vec<_> = out.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    if active_doc(app).is_ok() {
        if let Ok(Json::Obj(fields)) = live_doc_state(app, window) {
            out.extend(fields);
        }
    }
    if let Some(crate::Surface::Project(v)) = app.tabs.get(app.active).map(|t| &t.surface) {
        let body_h = app
            .probes
            .borrow()
            .get("project-body")
            .map(|b| f32::from(b.size.height));
        out.extend(crate::project_state(v, body_h));
    }
    Json::Obj(out)
}

/// The selected window's state, falling back to this window's: the shared
/// tail of `state_for_selection`, `state_for_reply` and `window-select`.
fn selected_state(app: &crate::Docxy, window: &Window, cx: &mut App) -> Json {
    match windows::selected_view(cx) {
        Some(view) => view
            .read_with(cx, |this: &crate::Docxy, cx| state(this, window, cx))
            .unwrap_or_else(|_| state(app, window, cx)),
        None => state(app, window, cx),
    }
}

/// The state for a verb whose act may MOVE THE SELECTION (New Window from
/// the ribbon or Shift+F11, window-new): the reply describes the selected
/// window — the new one — whenever the selection left the dispatch window.
fn state_for_selection(app: &crate::Docxy, window: &Window, cx: &mut App) -> Json {
    if windows::selected(cx) == Some(app.win_id) {
        return state(app, window, cx);
    }
    selected_state(app, window, cx)
}

/// The state a verb's reply describes: this window's while it is still
/// registered; once a close removed it (a non-last `close-window`, or the
/// last answer to its close prompts), the surviving selected window's
/// (#587 r2 m7) — the closed view has no tabs left to describe.
fn state_for_reply(app: &crate::Docxy, window: &Window, cx: &mut App) -> Json {
    if windows::is_registered(cx, app.win_id) {
        return state(app, window, cx);
    }
    selected_state(app, window, cx)
}

/// The kind a tab is, as `tab-list` names it: the Backstage › New cards'.
fn kind_name(kind: crate::Kind) -> &'static str {
    match kind {
        crate::Kind::Docx => "docx",
        crate::Kind::Xlsx => "xlsx",
        crate::Kind::Project => "project",
        crate::Kind::Look => "mail",
        crate::Kind::Help => "help",
        crate::Kind::Pdf => "pdf",
        // A further extension kind (#2253): its id.
        crate::Kind::Ext(id) => id.as_str(),
    }
}

/// `recent-files`'s reply (#1194): each file newest first, with its name,
/// the kind of tab it opens as, and whether it still exists; and the
/// message the Recent list shows under its heading, or null.
fn recent_files_json(files: &[std::path::PathBuf], message: Option<&str>) -> Json {
    let files = files
        .iter()
        .enumerate()
        .map(|(i, p)| {
            Json::obj(vec![
                ("index", Json::Num(i as f64)),
                ("path", Json::Str(p.to_string_lossy().into_owned())),
                ("name", Json::Str(crate::file_name(p))),
                ("kind", Json::Str(kind_name(crate::path_kind(p)).into())),
                ("exists", Json::Bool(p.exists())),
            ])
        })
        .collect();
    Json::obj(vec![
        ("files", Json::Arr(files)),
        ("message", str_or_null(message.map(str::to_owned))),
    ])
}

/// An accent as `#rrggbb`.
fn hex(c: u32) -> String {
    format!("#{c:06x}")
}

/// `tab-list`: every open tab, in strip order, and which one is active.
fn tab_list(
    tabs: &[crate::DocTab],
    active: usize,
    os_title: Option<&str>,
    title_label: &str,
    accent: u32,
    drawn_accent: u32,
) -> Json {
    let count = tabs.len();
    let window_title = crate::doc_name::window_title(tabs.get(active).map(|t| t.title.as_ref()));
    let tabs = tabs
        .iter()
        .enumerate()
        .map(|(i, t)| {
            Json::obj(vec![
                ("index", Json::Num(i as f64)),
                ("title", Json::Str(t.title.to_string())),
                ("kind", Json::Str(kind_name(t.kind).into())),
                (
                    "path",
                    str_or_null(t.path.as_ref().map(|p| p.to_string_lossy().into_owned())),
                ),
                ("dirty", Json::Bool(t.dirty)),
                ("imported", Json::Bool(crate::is_imported(t))),
                ("caption", Json::Str(t.caption())),
                ("read_only", Json::Bool(t.access.read_only)),
                ("protected", Json::Bool(t.access.protected)),
                ("final", Json::Bool(t.access.marked_final)),
                ("repaired", Json::Bool(t.access.repaired)),
            ])
        })
        .collect();
    Json::obj(vec![
        ("active", Json::Num(active as f64)),
        // How many tabs the strip holds (#1855: a case can see that F1
        // reused the Help tab rather than opening another).
        ("count", Json::Num(count as f64)),
        ("window_title", Json::Str(window_title)),
        // The title bar's one-word type label and the selected tab's accent
        // (#1473). `accent` is computed from the tab; `drawn_accent` is what
        // the last render set, so a render that stops following the tab shows.
        ("title_label", Json::Str(title_label.into())),
        ("accent", Json::Str(hex(accent))),
        ("drawn_accent", Json::Str(hex(drawn_accent))),
        // `last_window_title`, the cache render updates beside its
        // `set_window_title` call: not recomputed from the tabs, so it catches
        // a render that stops updating the title (#1143), though not a dropped
        // `set_window_title` call alone.
        ("os_title", str_or_null(os_title.map(str::to_owned))),
        ("tabs", Json::Arr(tabs)),
    ])
}

/// The open dialogs (the app's own, else the active tab's), for a verb that
/// drives one.
fn open_dialogs(app: &mut crate::Docxy) -> Result<&mut crate::dialog::DialogStack, String> {
    Some(app.active_dialogs_mut())
        .filter(|d| d.is_open())
        .ok_or_else(|| crate::dialog::NONE_OPEN.into())
}

// ---- the verb table -------------------------------------------------------

/// Route one harness verb against the live app.
///
/// Every driving verb goes through the same entry point the pointer or the
/// keyboard would: `click-cell` is the cell's own click handler, `drag` is a
/// press plus one move per cell crossed plus the release, ordinary `key`/`type`
/// input uses [`crate::Docxy::on_key`], action-bound Tab variants use their
/// `tab_key`/`shift_tab_key` handlers, and `select-chart` is the press on a chart
/// card. `title-tab` invokes the same tab arrow/dropdown handler methods as the
/// title-bar elements. `window-size` and `window-zoom` are window setup verbs
/// that call GPUI's window APIs directly.
/// `selection-set` is setup: it uses the editor's caret API after validating
/// both offsets because the UI has no pointer-by-offset operation.
/// A verb that reached past those into the state they maintain could pass while
/// the handler under test was broken — the one way this harness could be worse
/// than nothing.
pub fn dispatch(
    app: &mut crate::Docxy,
    verb: &str,
    args: &Json,
    window: &mut Window,
    cx: &mut Context<crate::Docxy>,
) -> Result<Done, String> {
    let mut done = dispatch_verb(app, verb, args, window, cx)?;
    // The window's close went ahead (#630): its last question was answered
    // by this verb, or `close-window` found nothing to ask. The process ends
    // once this reply is out, as after `quit`.
    if app.quit_ready {
        done.quit = true;
    }
    Ok(done)
}

fn dispatch_verb(
    app: &mut crate::Docxy,
    verb: &str,
    args: &Json,
    window: &mut Window,
    cx: &mut Context<crate::Docxy>,
) -> Result<Done, String> {
    // A levelling pass asked for by an earlier verb runs before this one
    // reads or changes anything, so every reply sees a settled plan whether
    // or not a frame ran in between. The verb that asks for one replies
    // before it runs, with `app_state` "Busy".
    app.flush_project_passes(cx);
    // An extension's ribbon read before `ext::ribbon_changed` is read again
    // (#1870), so a verb never answers from a stale one without a frame.
    app.refresh_ext_ribbons(false, cx);
    // A converted tab restored from the session converts before a verb can
    // reach its placeholder (#633), as `select_tab` does for a person.
    if let Some(t) = app.tabs.get_mut(app.active) {
        crate::finish_pending_conversion(t);
    }
    // A verb that stands for a press outside an open menu closes it first,
    // as that press would (the backdrop closes it, then the press goes on).
    if closes_menu(verb, args) && app.close_menu() {
        cx.notify();
    }
    // An open ribbon flyout too (#1020), which a press outside it closes.
    if closes_menu(verb, args) && app.ribbon_flyout.take().is_some() {
        cx.notify();
    }
    match verb {
        "window-zoom" => {
            window.zoom_window();
            cx.notify();
            Done::ok(Json::obj(vec![(
                "maximized",
                Json::Bool(window.is_maximized()),
            )]))
        }
        "window-size" => {
            let w = arg_usize(args, "w")?;
            let h = arg_usize(args, "h")?;
            if !(300..=4096).contains(&w) || !(200..=4096).contains(&h) {
                return Err("window size must be 300..4096 by 200..4096 logical pixels".into());
            }
            window.resize(size(px(w as f32), px(h as f32)));
            cx.notify();
            Done::ok(Json::obj(vec![
                ("w", Json::Num(w as f64)),
                ("h", Json::Num(h as f64)),
            ]))
        }
        "title-bar" => {
            let probes = app.probes.borrow();
            let read = |name: &str| {
                probes
                    .get(name)
                    .ok_or_else(|| format!("{name} has not been laid out yet"))
            };
            let content = read("title-content")?;
            let strip = read("title-tabs")?;
            let drag = read("title-drag")?;
            // The root probe measures the actual inner box after Root's CSD
            // shadow and border. This oracle is independent of the renderer's
            // title-width arithmetic.
            let root = read("suite-root")?;
            let caption_w = if cfg!(any(target_os = "macos", target_family = "wasm")) {
                0.0
            } else {
                3.0 * f32::from(gpui_component::TITLE_BAR_HEIGHT)
            };
            let caption_left = f32::from(root.origin.x + root.size.width) - caption_w;
            let content_right = f32::from(content.origin.x + content.size.width);
            let strip_right = f32::from(strip.origin.x + strip.size.width);
            let content_left = f32::from(content.origin.x);
            let drag_left = f32::from(drag.origin.x);
            let drag_right = f32::from(drag.origin.x + drag.size.width);
            let drag_w = (drag_right.min(content_right) - drag_left.max(content_left)).max(0.0);
            let layout = app.tab_layout;
            let active_visible = layout.active_visible(app.active)
                && probes.get("title-active-chip").is_some_and(|chip| {
                    let left = f32::from(chip.origin.x);
                    let right = f32::from(chip.origin.x + chip.size.width);
                    left >= f32::from(strip.origin.x) - 0.5
                        && right <= strip_right + 0.5
                        && right <= content_right + 0.5
                });
            let active_dirty_visible = app.tabs.get(app.active).is_some_and(|tab| tab.dirty)
                && probes.get("title-active-chip").is_some_and(|chip| {
                    probes.get("title-active-dirty").is_some_and(|mark| {
                        let chip_left = f32::from(chip.origin.x);
                        let chip_right = f32::from(chip.origin.x + chip.size.width);
                        let mark_left = f32::from(mark.origin.x);
                        let mark_right = f32::from(mark.origin.x + mark.size.width);
                        mark_left >= chip_left - 0.5 && mark_right <= chip_right + 0.5
                    })
                });
            Done::ok(Json::obj(vec![
                ("tabs", Json::Num(app.tabs.len() as f64)),
                ("active", Json::Num(app.active as f64)),
                ("first", Json::Num(layout.first as f64)),
                ("visible", Json::Num((layout.end - layout.first) as f64)),
                ("mode", Json::Str(layout.mode.name().into())),
                ("overflow", Json::Bool(layout.more)),
                ("active_visible", Json::Bool(active_visible)),
                ("active_dirty_visible", Json::Bool(active_dirty_visible)),
                ("strip_right", Json::Num(strip_right as f64)),
                ("content_right", Json::Num(content_right as f64)),
                ("caption_left", Json::Num(caption_left as f64)),
                (
                    "controls_clear",
                    Json::Bool(content_right <= caption_left + 0.5),
                ),
                ("drag_w", Json::Num(drag_w as f64)),
                // The drag space runs to the content's end: nothing sits
                // right of it, as the theme button once did (#1473).
                (
                    "drag_reaches_end",
                    Json::Bool((drag_right - content_right).abs() <= 0.5),
                ),
                (
                    "drag_ok",
                    Json::Bool(drag_w + 0.5 >= crate::tabstrip::DRAG_MIN_W),
                ),
            ]))
        }
        "title-tab" => {
            app.refuse_under_dialog()?;
            match arg_str(args, "action")? {
                "prev" => app.tab_prev(window, cx),
                "next" => app.tab_next(window, cx),
                "more" => app.tab_more_toggle(cx),
                "pick" => {
                    let i = arg_usize(args, "index")?;
                    if i >= app.tabs.len() {
                        return Err(format!("no tab {i}"));
                    }
                    if !app.tab_more_open {
                        return Err("the more-tabs list is closed".into());
                    }
                    app.tab_more_pick(i, window, cx);
                }
                _ => return Err("'action' must be prev, next, more or pick".into()),
            }
            Done::ok(state(app, window, cx))
        }
        "tab-list" => Done::ok(tab_list(
            &app.tabs,
            app.active,
            app.last_window_title.as_deref(),
            crate::accent::label_for(app.tabs.get(app.active).map(|t| t.kind), cx),
            app.accent_now(cx),
            app.drawn_accent,
        )),
        // The run's windows (#587). These go through the same handlers as
        // View › Window: `window-new` is the New Window command (it moves
        // the tab named by `tab`, or the active one, and selects the new
        // window), `window-arrange` is Arrange All, and every other verb
        // after `window-select` acts on the selected window.
        "window-list" => {
            let selected = windows::selected(cx);
            let mut out = Vec::new();
            for (id, view, handle) in windows::entries_snapshot(cx) {
                let (tabs, title) = if id == app.win_id {
                    (
                        app.tabs.len(),
                        app.tabs
                            .get(app.active)
                            .map(|t| t.title.to_string())
                            .unwrap_or_default(),
                    )
                } else {
                    match view.read_with(cx, |this: &crate::Docxy, _| {
                        (
                            this.tabs.len(),
                            this.tabs
                                .get(this.active)
                                .map(|t| t.title.to_string())
                                .unwrap_or_default(),
                        )
                    }) {
                        Ok(found) => found,
                        // A window the registry still names but whose view is
                        // gone: it is leaving; it has no state to list.
                        Err(_) => continue,
                    }
                };
                let size = if id == app.win_id {
                    (
                        window.bounds().size.width.as_f32(),
                        window.bounds().size.height.as_f32(),
                    )
                } else {
                    cx.update_window(handle, |_, window, _| {
                        (
                            window.bounds().size.width.as_f32(),
                            window.bounds().size.height.as_f32(),
                        )
                    })
                    .unwrap_or((0., 0.))
                };
                out.push(Json::obj(vec![
                    ("id", Json::Num(id as f64)),
                    ("tabs", Json::Num(tabs as f64)),
                    ("title", Json::Str(title)),
                    ("selected", Json::Bool(selected == Some(id))),
                    ("width", Json::Num(f64::from(size.0))),
                    ("height", Json::Num(f64::from(size.1))),
                ]));
            }
            Done::ok(Json::obj(vec![
                ("windows", Json::Arr(out)),
                ("count", Json::Num(windows::count(cx) as f64)),
            ]))
        }
        "window-new" => {
            let tab = window_new_tab_arg(args)?;
            app.new_window(tab, window, cx)?;
            // The reply describes the NEW window (selected now), with one
            // `window` field — not the source's state with a second id.
            Done::ok(state_for_selection(app, window, cx))
        }
        "window-select" => {
            let id = arg_usize(args, "window")?;
            // Selecting the window that is already selected is a plain read
            // of this state: reading the view the pump is updating would
            // double-lease it (#587 r1 M1).
            if id as u64 == app.win_id {
                return Done::ok(state(app, window, cx));
            }
            windows::select(cx, id as u64)?;
            // The reply comes from the window the verbs now target, not the
            // one this verb dispatched on.
            Done::ok(selected_state(app, window, cx))
        }
        "window-arrange" => {
            let arranged = app.arrange_all(window, cx);
            app.set_status(format!("Arranged {arranged} windows"));
            cx.notify();
            Done::ok(Json::obj(vec![("arranged", Json::Num(arranged as f64))]))
        }
        // The tab chip's click handler, by index or title/path substring.
        "tab-select" => {
            let tab = args.get("tab").ok_or("tab-select needs 'tab'")?;
            app.refuse_under_dialog()?;
            let i = crate::control::match_tab(&app.tabs, tab, false)?;
            app.select_tab(i, window, cx);
            Done::ok(state(app, window, cx))
        }
        "doc" => Done::ok(live_doc_state(app, window)?),
        // A word the active document tab last painted (#1972), by its text
        // trimmed: its box in the window and the face it is drawn in
        // ([`crate::doc_view::word_face_json`]), as `ext-doc-word` reports.
        "doc-word" => {
            let text = arg_str(args, "text")?;
            let text = text.trim();
            let ed = active_doc(app)?;
            let tab = app.tabs.get(app.active).ok_or(crate::dialog::NONE_OPEN)?;
            let sheet = tab.run_styles.borrow_mut().current(tab.pkg.as_ref()).1;
            let found = crate::DOC_WORDS
                .with(|d| crate::doc_view::find_word(&d.borrow(), &ed.doc.body, text))
                .ok_or_else(|| format!("no painted word '{text}'"))?;
            let b = found.span.bounds();
            let n = |v: Pixels| Json::Num(f64::from(f32::from(v).round()));
            Done::ok(Json::obj(vec![
                ("x", n(b.origin.x)),
                ("y", n(b.origin.y)),
                ("w", n(b.size.width)),
                ("h", n(b.size.height)),
                (
                    "face",
                    crate::doc_view::word_face_json(&ed.doc.body, &found, sheet.as_deref(), cx),
                ),
            ]))
        }
        // The active document's comments, as a save would write them (#1027):
        // `{comments:[{id, author, initials, text}]}`, in the order the comments
        // part lists them (new ones last).
        "comments" => {
            let tab = app.tabs.get(app.active).ok_or(crate::dialog::NONE_OPEN)?;
            let crate::Surface::Doc(ed) = &tab.surface else {
                return Err("the active tab is not a document".into());
            };
            let items = crate::live_comments(tab, &ed.doc)
                .iter()
                .map(|c| {
                    Json::obj(vec![
                        ("id", Json::Str(c.id.clone())),
                        ("author", Json::Str(c.author.clone())),
                        ("initials", Json::Str(c.initials.clone())),
                        ("text", Json::Str(c.text.clone())),
                    ])
                })
                .collect();
            Done::ok(Json::obj(vec![("comments", Json::Arr(items))]))
        }
        // Header/footer editing state (#641): which area of which section and
        // variant, its labels, and the contextual tab's Options and Position.
        // `margin_frames`: where Print Layout drew the frames of framed
        // header/footer paragraphs, a Page Margins number's (#767), from the
        // last frame.
        "hf-state" => {
            let mut state = crate::hf_tab::hf_state(app.tabs.get(app.active));
            if let Json::Obj(fields) = &mut state {
                fields.push(("margin_frames".into(), app.margin_frames()));
            }
            Done::ok(state)
        }
        // A real double-click at the middle of a frame of header/footer
        // paragraphs Print Layout drew (#767), by its index in
        // `hf-state.margin_frames`: through gpui's hit testing, so it shows
        // what the frame and the page under it do with it.
        "frame-double-click" => {
            app.refuse_under_dialog()?;
            app.close_menu();
            let index = arg_usize(args, "index")?;
            let (x, y) = app.margin_frame_point(index)?;
            let mut done = Done::ok(Json::obj(vec![
                ("x", Json::Num(f64::from(x))),
                ("y", Json::Num(f64::from(y))),
            ]))?;
            done.input = double_click_events(point(px(x), px(y)));
            Ok(done)
        }
        // A pointer double-click on a print-layout page's header, footer or
        // body area (0-based `page`), through the handler the page draws.
        "page-double-click" => {
            app.refuse_under_dialog()?;
            app.close_menu();
            let page = arg_usize(args, "page")?;
            let area = match arg_str(args, "area")? {
                "header" => crate::PageArea::Header,
                "footer" => crate::PageArea::Footer,
                "body" => crate::PageArea::Body,
                _ => return Err("'area' must be header, footer or body".into()),
            };
            app.page_double_click(page, area, window, cx)?;
            Done::ok(crate::hf_tab::hf_state(app.tabs.get(app.active)))
        }
        "selection-set" => {
            app.refuse_under_dialog()?;
            let (start, end) = (arg_usize(args, "start")?, arg_usize(args, "end")?);
            if app.hf_active() {
                return Err("selection-set cannot address the body while a header or footer is being edited".into());
            }
            let ed = app
                .active_editor()
                .ok_or("the active tab is not a document")?;
            select_offsets(ed, start, end)?;
            app.refocus(window, cx);
            Done::ok(state(app, window, cx))
        }
        // A press and release on the main story's text (#1102): the handler a
        // word's mouse-down calls (`begin_select`), at a main-story offset as
        // `selection-set` takes them, a drag to `drag-to` if given
        // (`extend_select`), then the release (`end_select`), which ends the
        // drag state; it pops no mini toolbar and ends no highlighter drag.
        // A plain click inside a content control showing its placeholder
        // selects the placeholder.
        "doc-click" => {
            app.refuse_under_dialog()?;
            let offset = arg_usize(args, "offset")?;
            let shift = matches!(args.get("shift"), Some(Json::Bool(true)));
            if app.hf_active() {
                return Err(
                    "doc-click cannot address the body while a header or footer is being edited"
                        .into(),
                );
            }
            let drag_to = match args.get("drag-to") {
                None => None,
                Some(_) => Some(arg_usize(args, "drag-to")?),
            };
            let ed = app
                .active_editor()
                .ok_or("the active tab is not a document")?;
            let flat = FlatDocument::new(&ed.doc);
            let at = |n: usize| {
                flat.main().caret(n).ok_or_else(|| {
                    format!(
                        "offset {n} is not addressable in the main story (valid: 0..{})",
                        flat.main().len().saturating_sub(1)
                    )
                })
            };
            let caret = at(offset)?;
            let drag = drag_to.map(at).transpose()?;
            app.begin_select(caret.path, caret.offset, shift, window, cx);
            if let Some(to) = drag {
                app.extend_select(to.path, to.offset, cx);
            }
            app.end_select(None, cx);
            Done::ok(state(app, window, cx))
        }
        // Dialogs (#393). There is no `dialog-open`: a dialog opens through
        // the verb a person would use (`key`, `ribbon-click`, `click-cell`).
        "dialog-read" => Done::ok(dialog_json(app)),
        // One field of the open dialog as it is edited and drawn: its text,
        // focus, caret and selection (#1029).
        // A sheet input outside the dialogs (#1200), or the open dialog's
        // field: exactly one of the two.
        "field-read" => {
            match (args.get("input"), args.get("dialog-field")) {
                (Some(_), Some(_)) => {
                    return Err("field-read takes 'input' or 'dialog-field', not both".into());
                }
                (Some(input), None) => {
                    let id = input.as_str().ok_or("'input' must be an input id")?;
                    return Done::ok(crate::inputs::read(app, id, cx)?);
                }
                _ => {}
            }
            let name = arg_str(args, "dialog-field")?;
            let top = app
                .active_dialogs()
                .and_then(|d| d.top())
                .ok_or(crate::dialog::NONE_OPEN)?;
            Done::ok(top.field_json(name)?)
        }
        // The open dialog's editable controls against its catalogue entry
        // (#1029): an error lists the difference.
        "dialog-catalog-check" => {
            let top = app
                .active_dialogs()
                .and_then(|d| d.top())
                .ok_or(crate::dialog::NONE_OPEN)?;
            Done::ok(top.catalog_check()?)
        }
        // The control's input handler, the one the overlay's editable widgets
        // call too (#649).
        "dialog-set" => {
            let control = arg_str(args, "control")?.to_string();
            let dialogs = open_dialogs(app)?;
            dialogs.set(&control, args)?;
            dialogs.activate(true);
            app.refresh_plugin_dialog();
            let reply = dialog_json(app);
            cx.notify();
            Done::ok(reply)
        }
        // Select row `row` of the grid `control` on the top dialog (#1602).
        "dialog-select" => {
            let control = arg_str(args, "control")?.to_string();
            let row = args
                .get("row")
                .and_then(Json::as_usize)
                .ok_or("dialog-select needs a 'row' (a whole number)")?;
            let dialogs = open_dialogs(app)?;
            dialogs.select_row(&control, row)?;
            dialogs.activate(true);
            app.refresh_plugin_dialog();
            let reply = dialog_json(app);
            cx.notify();
            Done::ok(reply)
        }
        "dialog-tab" => {
            let tab = arg_str(args, "tab")?.to_string();
            let dialogs = open_dialogs(app)?;
            dialogs.select_tab(&tab)?;
            dialogs.activate(true);
            let reply = dialog_json(app);
            cx.notify();
            Done::ok(reply)
        }
        // The same press as the drawn button, Enter or Escape. The reply is
        // the state after the button's handler, with whatever dialog is on
        // top now (a child it opened, the parent, or `{open: false}`).
        "dialog-click" => {
            let button = arg_str(args, "button")?.to_string();
            open_dialogs(app)?;
            app.dialog_press(&button, window, cx)?;
            app.refocus(window, cx);
            // A close prompt's answer may have closed the WINDOW (a non-last
            // close removes it) — then the reply describes the survivor,
            // its open dialog included.
            let Json::Obj(mut out) = state_for_reply(app, window, cx) else {
                unreachable!("state is an object")
            };
            let dialog = if windows::is_registered(cx, app.win_id) {
                // A close prompt's Save or Don't Save may have closed the last tab.
                app.active_dialogs_mut().to_json()
            } else {
                windows::selected_view(cx)
                    .and_then(|view| {
                        view.read_with(cx, |this: &crate::Docxy, _| {
                            this.active_dialogs().map(|d| d.to_json())
                        })
                        .ok()
                        .flatten()
                    })
                    .unwrap_or_else(|| app.active_dialogs_mut().to_json())
            };
            match out.iter_mut().find(|(k, _)| k == "dialog") {
                Some((_, v)) => *v = dialog,
                None => out.push(("dialog".into(), dialog)),
            }
            Done::ok(Json::Obj(out))
        }
        "inspect" => {
            // File > Info > Inspect Document (#627): read the categories, or
            // with `remove` run that category's Remove All as its button does.
            let status = match args.get_str("remove") {
                Some(key) => {
                    app.refuse_under_dialog()?;
                    let category = crate::inspector::InspectCategory::from_key(key)
                        .ok_or("'remove' must be comments, revisions, hidden or properties")?;
                    if !app.active_is_doc() {
                        return Err("the active tab is not a document".into());
                    }
                    let status = app.inspect_remove_active(category)?;
                    cx.notify();
                    Some(status)
                }
                None => None,
            };
            let tab = app.tabs.get(app.active).ok_or("there is no active tab")?;
            let found =
                crate::inspector::inspect_doc_tab(tab).ok_or("the active tab is not a document")?;
            let mut out = inspection_json(&found);
            if let (Some(status), Json::Obj(fields)) = (status, &mut out) {
                fields.push(("status".into(), Json::Str(status)));
            }
            Done::ok(out)
        }
        "convert" => {
            // File > Info > Convert (#634): take an imported Word 97-2003
            // document out of Compatibility Mode, as the page's button does.
            app.refuse_under_dialog()?;
            let status = app.convert_active()?;
            cx.notify();
            let tab = &app.tabs[app.active];
            Done::ok(Json::obj(vec![
                ("status", Json::Str(status)),
                ("caption", Json::Str(tab.caption())),
                ("dirty", Json::Bool(tab.dirty)),
            ]))
        }
        // The page Help › Feedback or Contact Support last opened (#1021); a
        // harness run records it instead of starting a browser.
        "last-url" => Done::ok(last_url_json(app.last_opened_url.as_deref())),
        // The Help tab (#1855): open a page of a manual, read the one shown.
        "help-open" => {
            help_open(app, args, window, cx)?;
            Done::ok(help_read_json(app))
        }
        "help-read" => Done::ok(help_read_json(app)),
        "pdf-read" => pdf_read(app, args),
        // A File page of the test extension's (#1923): how many times it
        // rendered and where it last painted (null before it ever did).
        "ext-page-read" => {
            let id = arg_str(args, "page")?;
            let page = ext_fixture_page(app, id, cx)?;
            let p = page.read(cx);
            let rect = |b: Option<gpui::Bounds<Pixels>>| {
                b.map_or(Json::Null, |b| {
                    Json::obj(vec![
                        ("x", Json::Num(f64::from(b.origin.x))),
                        ("y", Json::Num(f64::from(b.origin.y))),
                        ("w", Json::Num(f64::from(b.size.width))),
                        ("h", Json::Num(f64::from(b.size.height))),
                    ])
                })
            };
            Done::ok(Json::obj(vec![
                ("page", Json::Str(id.into())),
                ("renders", Json::Num(p.renders.get() as f64)),
                ("bounds", rect(p.bounds.get())),
                ("close_bounds", rect(p.close_bounds.get())),
                ("show_bounds", rect(p.show_bounds.get())),
            ]))
        }
        // `ext::ShowBackstagePage { id }` dispatched as an extension's view
        // or File page does (#2204): `window.dispatch_action` from the
        // focused element. On the test extension's tab with File down that
        // must be inside its view; with File up it must not be, since File
        // hides the view and gpui sends an action from a focus it did not
        // draw to the window's root, above the suite's listener. Either is
        // refused. Only the harness's own `backstage open` leaves that
        // state: the actions and a click in File focus the suite. On any
        // other tab it is whatever has the focus. `from` is `view` or `suite`.
        // gpui runs it after this reply: the case draws a frame (`shot
        // window`) before reading File.
        "ext-show-page" => {
            app.refuse_under_dialog()?;
            let id = arg_str(args, "id")?.to_string();
            let from = match ext_fixture_view(app) {
                Ok(fixture) => {
                    let f = fixture.read(cx);
                    let view = f.doc.read(cx).focus_handle();
                    let in_view = view.contains_focused(window, cx) || f.header_focused(window);
                    match (app.backstage, in_view) {
                        (false, false) => {
                            return Err("the test extension's view does not have the focus".into());
                        }
                        (true, true) => {
                            return Err("File is up but the focus is still in the test extension's view, which File hides: click in File first".into());
                        }
                        (false, true) => "view",
                        (true, false) => "suite",
                    }
                }
                Err(_) => "suite",
            };
            window.dispatch_action(Box::new(crate::ext::ShowBackstagePage { id }), cx);
            Done::ok(Json::obj(vec![
                ("dispatched", Json::Bool(true)),
                ("from", Json::Str(from.into())),
            ]))
        }
        // `ext::CloseTab` dispatched as an extension's view does (#1923):
        // `window.dispatch_action` from the focused element. On the test
        // extension's tab that must be inside its view (else it is refused);
        // on any other tab it is whatever has the focus. gpui runs it after
        // this reply: the case draws a frame (`shot window`) before reading
        // the tabs.
        "ext-close-tab" => {
            app.refuse_under_dialog()?;
            let from = match ext_fixture_view(app) {
                Ok(fixture) => {
                    let f = fixture.read(cx);
                    let view = f.doc.read(cx).focus_handle();
                    if !view.contains_focused(window, cx) && !f.header_focused(window) {
                        return Err("the test extension's view does not have the focus".into());
                    }
                    "view"
                }
                Err(_) => "suite",
            };
            window.dispatch_action(Box::new(crate::ext::CloseTab), cx);
            Done::ok(Json::obj(vec![
                ("dispatched", Json::Bool(true)),
                ("from", Json::Str(from.into())),
            ]))
        }
        // File's Settings' extension sections (#2328), in order, as drawn:
        // each one's id, label, kind (`mail`, `ext`, `plugin`), switch, the
        // restart note, whether this window made its view, a plugin's fields
        // and their values; the session rows held by extension id; the test
        // extension's own section view (`fixture`). `toggle` presses a
        // switch (`id`) and `field` a plugin field (`key`, `field`, `by`) by
        // their click handlers; cases use real clicks.
        "ext-settings" => {
            match args.get_str("action").unwrap_or("read") {
                "read" => {}
                "toggle" => {
                    app.refuse_under_dialog()?;
                    app.toggle_extension(arg_str(args, "id")?, cx)?;
                }
                "field" => {
                    app.refuse_under_dialog()?;
                    let by = args.get("by").and_then(Json::as_i64).unwrap_or(0) as i32;
                    app.plugin_field_click(arg_str(args, "key")?, arg_str(args, "field")?, by, cx)?;
                }
                _ => return Err("'action' must be read, toggle or field".into()),
            }
            Done::ok(ext_settings_json(app, cx))
        }
        // The test extension's hold (#2260): while on, its tab refuses a
        // close the user started. `{"on": bool}` sets it, no argument reads
        // it; both reply `hold` and `may_close_calls`, how many times the
        // suite asked this tab whether it may close.
        "ext-hold" => {
            let fixture = ext_fixture_view(app)?;
            let f = fixture.read(cx);
            match args.get("on") {
                None => {}
                Some(Json::Bool(on)) => f.hold.set(*on),
                Some(_) => return Err("'on' must be a boolean".into()),
            }
            Done::ok(Json::obj(vec![
                ("hold", Json::Bool(f.hold.get())),
                ("may_close_calls", Json::Num(f.may_close_calls.get() as f64)),
            ]))
        }
        // The test extension's embedded document view (#1873), on a Mail tab
        // of a case that starts with `ext fixture`.
        "ext-doc-read" => {
            let fixture = ext_fixture_view(app)?;
            let f = fixture.read(cx);
            let calls = f
                .link_calls
                .borrow()
                .iter()
                .map(|u| Json::Str(u.clone()))
                .collect::<Vec<_>>();
            let mut reply = match f.doc.read(cx).harness_json(window) {
                Json::Obj(fields) => fields,
                _ => Vec::new(),
            };
            reply.push(("links_followed".into(), Json::Num(calls.len() as f64)));
            reply.push(("link_calls".into(), Json::Arr(calls)));
            reply.push((
                "change_calls".into(),
                Json::Num(f.change_calls.get() as f64),
            ));
            reply.extend(ext_link_reports(f));
            // `until_alt_tips` (#1998): ask again until the view has built
            // that many picture tooltips, for up to `within_ms` (default
            // 2000, at most the pump's `RETRY_MAX`); a timeout is no error,
            // the reply then says how many there were.
            let retry = ext_doc_read_retry(args, f.doc.read(cx).alt_tip_count())?;
            let mut done = Done::ok(Json::Obj(reply))?;
            done.retry = retry;
            Ok(done)
        }
        // The test extension's side of the suite's ribbon (#1870): the
        // commands the suite ran, its toggle and Archive state, and the
        // themes the suite told it. `ext-ribbon-set {archive_enabled}`
        // changes its state and says so through `ext::ribbon_changed`, as
        // an extension's own model would; the suite reads the ribbon again
        // before the next verb or frame.
        "ext-ribbon-read" => {
            let fixture = ext_fixture_view(app)?;
            let f = fixture.read(cx);
            let mut reply = ext_ribbon_json(&f.clone_parts());
            // Whether the fixture's header line has the keys (#1870 r1).
            if let Json::Obj(fields) = &mut reply {
                fields.push((
                    "header_focused".into(),
                    Json::Bool(f.header_focused(window)),
                ));
            }
            Done::ok(reply)
        }
        "ext-ribbon-set" => {
            let fixture = ext_fixture_view(app)?;
            let parts = fixture.read(cx).clone_parts();
            let state = parts.0.as_ref().ok_or(
                "the test extension describes no ribbon (start the case with 'ext fixture ribbon')",
            )?;
            match args.get("archive_enabled") {
                Some(Json::Bool(on)) => state.archive_enabled.set(*on),
                Some(_) => return Err("'archive_enabled' must be true or false".into()),
                None => return Err("ext-ribbon-set takes 'archive_enabled'".into()),
            }
            crate::ext::ribbon_changed(cx);
            Done::ok(ext_ribbon_json(&parts))
        }
        // The host's calls on the view (#1947): one formatting command, an
        // undo or a redo, an insert, a copy or a cut (#1977), through the
        // view's public API; the reply is what it
        // returned (`done`) and `ext-doc-read`'s fields.
        "ext-doc-call" => {
            let fixture = ext_fixture_view(app)?;
            let call = ext_doc_call(args)?;
            let doc = fixture.read(cx).doc.clone();
            let done = doc.update(cx, |v, cx| match call {
                ExtDocCall::Format(f) => v.format(f, cx),
                ExtDocCall::Undo => v.undo(cx),
                ExtDocCall::Redo => v.redo(cx),
                ExtDocCall::InsertText(text) => v.insert_text(&text, cx),
                ExtDocCall::Copy => v.copy(cx),
                ExtDocCall::Cut => v.cut(cx),
                ExtDocCall::InsertPicture(bytes, ty) => v.insert_picture(&bytes, &ty, cx),
                ExtDocCall::Paste => v.paste(cx),
            });
            let mut reply = match doc.read(cx).harness_json(window) {
                Json::Obj(fields) => fields,
                _ => Vec::new(),
            };
            reply.insert(0, ("done".into(), Json::Bool(done)));
            Done::ok(Json::Obj(reply))
        }
        // Show a document imported from `html` in the view (#1986), as a
        // host shows a mail, or a named `fixture` with its package
        // (`sections` or `header-inherit`, #1888); the reply is
        // `ext-doc-read`'s fields. With `"images": true` the page's
        // pictures are imported too (#1963), each src refused, so a sized
        // `<img>` is the #1880 placeholder, in the import's own package.
        "ext-doc-load" => {
            let fixture = ext_fixture_view(app)?;
            let images = match args.get("images") {
                None => false,
                Some(Json::Bool(on)) => *on,
                Some(_) => return Err("'images' must be true or false".into()),
            };
            let (doc, pkg) = match (args.get("html"), args.get("fixture")) {
                (Some(html), None) if images => {
                    let html = html.as_str().ok_or("'html' must be a string")?;
                    let pkg =
                        docxcore::import::html::import_html_with(html.as_bytes(), &mut |_, _| None)
                            .map_err(|e| format!("ext-doc-load: {e}"))?
                            .package();
                    // The package renamed its pictures' rids: the view
                    // shows its document.
                    (pkg.document.clone(), Some(pkg))
                }
                (Some(html), None) => {
                    let html = html.as_str().ok_or("'html' must be a string")?;
                    let doc = docxcore::import::html::import_html(html.as_bytes())
                        .map_err(|e| format!("ext-doc-load: {e}"))?;
                    (doc, None)
                }
                (None, Some(name)) => {
                    let name = name.as_str().ok_or("'fixture' must be a string")?;
                    let (doc, pkg) = crate::ext_fixture::named_document(name)?;
                    (doc, Some(pkg))
                }
                _ => {
                    return Err(
                        "ext-doc-load takes 'html', the page to import, or 'fixture', a document's name"
                            .into(),
                    );
                }
            };
            let view = fixture.read(cx).doc.clone();
            view.update(cx, |v, cx| v.set_document(doc, pkg, cx));
            Done::ok(view.read(cx).harness_json(window))
        }
        // A painted word of the view (#1888): its box, and in Print Layout
        // its sheet and its box on it
        // ([`crate::doc_view::DocView::word_json`]).
        "ext-doc-word" => {
            let fixture = ext_fixture_view(app)?;
            let text = arg_str(args, "text")?;
            Done::ok(fixture.read(cx).doc.read(cx).word_json(text.trim(), cx)?)
        }
        // The view's painted layout (#1986): each top-level paragraph's
        // box, list number and lines, and the document's line pitch
        // ([`crate::doc_view::DocView::layout_json`]).
        "ext-doc-layout" => {
            let fixture = ext_fixture_view(app)?;
            Done::ok(fixture.read(cx).doc.read(cx).layout_json())
        }
        // What the view's `document()` and `package()` hand the host (#1947).
        "ext-doc-document" => {
            let fixture = ext_fixture_view(app)?;
            let view = fixture.read(cx).doc.read(cx);
            Done::ok(ext_doc_document_json(
                &view.document(),
                view.package().as_ref(),
            ))
        }
        "ext-doc-set" => {
            let fixture = ext_fixture_view(app)?;
            let mode = match args.get("link_click") {
                None => None,
                Some(v) => Some(match v.as_str() {
                    Some("click") => crate::ext::LinkClick::Click,
                    Some("ctrl-click") => crate::ext::LinkClick::CtrlClick,
                    _ => return Err(r#"'link_click' must be "click" or "ctrl-click""#.into()),
                }),
            };
            let flag = |name: &str| match args.get(name) {
                None => Ok(None),
                Some(Json::Bool(b)) => Ok(Some(*b)),
                Some(_) => Err(format!("'{name}' must be true or false")),
            };
            let dark = flag("content_dark")?;
            let editable = flag("editable")?;
            let (inset, page_bg) = ext_doc_page_args(args)?;
            // Web or Print Layout (#1888).
            let layout = match args.get("layout") {
                None => None,
                Some(v) => Some(match v.as_str() {
                    Some("web") => crate::ext::DocLayout::Web,
                    Some("print") => crate::ext::DocLayout::Print,
                    _ => return Err(r#"'layout' must be "web" or "print""#.into()),
                }),
            };
            if mode.is_none()
                && dark.is_none()
                && editable.is_none()
                && inset.is_none()
                && page_bg.is_none()
                && layout.is_none()
            {
                return Err("ext-doc-set takes 'link_click', 'content_dark', 'editable', 'page_inset', 'page_background' and/or 'layout'".into());
            }
            let doc = fixture.read(cx).doc.clone();
            doc.update(cx, |v, cx| {
                if let Some(mode) = mode {
                    v.set_link_click(mode, cx);
                }
                if let Some(dark) = dark {
                    v.set_content_dark(dark, cx);
                }
                if let Some(on) = editable {
                    v.set_editable(on, cx);
                }
                if let Some(inset) = inset {
                    v.set_page_inset(inset, cx);
                }
                if let Some(bg) = page_bg {
                    v.set_page_background(bg, cx);
                }
                if let Some(layout) = layout {
                    v.set_layout(layout, cx);
                }
            });
            let mut reply = match doc.read(cx).harness_json(window) {
                Json::Obj(fields) => fields,
                _ => Vec::new(),
            };
            reply.push((
                "change_calls".into(),
                Json::Num(fixture.read(cx).change_calls.get() as f64),
            ));
            // A snapshot of the hover reports a later read compares with.
            reply.extend(ext_link_reports(fixture.read(cx)));
            Done::ok(Json::Obj(reply))
        }
        "status-read" => {
            let tab = app.tabs.get(app.active).ok_or("there is no active tab")?;
            Done::ok(status_json(&crate::status_items(
                tab,
                app.app_dialogs.is_open(),
            )))
        }
        "backstage" => {
            match arg_str(args, "action")? {
                "open" => {
                    app.refuse_under_dialog()?;
                    app.open_backstage(cx)
                }
                "close" => app.backstage_back(window, cx),
                "read" => {}
                _ => return Err("'action' must be open, close or read".into()),
            }
            let rail = app.backstage_rail_now(cx);
            // The extension's entries (#1923), in rail order.
            let ext_items = rail
                .iter()
                .filter_map(|e| match e {
                    crate::RailEntry::Ext(e) => Some(Json::obj(vec![
                        ("id", Json::Str(e.id.clone())),
                        ("label", Json::Str(e.label.clone())),
                        (
                            "group",
                            Json::Str(
                                match e.group {
                                    crate::ext::BackstageGroup::Bottom => "bottom",
                                    _ => "top",
                                }
                                .into(),
                            ),
                        ),
                        ("icon", Json::Bool(e.icon.is_some())),
                    ])),
                    crate::RailEntry::Suite(_) => None,
                })
                .collect();
            let ext_page = app
                .backstage
                .then(|| app.shown_ext_page(cx))
                .flatten()
                .map_or(Json::Null, |p| Json::Str(p.id));
            Done::ok(Json::obj(vec![
                ("open", Json::Bool(app.backstage)),
                ("new", Json::Bool(app.backstage && app.bs_new)),
                (
                    "items",
                    Json::Arr(rail.iter().map(|e| Json::Str(e.label().into())).collect()),
                ),
                ("ext_items", Json::Arr(ext_items)),
                ("ext_page", ext_page),
                // The New page's cards (#806), in order, a build's further
                // extension kinds' after the suite's (#2253); `kind` is the
                // tab kind it opens, as `tab-list` names it.
                (
                    "cards",
                    Json::Arr(
                        crate::new_cards(cx)
                            .iter()
                            .map(|c| {
                                Json::obj(vec![
                                    ("id", Json::Str(c.id.to_string())),
                                    ("name", Json::Str(c.name.to_string())),
                                    ("sub", Json::Str(c.sub.to_string())),
                                    ("kind", Json::Str(kind_name(c.kind).into())),
                                    ("icon", Json::Bool(c.icon.is_some())),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ]))
        }
        // A click on a card of the New page (#806): `card` is its id
        // (`new-xls-card`; a further extension kind's `new-ext-card:<id>`,
        // #2253), the same handler as the real click.
        "new-card" => {
            if !(app.backstage && app.bs_new) {
                return Err("the New page is not open (backstage-page new)".into());
            }
            app.refuse_under_dialog()?;
            let id = arg_str(args, "card")?;
            let Some(card) = crate::new_cards(cx).into_iter().find(|c| c.id == id) else {
                return Err(format!("no New card '{id}'"));
            };
            app.add_tab(card.kind, window, cx);
            Done::ok(state(app, window, cx))
        }
        // File > Account and its About dialog (#1023). `open` is the rail item's
        // handler and `about` the page's About button; the dialog it opens is an
        // ordinary one, driven with `dialog-read` and `dialog-click` (Copy, Close).
        "account" => {
            let action = arg_str(args, "action")?;
            match action {
                "read" => {}
                "open" | "about" => {
                    app.refuse_under_dialog()?;
                    if !app.backstage {
                        return Err("File (backstage) is not open; use backstage open".into());
                    }
                    if action == "open" {
                        app.open_account(cx);
                    } else {
                        // The page's button: Help › About opens it from anywhere.
                        if !app.bs_account {
                            return Err("the Account page is not open; use account open".into());
                        }
                        app.open_about()?;
                        cx.notify();
                    }
                }
                _ => return Err("'action' must be open, about or read".into()),
            }
            Done::ok_drawn(account_json(app))
        }
        "theme-set" => {
            let pref = parse_theme_pref(arg_str(args, "theme")?)?;
            app.set_theme_pref(pref, window, cx);
            Done::ok(Json::obj(vec![
                ("theme", Json::Str(theme_pref_name(pref).into())),
                (
                    "resolved",
                    Json::Str(
                        if pref.resolve(app.os_appearance) == gpui_component::ThemeMode::Dark {
                            "dark"
                        } else {
                            "light"
                        }
                        .into(),
                    ),
                ),
                // This window's applied theme (`Docxy::applied`), which
                // Switch Modes reads: set by the call itself, not by the next
                // frame (#2095). `appearance-set`'s `applied` reads the
                // global `cx.theme().mode` instead.
                (
                    "applied",
                    Json::Str(
                        match app.applied {
                            Some(gpui_component::ThemeMode::Dark) => "dark",
                            Some(_) => "light",
                            None => "none",
                        }
                        .into(),
                    ),
                ),
            ]))
        }
        // Play the OS's Light/Dark switch (#1075) through the same handler
        // gpui's window appearance observer calls. Auto follows it at once;
        // a chosen Light or Dark ignores it. `applied` is the drawn theme's
        // mode, read after the call.
        "appearance-set" => {
            let appearance = parse_appearance(arg_str(args, "appearance")?)?;
            app.os_appearance_changed(appearance, window, cx);
            Done::ok(Json::obj(vec![
                ("appearance", Json::Str(appearance_name(appearance).into())),
                ("theme", Json::Str(theme_pref_name(app.theme_pref).into())),
                (
                    "resolved",
                    Json::Str(
                        if app.theme_pref.resolve(app.os_appearance)
                            == gpui_component::ThemeMode::Dark
                        {
                            "dark"
                        } else {
                            "light"
                        }
                        .into(),
                    ),
                ),
                (
                    "applied",
                    Json::Str(
                        if cx.theme().mode.is_dark() {
                            "dark"
                        } else {
                            "light"
                        }
                        .into(),
                    ),
                ),
            ]))
        }
        "ribbon-read" => {
            let mut json = match ribbon_surface(app)? {
                RibbonSurface::Model => ribbon_json(app),
                RibbonSurface::Sheet => sheet_ribbon_json(app),
            };
            add_group_states(&mut json, app, window);
            Done::ok(json)
        }
        // Where each group of the shown ribbon tab drew its content, from the
        // last frame (settle with a `shot` first, as for `title-bar`).
        "ribbon-layout" => {
            let surface = ribbon_surface(app)?;
            // Protected View and a final document hide the ribbon's body, so
            // no group is ever drawn to measure.
            if app.ribbon_body_hidden() {
                return Err("the ribbon is hidden while the document is in Protected View or marked as final".into());
            }
            // `tab` shows that tab first, as `ribbon-click` does. Its groups
            // are drawn a frame later, so that call answers `settled: false`
            // and a `shot window` then a second call reads them.
            if let Some(want) = args.get("tab") {
                // Showing a tab is a press; the plain read works under a dialog.
                app.refuse_under_dialog()?;
                let want = want.as_str().ok_or("'tab' must be a tab name")?;
                let tab = match surface {
                    RibbonSurface::Sheet => ribbon_tab_by_name(crate::Kind::Xlsx, want)?,
                    RibbonSurface::Model => ribbon_tab_named(app, want)?,
                };
                // The model ribbon's contextual tabs exist only in context.
                if surface == RibbonSurface::Model {
                    ribbon_tab_def(app, want)?;
                }
                if tab != app.ribbon_tab {
                    app.select_ribbon_tab(tab, window, cx);
                    cx.notify();
                    return Done::ok(crate::ribbon_layout::unsettled_json(want));
                }
            }
            let name: String = match surface {
                RibbonSurface::Sheet => {
                    crate::ribbon_tab_name(crate::sheet_ribbon::tab_def(app.ribbon_tab).tab).into()
                }
                RibbonSurface::Model => app.active_ribbon_tab_def().name.into(),
            };
            // Where the fit puts each group at the window's width now (#1020).
            let now = app.ribbon_fit_now(window);
            let fits: Vec<crate::ribbon_layout::GroupFit> = now
                .titles
                .iter()
                .enumerate()
                .map(|(i, title)| crate::ribbon_layout::GroupFit {
                    title,
                    state: now.fit.states[i],
                    in_overflow: now.fit.in_overflow(i),
                    estimate: now.specs[i].width(now.fit.states[i]),
                })
                .collect();
            let titles: Vec<&str> = now.titles.clone();
            // The last frame may predate the tab shown now (a verb only marks
            // the view dirty), or a resize: then it is not this layout.
            let probes = app.probes.borrow();
            let measured = crate::ribbon_layout::measure(&probes.last);
            // A tab with no groups has nothing to wait for.
            let drawn = crate::ribbon_layout::shown_tab(&probes.last) == Some(name.as_str());
            if !(titles.is_empty()
                || (drawn
                    && crate::ribbon_layout::is_frame_of(&measured, &titles)
                    && crate::ribbon_layout::frame_matches(&probes.last, &fits)
                    && crate::ribbon_layout::drawn_matches(
                        probes.fit_last.as_ref(),
                        now.width,
                        &fits,
                    )))
            {
                cx.notify();
                return Done::ok(crate::ribbon_layout::unsettled_json(&name));
            }
            let body = crate::ribbon_layout::body(&probes.last);
            Done::ok(crate::ribbon_layout::layout_json(
                &name, &fits, &measured, body,
            ))
        }
        // A collapsed group's (or the chevron's) flyout (#1020): `open` with
        // `group` (a title) or `overflow: true`, `close`, or `read`.
        "ribbon-flyout" => {
            let action = args.get_str("action").unwrap_or("read");
            if action != "read" {
                app.refuse_under_dialog()?;
                ribbon_surface(app)?;
            }
            match action {
                "read" => {}
                "close" => {
                    app.ribbon_flyout = None;
                    cx.notify();
                }
                "open" => {
                    let now = app.ribbon_fit_now(window);
                    let target = if matches!(args.get("overflow"), Some(Json::Bool(true))) {
                        if now.fit.overflow.is_empty() {
                            return Err("no group is in the overflow chevron".into());
                        }
                        crate::FlyoutTarget::Overflow
                    } else {
                        let group = arg_str(args, "group")?;
                        let i =
                            now.titles.iter().position(|t| *t == group).ok_or_else(|| {
                                format!("no group '{group}' on the ribbon tab shown")
                            })?;
                        if !now.fit.in_flyout(i) {
                            return Err(format!("the group '{group}' is not collapsed"));
                        }
                        crate::FlyoutTarget::Group(now.titles[i])
                    };
                    app.open_ribbon_flyout(target);
                    cx.notify();
                }
                other => return Err(format!("unknown ribbon-flyout action '{other}'")),
            }
            Done::ok(flyout_json(app))
        }
        "ribbon-click" => {
            app.refuse_under_dialog()?;
            let surface = ribbon_surface(app)?;
            let tab = arg_str(args, "tab")?.to_string();
            let command = arg_str(args, "command")?.to_string();
            if surface == RibbonSurface::Sheet {
                // The button's own click: select its tab, then run its act. A
                // drop-down button opens its menu; a menu item is clicked
                // through the menu. A command of a collapsed group is clicked
                // in the group's flyout, opened first (#1020).
                let (ribbon_tab, cmd) = resolve_sheet_command(app, &tab, &command)?;
                app.select_ribbon_tab(ribbon_tab, window, cx);
                let group = crate::sheet_ribbon::tab_def(ribbon_tab)
                    .groups
                    .iter()
                    .find(|g| g.commands().iter().any(|c| c.id == cmd.id))
                    .map(|g| g.title);
                open_flyout_of(app, group, window);
                click_sheet_command(app, ribbon_tab, cmd, window, cx)?;
                // A New Window button selects the new window: the reply
                // describes it, like window-new.
                return Done::ok(state_for_selection(app, window, cx));
            }
            let act = resolve_ribbon_command(app, &tab, &command)?;
            app.select_ribbon_tab(ribbon_tab_named(app, &tab)?, window, cx);
            let group = ribbon_group_of(app, &tab, &command);
            open_flyout_of(app, group, window);
            app.dispatch(act, window, cx);
            // A New Window button selects the new window: the reply
            // describes it, like window-new.
            Done::ok(state_for_selection(app, window, cx))
        }
        // Menus (#397): opened through the opener the right-click or the
        // split button's arrow calls, clicked through the item's own handler.
        "menu-open" => {
            app.refuse_under_dialog()?;
            refuse_under_cover(app)?;
            let target = args.get("target").ok_or("menu-open needs a 'target'")?;
            menu_open(app, target, window, cx)?;
            // The Project AutoFilter popup is a dialog: reply as `menu-read` does.
            if target.get("filter").is_some() {
                if let Some(d) = app.active_dialogs().and_then(|s| s.top()) {
                    return Done::ok(crate::project::menu_json(d));
                }
            }
            Done::ok(crate::menu::read_json(app.menu.as_ref()))
        }
        "menu-read" => Done::ok(match app.active_dialogs().and_then(|s| s.top()) {
            // The AutoFilter popup (#1607) is a dialog drawn as a menu.
            Some(d) if matches!(d.owner, crate::dialog::DialogOwner::ProjectFilter { .. }) => {
                crate::project::menu_json(d)
            }
            _ => crate::menu::read_json(app.menu.as_ref()),
        }),
        // The UI plugins' overlay shapes for the active Project's chart
        // (#1532), as the chart paints them: `{count, shapes}`.
        "project-overlay" => {
            let Some(crate::Surface::Project(v)) = app.tabs.get(app.active).map(|t| &t.surface)
            else {
                return Err("project-overlay needs a Project tab".into());
            };
            Done::ok(crate::plugin_ui::overlay_json(v))
        }
        // Insert > Table's hover grid (#646): `{cols, rows}` moves the pointer
        // over that cell (`{}` off the grid), `click: true` clicks it. The
        // same handlers the drawn cells call; the reply carries the header.
        "table-grid" => {
            app.refuse_under_dialog()?;
            let at = match (args.get("cols"), args.get("rows")) {
                (None, None) => None,
                _ => Some((arg_usize(args, "cols")?, arg_usize(args, "rows")?)),
            };
            let click = matches!(args.get("click"), Some(Json::Bool(true)));
            let header = crate::table_tab::grid_header(at);
            match (at, click) {
                (Some((c, r)), true) => app.table_grid_click(c, r, window, cx)?,
                (None, true) => return Err("a click names 'cols' and 'rows'".into()),
                (at, false) => app.table_grid_hover(at, cx)?,
            }
            Done::ok(Json::obj(vec![
                ("header", Json::Str(header)),
                ("state", state(app, window, cx)),
            ]))
        }
        // A Table Styles tile under the pointer (#764): `{"gallery":
        // "tablestyles", "item": "<label>"}` moves the pointer onto that
        // tile, `{"gallery": "tablestyles"}` off the gallery, through the
        // handler the drawn tiles call. Refused unless the gallery shows.
        "gallery-hover" => {
            app.refuse_under_dialog()?;
            if arg_str(args, "gallery")? != "tablestyles" {
                return Err("gallery-hover knows the 'tablestyles' gallery".into());
            }
            if !app.table_styles_showing(window) {
                return Err("the Table Styles gallery is not showing".into());
            }
            let at = match args.get("item") {
                None => None,
                Some(_) => {
                    let label = arg_str(args, "item")?;
                    let command = format!("tablestyles:{label}");
                    match resolve_ribbon_command(app, crate::table_tab::DESIGN_TAB, &command)? {
                        crate::Act::Table(crate::table_tab::TableAct::Style(i)) => Some(i),
                        _ => return Err(format!("no Table Styles item {label}")),
                    }
                }
            };
            app.table_style_hover(at, cx);
            Done::ok(Json::obj(vec![("state", state(app, window, cx))]))
        }
        // A table pen gesture (#763): a press at `from`, a drag to `to` and the
        // release, through the same handlers a mouse gesture runs. With
        // `"in":"table"` the points are px from the top-left of the caret's
        // innermost table as the frame on screen drew it (fractions of its
        // width and height with `"frac":true`); with `"in":"page"` (the
        // default), px from the top-left of page `page`'s text area (1-based,
        // default 1; in Draft, its text column from the top of the view). Settle a frame (`shot window`)
        // after turning a pen on: the pens read the geometry it drew.
        // The press's own checks give the refusals (`draw_press`).
        "table-draw" => {
            app.draw_tool().ok_or(crate::table_draw::NO_PEN)?;
            let (from, to) = table_draw_points(app, args)?;
            app.draw_press(from)?;
            app.draw_move(to);
            let drag = app.draw_drag.take().ok_or("the gesture did not start")?;
            let status = app.draw_gesture(drag, window, cx)?;
            Done::ok(Json::obj(vec![
                ("status", Json::Str(status)),
                ("state", state(app, window, cx)),
            ]))
        }
        "menu-click" => {
            app.refuse_under_dialog()?;
            refuse_under_cover(app)?;
            let menu = app.menu.as_ref().ok_or("no menu is open")?;
            // `index` picks among items whose labels repeat (#619).
            let path = match args.get("index") {
                Some(_) if args.get("label").is_some() || args.get("path").is_some() => {
                    return Err("menu-click takes 'label', 'path' or 'index'".into());
                }
                Some(_) => crate::menu::resolve_index(&menu.items, arg_usize(args, "index")?)?,
                None => {
                    let labels = menu_path(args)?;
                    // A mini toolbar item (#1537) is named by its label: a
                    // button runs; a drop-down opens its choices, and the rest
                    // of a path walks them.
                    if let Some(i) = labels.first().and_then(|l| menu.toolbar_index(l)) {
                        if menu.toolbar[i].entry.submenu.is_empty() {
                            if labels.len() > 1 {
                                return Err(format!("'{}' has no choices", labels[0]));
                            }
                            app.menu_activate_toolbar(i, window, cx)?;
                        } else {
                            // Resolve the choice before entering, so a bad
                            // path leaves the menu as it was.
                            let sub = &menu.toolbar[i].entry.submenu;
                            let path = match labels.len() > 1 {
                                true => Some(crate::menu::resolve(sub, &labels[1..])?),
                                false => None,
                            };
                            let m = app.menu.as_mut().ok_or("no menu is open")?;
                            if !m.enter_toolbar(i, false) {
                                return Err(format!("toolbar item '{}' is disabled", labels[0]));
                            }
                            if let Some(path) = path {
                                app.menu_activate(&path, window, cx)?;
                            }
                        }
                        return Done::ok(state(app, window, cx));
                    }
                    crate::menu::resolve(&menu.items, &labels)?
                }
            };
            app.menu_activate(&path, window, cx)?;
            Done::ok(state(app, window, cx))
        }
        "menu-close" => {
            app.refuse_under_dialog()?;
            if !app.close_menu() {
                return Err("no menu is open".into());
            }
            cx.notify();
            Done::ok(state(app, window, cx))
        }
        "close-tab" => {
            app.refuse_under_dialog()?;
            let index = match args.get("index") {
                Some(_) => arg_usize(args, "index")?,
                None => app.active,
            };
            if index >= app.tabs.len() {
                return Err(format!("no tab {index}"));
            }
            let answer = match args.get("answer") {
                None => None,
                Some(Json::Str(value)) => Some(match value.as_str() {
                    "save" => crate::close::CloseAnswer::Save,
                    "discard" => crate::close::CloseAnswer::Discard,
                    "cancel" => crate::close::CloseAnswer::Cancel,
                    _ => return Err("'answer' must be save, discard or cancel".into()),
                }),
                Some(_) => return Err("'answer' must be save, discard or cancel".into()),
            };
            let draft_error = app.close_tab_with(index, answer, window, cx);
            let mut reply = state(app, window, cx);
            if let (Json::Obj(fields), Some(e)) = (&mut reply, draft_error) {
                fields.push(("draft_error".into(), Json::Str(e)));
            }
            Done::ok(reply)
        }
        // The same handler as the Backstage rail item, not a synthetic click.
        "backstage-close" => {
            app.refuse_under_dialog()?;
            app.backstage_close(window, cx);
            Done::ok(state(app, window, cx))
        }
        // The window's close button, as `on_window_should_close` runs it
        // outside the harness (#630). The LAST window: with "ask before
        // closing" on and work unsaved, Word's question for each unsaved tab,
        // driven with `dialog-click`; otherwise, or once the last one is
        // answered, a clean exit, and the process ends after the reply. A
        // NON-last window (#587) always asks when something is unsaved —
        // whatever the setting — and on accept leaves the registry: the
        // process keeps running and `window-list` shrinks.
        "close-window" => {
            app.refuse_under_dialog()?;
            let last = windows::is_alone(cx, app.win_id);
            let ask = if last {
                crate::close::CloseAsk::Setting
            } else {
                crate::close::CloseAsk::Force
            };
            if app.window_should_close(ask, window, cx) {
                if last {
                    app.quit_ready = true;
                } else {
                    // gpui's own close machinery is not in this loop — the
                    // verb runs the handler directly — so a non-last window
                    // removes itself, as finish_quit's prompt path does. The
                    // handler already unregistered it and persisted the
                    // survivor; the process keeps running.
                    window.remove_window();
                }
            }
            Done::ok(state_for_reply(app, window, cx))
        }
        "ask-on-close" => {
            let Some(Json::Bool(on)) = args.get("on") else {
                return Err("'on' must be a boolean".into());
            };
            app.set_ask_on_close(*on, cx);
            Done::ok(state(app, window, cx))
        }
        // The Settings AutoRecover interval, in minutes; 0 turns it off.
        "autorecover" => {
            let minutes = u32::try_from(arg_usize(args, "minutes")?)
                .map_err(|_| "'minutes' is too large".to_string())?;
            app.set_autorecover_minutes(minutes, cx);
            Done::ok(state(app, window, cx))
        }
        // Settings' "Keep the last AutoRecovered version if I close without
        // saving" (#613).
        "keep-drafts" => {
            let Some(Json::Bool(on)) = args.get("on") else {
                return Err("'on' must be a boolean".into());
            };
            app.set_keep_drafts(*on, cx);
            Done::ok(state(app, window, cx))
        }
        // Settings' "Allow control by agents (MCP)" (#2327). The harness's
        // own server ignores it: only the setting changes.
        "agent-control" => {
            let Some(Json::Bool(on)) = args.get("on") else {
                return Err("'on' must be a boolean".into());
            };
            app.set_agent_control(*on, window, cx);
            Done::ok(state(app, window, cx))
        }
        // Settings' User name... row (#620): opens its dialog on the active
        // tab's stack, or the app's own with no document open (#1027), which
        // `dialog-set` and `dialog-click` then drive.
        "user-name" => {
            app.open_user_name_dialog()?;
            cx.notify();
            Done::ok(state(app, window, cx))
        }
        // Settings' AutoCorrect Options... (#667): the same opener as the
        // backstage row.
        "autocorrect" => {
            app.open_autocorrect_dialog()?;
            cx.notify();
            Done::ok(state(app, window, cx))
        }
        // Settings' Trusted Documents Clear (#895): the same handler as the
        // backstage button.
        "trusted-clear" => {
            let n = app.clear_trusted(cx)?;
            Done::ok(Json::obj(vec![("cleared", Json::Num(n as f64))]))
        }
        // Recover Unsaved Workbooks' list, re-read (and pruned) as opening
        // the backstage does, newest first.
        "drafts" => {
            let now = std::time::SystemTime::now();
            let drafts = app
                .refresh_drafts(cx)
                .iter()
                .map(|d| {
                    let age = now.duration_since(d.saved).unwrap_or_default();
                    Json::obj(vec![
                        ("name", Json::Str(d.name.clone())),
                        ("path", Json::Str(d.path.display().to_string())),
                        ("age_secs", Json::Num(age.as_secs() as f64)),
                    ])
                })
                .collect();
            cx.notify();
            Done::ok(Json::obj(vec![("drafts", Json::Arr(drafts))]))
        }
        // Open the `index`th draft of a fresh `drafts` listing read-only,
        // through the method a click on its backstage row calls.
        "open-draft" => {
            app.refuse_under_dialog()?;
            let index = arg_usize(args, "index")?;
            let path = app
                .refresh_drafts(cx)
                .get(index)
                .map(|d| d.path.clone())
                .ok_or_else(|| format!("no draft {index}"))?;
            app.open_draft_path(&path, window, cx);
            Done::ok(state(app, window, cx))
        }
        // One AutoRecover tick now, as the timer would run it once the
        // interval is up, so a test need not wait minutes. `wrote` says
        // whether anything was unsaved and so written. Runs even when the
        // setting is off: it is the tick, not the schedule.
        "autorecover-now" => {
            let wrote = app.autorecover_tick(cx);
            cx.notify();
            Done::ok(Json::obj(vec![("wrote", Json::Bool(wrote))]))
        }
        // A foreground ticker (#2195): `times` times, every `every_ms` ms,
        // it updates this view through `AsyncApp`, infallibly, as the
        // gpui-component timer that crashed #2192 did. A tick that comes due
        // while a native dialog's modal loop runs nested in a listener's App
        // borrow panics there, so a case that keeps one armed across Open
        // fails if the picker is ever shown inside a listener again.
        // `harness_task_runs` in the state counts the ticks.
        "arm-task" => {
            match ticker_args(args)? {
                TickerArgs::Stop => app.harness_task = None,
                TickerArgs::Arm { every_ms, times } => {
                    let every = std::time::Duration::from_millis(every_ms);
                    app.harness_task = Some(cx.spawn(async move |this, cx| {
                        for _ in 0..times {
                            cx.background_executor().timer(every).await;
                            // ⚠️ Deliberately the infallible borrow
                            // (`AsyncApp::update_entity`): what it tests.
                            if this
                                .update(cx, |this, _| this.harness_task_runs += 1)
                                .is_err()
                            {
                                return;
                            }
                        }
                    }));
                }
            }
            Done::ok(Json::obj(vec![
                ("armed", Json::Bool(app.harness_task.is_some())),
                ("harness_task_runs", Json::Num(app.harness_task_runs as f64)),
            ]))
        }
        "ping" => Done::ok(Json::obj(vec![
            ("instance", Json::Str(instance_name(true))),
            ("pid", Json::Num(std::process::id() as f64)),
            (
                "config_root",
                Json::Str(crate::config_root().display().to_string()),
            ),
            ("tabs", Json::Num(app.tabs.len() as f64)),
        ])),

        // Open a file, exactly as a path on the command line does, through
        // the one `open_path` every open takes (#610). `mode` is a
        // workbook's open mode (`normal`, `read-only`, `copy`, `repair`).
        // A file already open is reloaded without asking, because `open` is
        // a case's setup; `reopen: "ask"` asks as a person's open does, and
        // the question is a dialog the `dialog-*` verbs answer. A relative
        // `path` resolves against the active tab's folder, as `save-as`'s
        // does, so a case can name the copy `open copy:` made.
        "open" => {
            let raw = arg_str(args, "path")?;
            let path = if Path::new(raw).is_relative() {
                // A relative path has no folder of its own; never the CWD.
                let base = app
                    .tabs
                    .get(app.active)
                    .and_then(|t| t.path.as_deref())
                    .and_then(Path::parent)
                    .ok_or(
                        "the active tab has never been saved, so a relative 'path' has no folder: give an absolute path",
                    )?;
                base.join(raw)
            } else {
                PathBuf::from(raw)
            };
            if !path.is_file() {
                return Err(format!("no such file: {raw}"));
            }
            let mode = match args.get("mode") {
                None => crate::open_mode::OpenMode::Normal,
                Some(Json::Str(m)) => crate::open_mode::OpenMode::parse(m)
                    .ok_or("'mode' must be normal, read-only, copy, repair or recover-text")?,
                Some(_) => return Err("'mode' must be a string".into()),
            };
            let reopen = match args.get("reopen") {
                None => crate::open_mode::Reopen::Always,
                Some(Json::Str(r)) if r == "always" => crate::open_mode::Reopen::Always,
                Some(Json::Str(r)) if r == "ask" => crate::open_mode::Reopen::Ask,
                Some(_) => return Err("'reopen' must be \"always\" or \"ask\"".into()),
            };
            let loaded = app.open_path(&path, mode, reopen)?;
            app.backstage = false;
            app.drop_grid_state();
            app.persist(cx);
            cx.notify();
            // An open tab was only focused, or asked about: nothing was
            // loaded, so its status says something else and is not judged.
            if !loaded {
                return Done::ok(state(app, window, cx));
            }
            // ⚠️ A load that failed still produces a tab. `doc_from_path`
            // substitutes an empty document and records the reason in the
            // tab's status, so the title is still the fixture's file name and
            // nothing else in the reply tells the two apart — the step would
            // be green and every assertion after it would be about a document
            // that was never read. The status is the app's own word for how
            // the load went, so it is what decides.
            match load_failure(app) {
                Some(why) => Err(format!("{raw}: {why}")),
                None => Done::ok(state(app, window, cx)),
            }
        }

        // The Protected View message bar's Enable Editing button (#610),
        // which the harness has no generic way to press.
        "enable-editing" => {
            app.refuse_under_dialog()?;
            if !app.tabs.get(app.active).is_some_and(|t| t.access.protected) {
                return Err("the active tab is not in Protected View".into());
            }
            app.enable_editing(cx);
            Done::ok(state(app, window, cx))
        }
        // The MARKED AS FINAL bar's Edit Anyway (#617).
        "edit-anyway" => {
            app.refuse_under_dialog()?;
            let Some(t) = app.tabs.get(app.active).filter(|t| t.access.marked_final) else {
                return Err("the active document is not marked as final".into());
            };
            if t.access.protected {
                return Err(crate::open_mode::PROTECTED_STATUS.into());
            }
            app.edit_anyway(cx);
            Done::ok(state(app, window, cx))
        }

        // A click on a cell: press, click, release — the three events the
        // pointer delivers, in that order.
        "click-cell" => {
            app.refuse_under_dialog()?;
            let (shift, dbl) = (arg_flag(args, "shift")?, arg_flag(args, "double")?);
            if app.active_is_project() {
                let tab = &mut app.tabs[app.active];
                let crate::Surface::Project(v) = &tab.surface else {
                    return Err("Project is not loaded".into());
                };
                // Rows are drawn rows; the one just below the last is the entry row.
                let target = crate::project_cell_target(args, &v.ed)?;
                if target.col >= crate::COLUMN_COUNT {
                    return Err("Project cell is outside the entry table".into());
                }
                if target.row.is_none() {
                    return Err(
                        "that task is hidden under a collapsed summary or by the AutoFilter; expand or clear the filter to click it"
                            .into(),
                    );
                }
                let count = v.ed.project().tasks.len();
                match target.at {
                    Some(crate::ShownRow::Task(i)) => {
                        crate::project_cell_press(tab, i, target.col, shift);
                        crate::project_cell_click(tab, i, Some(target.col), dbl);
                        crate::project_cell_release(tab);
                    }
                    Some(crate::ShownRow::Entry) => {
                        // The press commits an open entry-row edit, so an
                        // append is visible before the click runs: the click
                        // lands on the new task's row, as the pointer's click
                        // does — its closure resolves the row against the
                        // current task list (see project_row_click).
                        crate::project_cell_press(tab, count, target.col, shift);
                        crate::project_row_click(tab, count, Some(target.col), dbl);
                        crate::project_cell_release(tab);
                    }
                    None => return Err("Project cell is outside the entry table".into()),
                }
                app.refocus(window, cx);
                return Done::ok(state(app, window, cx));
            }
            let cell = cell_arg(args, "cell")?;
            let ctrl = arg_flag(args, "ctrl")?;
            sheet(app)?;
            click_cell(app, cell, shift, ctrl, dbl, window, cx);
            Done::ok(state(app, window, cx))
        }

        // Real pointer input (#545): the events queue on the reply and the
        // pump dispatches them after this borrow ends, so they hit-test
        // exactly like an OS click. `item` is the drift guard for the
        // fill-handle case: which more-tabs item the point landed on.
        "pointer-click" => {
            one_pointer_target(args)?;
            let button = pointer_button(args)?;
            // A field of the open dialog: where a person clicks it, a number
            // of pixels `x` in from its left edge (its middle without one).
            // A tab, a button or a whole control row of the open dialog
            // (#1029): the dialog's tab strip, a child's Options... button, a
            // dropdown.
            let probe = [
                ("dialog-tab", "a tab label"),
                ("dialog-button", "a button label"),
                ("dialog-control", "a control name"),
                // A date combo's calendar part (#1536): `button:<field>`,
                // `prev:<field>`, `next:<field>`, `day:<field>:<n>`.
                ("dialog-calendar", "a calendar part"),
                // An editable grid's cell, `name[row].column` with the
                // column's heading in lower case, or a narrowed combo
                // list's item `name[suggest].<n>` (#1536).
                ("dialog-cell", "a grid cell"),
                // A richtext's toolbar button (#1557), `<field>:<tool>` with
                // the tool one of bold, italic, left, center, right, bullets.
                ("dialog-richtool", "a richtext toolbar button"),
            ]
            .into_iter()
            .find_map(|(key, what)| args.get(key).map(|v| (key, what, v)));
            if let Some((key, what, v)) = probe {
                let name = v
                    .as_str()
                    .ok_or_else(|| format!("'{key}' must be {what}"))?;
                let p = dialog_probe_point(app, key, name)?;
                let mut done = Done::ok(Json::obj(vec![
                    ("x", Json::Num(f64::from(p.x))),
                    ("y", Json::Num(f64::from(p.y))),
                ]))?;
                done.input = click_events(p);
                return Ok(done);
            }
            // A registered input outside the dialogs (#1029): where it is
            // drawn, or a double-click on the active cell for the in-cell
            // editor (#1200). A Find bar field takes `x`, pixels in from its
            // text's left edge, where the press places the caret (#2116).
            if let Some(input) = args.get("input") {
                let id = input.as_str().ok_or("'input' must be an input id")?;
                app.refuse_under_dialog()?;
                let press = match field_num(args, "x")? {
                    Some(x) => crate::inputs::press_at_x(app, id, x as f32, cx)?,
                    None => crate::inputs::press(app, id, cx)?,
                };
                let p = press.at;
                let mut done = Done::ok(Json::obj(vec![
                    ("x", Json::Num(f64::from(p.x))),
                    ("y", Json::Num(f64::from(p.y))),
                    ("clicks", Json::Num(if press.double { 2.0 } else { 1.0 })),
                ]))?;
                done.input = if press.double {
                    double_click_events(p)
                } else {
                    click_events(p)
                };
                return Ok(done);
            }
            // A part of the Help tab (#1855): `back`, `forward`,
            // `contents:<page>`, `hit:<n>` or `link:<n>` (`help-read`'s
            // numbering).
            if let Some(part) = args.get("help") {
                let part = part
                    .as_str()
                    .ok_or("'help' must be back, forward, contents:<page>, hit:<n> or link:<n>")?;
                app.refuse_under_dialog()?;
                app.active_help()
                    .ok_or("the active tab is not a Help tab")?;
                let p = app
                    .probes
                    .borrow()
                    .on_screen(&format!("help-{part}"))
                    .ok_or_else(|| format!("the Help tab draws no '{part}'"))?
                    .center();
                let mut done = Done::ok(Json::obj(vec![
                    ("x", Json::Num(f64::from(p.x))),
                    ("y", Json::Num(f64::from(p.y))),
                ]))?;
                done.input = click_events(p);
                return Ok(done);
            }
            if let Some(field) = args.get("dialog-field") {
                let name = field
                    .as_str()
                    .ok_or("'dialog-field' must be a field name")?;
                let p =
                    dialog_field_point(app, name, field_num(args, "x")?, field_num(args, "y")?)?;
                let mut done = Done::ok(Json::obj(vec![
                    ("x", Json::Num(f64::from(p.x))),
                    ("y", Json::Num(f64::from(p.y))),
                ]))?;
                done.input = click_events(p);
                return Ok(done);
            }
            app.refuse_under_dialog()?;
            let p = match (args.get("region"), args.get("at")) {
                (Some(region), None) => {
                    let name = region.as_str().ok_or("'region' must be a region name")?;
                    region_point(app, name, window, cx)?
                }
                (None, Some(at)) => match at.as_str() {
                    Some("fill-handle") => fill_handle_point(app)?,
                    // Backstage's Settings row for the User name dialog.
                    Some("user-name-row") => app
                        .probes
                        .borrow()
                        .on_screen("bs-user-name")
                        .ok_or("the User name row is not drawn: open File (backstage) first")?
                        .center(),
                    // Its Theme row (#1473).
                    Some("theme-row") => app
                        .probes
                        .borrow()
                        .on_screen("bs-theme")
                        .ok_or("the Theme row is not drawn: open File (backstage) first")?
                        .center(),
                    // Its Edit Custom Lists… row (#1029).
                    Some("custom-lists-row") => app
                        .probes
                        .borrow()
                        .on_screen("bs-custom-lists")
                        .ok_or(
                            "the Edit Custom Lists row is not drawn: open File (backstage) first",
                        )?
                        .center(),
                    // The sheet Find bar's Replace and All buttons (#1200),
                    // which Alt+R and Alt+A also press (#1342).
                    Some(at @ ("sheet-replace-button" | "sheet-replace-all-button")) => {
                        let probe = if at == "sheet-replace-button" {
                            "sf-rep"
                        } else {
                            "sf-all"
                        };
                        app.probes
                            .borrow()
                            .on_screen(probe)
                            .ok_or("the Find bar is not drawn: open it first (Ctrl+F)")?
                            .center()
                    }
                    // The document Find bar's Replace and All buttons
                    // (#1201), which no key presses either.
                    Some(at @ ("doc-replace-button" | "doc-replace-all-button")) => {
                        active_doc(app)?;
                        let probe = if at == "doc-replace-button" {
                            "df-rep"
                        } else {
                            "df-all"
                        };
                        app.probes
                            .borrow()
                            .on_screen(probe)
                            .ok_or("the Find bar is not drawn: open it first (Ctrl+F)")?
                            .center()
                    }
                    Some(other) => {
                        return Err(format!(
                            "unknown pointer target '{other}' (fill-handle, user-name-row, theme-row, custom-lists-row, sheet-replace-button, sheet-replace-all-button, doc-replace-button, doc-replace-all-button)"
                        ));
                    }
                    None => return Err("'at' must be a string".into()),
                },
                // Both at once is refused by `one_pointer_target` above.
                _ => return Err("pointer-click needs 'region' or 'at'".into()),
            };
            let mut done = Done::ok(Json::obj(vec![
                ("x", Json::Num(f64::from(p.x))),
                ("y", Json::Num(f64::from(p.y))),
                (
                    "item",
                    Json::Num(item_at_point(&app.probes.borrow(), p) as f64),
                ),
            ]))?;
            // `"double": true` is a double-click (a heading edge's Best Fit).
            done.input = if arg_flag(args, "double")? && button == MouseButton::Left {
                double_click_events(p)
            } else {
                click_events_with(p, button)
            };
            // `"ctrl": true` holds Control over the press and release (#1873:
            // Ctrl+click on a hyperlink).
            if arg_flag(args, "ctrl")? {
                with_control(&mut done.input);
            }
            Ok(done)
        }
        // Select the cell whose fill-handle point lies inside a probe's drawn
        // bounds, inset by `inset` px on every edge (FIX r5 of #1149): the
        // more-tabs case reads where the list landed instead of naming a
        // cell tuned to one platform's title bar. A `probe` ending in `*`
        // takes every drawn probe it starts, e.g. each more-tabs item: rows
        // and items differ in height, so a row line can miss one item's
        // inset band but not every item's. Only cells of `within` that are
        // fully on screen count, so a case can snapshot them all. The
        // selection is set as a click's would be, without the click, so the
        // open list stays open and the grid does not scroll. No fit is a
        // refusal that gives the bounds and the nearest corner.
        "fill-handle-into" => {
            app.refuse_under_dialog()?;
            let name = arg_str(args, "probe")?;
            let inset = args
                .get("inset")
                .and_then(Json::as_f64)
                .filter(|n| *n >= 0.0)
                .ok_or("'inset' must be a number of logical pixels, 0 or more")?
                as f32;
            let within = arg_str(args, "within")?;
            let (r0, c0, r1, c1) = parse_range_name(within.trim())
                .ok_or_else(|| format!("'within' must be a range like A1:Z40, not '{within}'"))?;
            if u64::from(r1 - r0 + 1) * u64::from(c1 - c0 + 1) > 4000 {
                return Err(format!(
                    "'within' {within} is too large; keep it to 4000 cells"
                ));
            }
            // `except` names probes a wildcard skips, e.g. the active tab's
            // own item, whose click would leave the same tab active.
            let except: Vec<&str> = match args.get("except") {
                None => Vec::new(),
                Some(Json::Arr(items)) => items
                    .iter()
                    .map(|v| v.as_str().ok_or("'except' must be an array of probe names"))
                    .collect::<Result<_, _>>()?,
                Some(_) => return Err("'except' must be an array of probe names".into()),
            };
            // The probes, in drawn order, with their bounds inset.
            let raw: Vec<(String, Bounds<Pixels>)> = {
                let probes = app.probes.borrow();
                match name.strip_suffix('*') {
                    Some(prefix) => probes
                        .on_screen_frame()
                        .iter()
                        .filter(|(n, _)| n.starts_with(prefix) && !except.contains(&n.as_str()))
                        .cloned()
                        .collect(),
                    None => probes
                        .on_screen(name)
                        .map(|b| vec![(name.to_string(), b)])
                        .unwrap_or_default(),
                }
            };
            if raw.is_empty() {
                return Err(format!("'{name}' is not drawn"));
            }
            let targets: Vec<Bounds<Pixels>> = raw
                .iter()
                .map(|(_, b)| {
                    Bounds::new(
                        point(b.origin.x + px(inset), b.origin.y + px(inset)),
                        size(
                            (b.size.width - px(2. * inset)).max(px(0.)),
                            (b.size.height - px(2. * inset)).max(px(0.)),
                        ),
                    )
                })
                .collect();
            let rect = |b: &Bounds<Pixels>| {
                format!(
                    "x {} y {} w {} h {}",
                    f32::from(b.origin.x),
                    f32::from(b.origin.y),
                    f32::from(b.size.width),
                    f32::from(b.size.height)
                )
            };
            sheet(app)?;
            let mut corners = Vec::new();
            for r in r0..=r1 {
                for c in c0..=c1 {
                    if let Ok(b) = app.cells_bounds((r, c), (r, c)) {
                        corners.push(((r, c), b.bottom_right()));
                    }
                }
            }
            let pick = pick_fill_corner(&targets, &corners).map_err(|nearest| {
                // The item a wildcard's nearest miss missed, with its bounds;
                // one named probe's are given below.
                let missed = |t: usize| match raw.len() {
                    1 => String::new(),
                    _ => format!(
                        " from '{}' ({}; inset {inset}: {})",
                        raw[t].0,
                        rect(&raw[t].1),
                        rect(&targets[t])
                    ),
                };
                let near = match nearest {
                    Some(f) => format!(
                        "the nearest is {}'s at ({}, {}), {:.1} px away{}",
                        cell_name(f.cell.0, f.cell.1),
                        f32::from(f.at.x),
                        f32::from(f.at.y),
                        f.off,
                        missed(f.target)
                    ),
                    None => format!("no cell of {within} is on screen"),
                };
                let what = match raw.as_slice() {
                    [(n, b)] => {
                        format!("'{n}' ({}; inset {inset}: {})", rect(b), rect(&targets[0]))
                    }
                    _ => format!("any of the {} '{name}' probes", raw.len()),
                };
                format!("no fill-handle point of {within} lies inside {what}; {near}")
            })?;
            let ((r, c), p) = (pick.cell, pick.at);
            let open = app.tab_more_open;
            app.select_cell(r, c, cx);
            // Check what the click will press: the handle of the selection
            // the app now holds, with the list as open as it was.
            let got = fill_handle_point(app)?;
            if got != p || app.tab_more_open != open {
                return Err(format!(
                    "selecting {} moved its fill handle to ({}, {}) or changed the more-tabs list",
                    cell_name(r, c),
                    f32::from(got.x),
                    f32::from(got.y)
                ));
            }
            Done::ok(Json::obj(vec![
                ("cell", Json::Str(cell_name(r, c))),
                ("x", Json::Num(f64::from(p.x))),
                ("y", Json::Num(f64::from(p.y))),
                ("probe", Json::Str(raw[pick.target].0.clone())),
                // As `pointer-click` reports it: the more-tabs item under
                // the point, or -1.
                (
                    "item",
                    Json::Num(item_at_point(&app.probes.borrow(), p) as f64),
                ),
            ]))
        }
        // A real wheel turn over a region (#1028), dispatched like the click.
        "pointer-wheel" => {
            app.refuse_under_dialog()?;
            let name = arg_str(args, "region")?;
            let dy = args
                .get("dy")
                .and_then(Json::as_f64)
                .ok_or("'dy' must be a number of logical pixels")? as f32;
            let p = region_point(app, name, window, cx)?;
            let mut done = Done::ok(Json::obj(vec![
                ("x", Json::Num(f64::from(p.x))),
                ("y", Json::Num(f64::from(p.y))),
                ("dy", Json::Num(f64::from(dy))),
            ]))?;
            done.input = wheel_events(
                p,
                dy,
                args.get("ctrl").and_then(Json::as_bool).unwrap_or(false),
                args.get("shift").and_then(Json::as_bool).unwrap_or(false),
            );
            Ok(done)
        }
        // Switch the File screen's page (#1028): `new`, `info` and `export`
        // (a document tab only) and `account` call the rail's handler; `open` is a setup shortcut for
        // the default page, which the user reaches by closing and reopening
        // File (the rail's Open… opens a file picker).
        "backstage-page" => {
            if !app.backstage {
                return Err("the File screen is not open (backstage open)".into());
            }
            app.refuse_under_dialog()?;
            match arg_str(args, "page")? {
                "new" => app.backstage_rail_action(crate::BackstageRailAction::New, window, cx),
                "info" => {
                    if !app.active_is_doc() {
                        return Err("the Info page is for a document tab".into());
                    }
                    app.backstage_rail_action(crate::BackstageRailAction::Info, window, cx)
                }
                "account" => app.open_account(cx),
                "export" => {
                    if app.active_kind_is_pdf() {
                        app.backstage_rail_action(crate::BackstageRailAction::PdfExport, window, cx)
                    } else if !app.active_is_doc() {
                        return Err("the Export page is for a document or PDF tab".into());
                    } else {
                        app.backstage_rail_action(crate::BackstageRailAction::ExportDoc, window, cx)
                    }
                }
                "open" => app.show_backstage_open_page(),
                // The rail's Close item (#806: with no tab it does nothing).
                "close" => app.backstage_rail_action(crate::BackstageRailAction::Close, window, cx),
                _ => {
                    return Err("'page' must be new, info, account, export, open or close".into());
                }
            }
            Done::ok(backstage_layout_json(app, cx))
        }
        // The File screen's scroll state (#1028), read from the content and
        // rail scroll handles: their bounds, max offset and offset, as of the
        // last drawn frame.
        "backstage-layout" => {
            if !app.backstage {
                return Err("the File screen is not open (backstage open)".into());
            }
            Done::ok(backstage_layout_json(app, cx))
        }
        // The recent files (#1194), read from the store as it is now, not
        // from the Backstage's copy: what the next Backstage will show.
        "recent-files" => Done::ok(recent_files_json(
            &crate::recent_files::list(&crate::config_root()),
            app.recent_message.as_deref(),
        )),
        // A click on the Open page's Recent row `index` (#1194), counted in
        // the store as it is now; the click itself carries the row's path.
        "recent-open" => {
            if !app.backstage {
                return Err("the File screen is not open (backstage open)".into());
            }
            app.refuse_under_dialog()?;
            let i = arg_usize(args, "index")?;
            let files = crate::recent_files::list(&crate::config_root());
            let path = files.get(i).ok_or(format!("no recent file {i}"))?;
            app.open_recent(path, cx);
            Done::ok(state(app, window, cx))
        }
        "pointer-drag" => {
            app.refuse_under_dialog()?;
            let from_name = arg_str(args, "from")?;
            let to_name = arg_str(args, "to")?;
            let from = region_point(app, from_name, window, cx)?;
            let to = region_point(app, to_name, window, cx)?;
            let to = match drag_offset(args)? {
                Some((dx, dy)) => point(px(f32::from(to.x) + dx), px(f32::from(to.y) + dy)),
                None => to,
            };
            let path = pointer_drag_path(from, to);
            let mut done = Done::ok(Json::obj(vec![
                (
                    "from",
                    Json::Arr(vec![
                        Json::Num(f64::from(from.x)),
                        Json::Num(f64::from(from.y)),
                    ]),
                ),
                (
                    "to",
                    Json::Arr(vec![Json::Num(f64::from(to.x)), Json::Num(f64::from(to.y))]),
                ),
            ]))?;
            done.input = drag_events(&path);
            Ok(done)
        }

        // A bare pointer move with no button held, as the hover between
        // gestures: `to` names a region, as for pointer-drag. Drives the
        // move handlers exactly like a real hover: it pins that they answer
        // a held left button and never plain hover (a Project range extends
        // on a drag's move, not on a hover).
        "pointer-move" => {
            let to = region_point(app, arg_str(args, "to")?, window, cx)?;
            let mut done = Done::ok(Json::obj(vec![(
                "to",
                Json::Arr(vec![Json::Num(f64::from(to.x)), Json::Num(f64::from(to.y))]),
            )]))?;
            done.input = vec![mouse_move(to, None)];
            Ok(done)
        }

        // The pointer leaves the window (#1869): a `MouseExited`, as a
        // platform sends when the pointer crosses the window's edge. gpui
        // keeps its last position; the suite's F1 then finds no ribbon
        // command under it. It aims at nothing, so it hit-tests no frame.
        "pointer-leave" => {
            let mut done = Done::ok(Json::obj(vec![]))?;
            done.input = vec![PlatformInput::MouseExited(gpui::MouseExitEvent {
                position: window.mouse_position(),
                pressed_button: None,
                modifiers: Modifiers::default(),
            })];
            Ok(done)
        }

        // Mailings ▸ Select Recipients ▸ Use an Existing List… without the
        // native file dialog (#628): the path goes to the same attach the
        // dialog's answer feeds. A relative path resolves against the tab's
        // folder.
        "mail-attach" => {
            app.refuse_under_dialog()?;
            let raw = match args.get("path") {
                Some(Json::Str(path)) => path.as_str(),
                Some(_) => return Err("'path' must be a string".into()),
                None => return Err("mail-attach needs a 'path'".into()),
            };
            let tab = app.tabs.get_mut(app.active).ok_or("no tab is open")?;
            // Attaching a data source changes what the document saves (#633).
            if tab.access.locked() {
                return Err(tab.access.locked_status().into());
            }
            if tab.kind != crate::Kind::Docx {
                return Err("mail-attach needs a Word document".into());
            }
            let path = match tab.path.as_deref().and_then(Path::parent) {
                Some(base) if Path::new(raw).is_relative() => base.join(raw),
                _ => PathBuf::from(raw),
            };
            crate::mailings_tab::attach(tab, &path)?;
            let r = tab.mail.recipients.as_ref().expect("just attached");
            Done::ok(Json::obj(vec![
                ("rows", Json::Num(r.rows.len() as f64)),
                (
                    "columns",
                    Json::Arr(r.headers.iter().cloned().map(Json::Str).collect()),
                ),
                ("status", Json::Str(tab.status.to_string())),
            ]))
        }

        // Header & Footer › Pictures... without the native file dialog
        // (#768): the path goes to the same insert the dialog's answer
        // feeds, at the caret of the open header or footer. A relative path
        // resolves against the tab's folder.
        "hf-insert-picture" => {
            app.refuse_under_dialog()?;
            let raw = match args.get("path") {
                Some(Json::Str(path)) => path.as_str(),
                Some(_) => return Err("'path' must be a string".into()),
                None => return Err("hf-insert-picture needs a 'path'".into()),
            };
            let tab = app.tabs.get(app.active).ok_or("no tab is open")?;
            if tab.hf_edit.is_none() {
                return Err("hf-insert-picture needs a header or footer open".into());
            }
            let path = match tab.path.as_deref().and_then(Path::parent) {
                Some(base) if Path::new(raw).is_relative() => base.join(raw),
                _ => PathBuf::from(raw),
            };
            let inserted = app.insert_hf_picture(&path, window, cx);
            let status = app
                .tabs
                .get(app.active)
                .map(|t| t.status.to_string())
                .unwrap_or_default();
            if !inserted {
                return Err(status);
            }
            Done::ok(Json::obj(vec![("status", Json::Str(status))]))
        }

        // File > New's Personal templates (#636): a new, untitled document
        // from the template at `path`, as clicking it does.
        "new-from-template" => {
            app.refuse_under_dialog()?;
            // A relative path resolves against the active file's folder, as
            // `open`'s does; one with no folder is refused, never the CWD.
            let raw = Path::new(arg_str(args, "path")?.trim());
            let path = if raw.is_relative() {
                app.tabs
                    .get(app.active)
                    .and_then(|t| t.path.as_deref())
                    .and_then(Path::parent)
                    .ok_or(
                        "the active tab has never been saved, so a relative 'path' has no folder: give an absolute path",
                    )?
                    .join(raw)
            } else {
                raw.to_path_buf()
            };
            app.new_from_template(&path, window, cx)?;
            let tab = &app.tabs[app.active];
            Done::ok(Json::obj(vec![
                (
                    "path",
                    str_or_null(tab.path.as_ref().map(|p| p.display().to_string())),
                ),
                ("title", Json::Str(tab.title.to_string())),
                ("dirty", Json::Bool(tab.dirty)),
                ("status", Json::Str(tab.status.to_string())),
            ]))
        }
        // Save As without the native dialog (#699), which a harness instance
        // must never open (its modal loop stops the control pump). The target
        // the dialog would have answered with goes to the same save functions
        // its answer feeds; success is what they return.
        "save-as" => {
            app.refuse_under_dialog()?;
            let raw = match args.get("path") {
                Some(Json::Str(path)) => path.as_str(),
                Some(_) => return Err("'path' must be a string".into()),
                None => return Err("save-as needs a 'path'".into()),
            };
            let format = match args.get("format") {
                None => None,
                Some(Json::Str(f)) => Some(f.as_str()),
                Some(_) => return Err("'format' must be a string".into()),
            };
            let overwrite = arg_flag(args, "overwrite")?;
            let tab = app.tabs.get(app.active).ok_or("no tab is open")?;
            let base = tab.path.as_deref().and_then(Path::parent);
            // A PDF tab is saved as a PDF (#2255), by its worker: the reply
            // says it is on its way (`pdf-read until_idle` waits for it).
            if tab.kind == crate::Kind::Pdf {
                // `save_as_target`'s refusals for a path, the same words.
                if raw.trim().is_empty() {
                    return Err("save-as needs a non-empty 'path'".into());
                }
                let given = PathBuf::from(raw.trim());
                let target = match base {
                    _ if given.is_absolute() => given,
                    Some(b) => b.join(given),
                    None => {
                        return Err("this tab has never been saved, so a relative 'path' has no folder: give an absolute path".into());
                    }
                };
                // An export waiting for its file (#2258): this names it, as
                // the Save dialog would.
                // The name is checked before the export is taken: a refusal
                // keeps it waiting (#2258 r1).
                if let Some(waiting) = app.active_pdf().and_then(|v| v.export_waiting.clone()) {
                    let (target, _) = crate::pdf_view::print::export_target(target, &waiting)?;
                    if target.exists() && !overwrite {
                        return Err(format!(
                            "{} already exists; pass \"overwrite\": true to replace it",
                            target.display()
                        ));
                    }
                    let Some(export) = app.active_pdf_mut().and_then(|v| v.export_waiting.take())
                    else {
                        return Err("the export is no longer waiting".into());
                    };
                    let kind = export.extension();
                    app.pdf_export_to(export, target.clone())?;
                    cx.notify();
                    let tab = &app.tabs[app.active];
                    return Done::ok(Json::obj(vec![
                        ("path", Json::Str(target.display().to_string())),
                        ("queued", Json::Bool(true)),
                        ("export", Json::Str(kind.into())),
                        ("status", Json::Str(tab.status.to_string())),
                    ]));
                }
                let target = crate::pdf_view::host::pdf_save_as_target(target)?;
                if target.exists() && !overwrite {
                    return Err(format!(
                        "{} already exists; pass \"overwrite\": true to replace it",
                        target.display()
                    ));
                }
                let after = app.save_pdf_then(Some(target.clone()), crate::no_after(), window, cx);
                let queued = after.is_none();
                app.run_after(after, window, cx);
                let tab = &app.tabs[app.active];
                return Done::ok(Json::obj(vec![
                    ("path", Json::Str(target.display().to_string())),
                    ("queued", Json::Bool(queued)),
                    ("status", Json::Str(tab.status.to_string())),
                ]));
            }
            let (target, written) = save_as_target(
                tab.kind,
                base,
                tab.path.as_deref(),
                raw,
                format,
                crate::doc_html_save_allowed(tab),
            )?;
            // The dialog asks before replacing a file; a case says so up front.
            if target.exists() && !overwrite {
                return Err(format!(
                    "{} already exists; pass \"overwrite\": true to replace it",
                    target.display()
                ));
            }
            let saved = match tab.kind {
                crate::Kind::Xlsx => app.save_sheet_as(&target, window, cx),
                crate::Kind::Project => app.save_project_to(&target, window, cx).is_ok(),
                _ => app.save_doc_to(Some(target.clone()), window, cx),
            };
            let tab = &app.tabs[app.active];
            if !saved {
                return Err(tab.status.to_string());
            }
            Done::ok(Json::obj(vec![
                (
                    "path",
                    str_or_null(tab.path.as_ref().map(|p| p.display().to_string())),
                ),
                ("format", Json::Str(written.into())),
                ("title", Json::Str(tab.title.to_string())),
                ("dirty", Json::Bool(tab.dirty)),
                ("status", Json::Str(tab.status.to_string())),
            ]))
        }

        // What the Save As dialog would list for the active tab, which a
        // harness instance never opens: `count`, `default` (the extension of
        // the type it opens on, its first) and each type's `label` and
        // `extensions` in the dialog's order. A read.
        "save-types" => {
            let tab = app.tabs.get(app.active).ok_or("no tab is open")?;
            let types = save_types(
                tab.kind,
                crate::doc_html_save_allowed(tab),
                tab.path.as_deref(),
            )?;
            let default = types.first().and_then(|(_, exts)| exts.first().copied());
            Done::ok(Json::obj(vec![
                ("count", Json::Num(types.len() as f64)),
                ("default", str_or_null(default.map(String::from))),
                (
                    "types",
                    Json::Arr(
                        types
                            .into_iter()
                            .map(|(label, exts)| {
                                Json::obj(vec![
                                    ("label", Json::Str(label.into())),
                                    (
                                        "extensions",
                                        Json::Arr(
                                            exts.into_iter().map(|e| Json::Str(e.into())).collect(),
                                        ),
                                    ),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ]))
        }

        // The fill handle (#699): the handle's own press, one move per cell
        // crossed, the release — what a pointer dragging the handle does. The
        // `drag` verb presses the grid instead, so it sweeps a selection.
        "fill-drag" => {
            app.refuse_under_dialog()?;
            // #668: `option` picks an Auto Fill Options kind after the fill,
            // `ctrl` holds Ctrl, `right` drags with the right button (its
            // menu is open in the reply), `double` double-clicks the handle.
            let option = match args.get("option") {
                Some(_) => {
                    let name = arg_str(args, "option")?;
                    Some(gridcore::edit::FillKind::from_label(name).ok_or_else(|| {
                        format!("no Auto Fill Options kind '{name}' (copy, series, formats, values, days, weekdays, months, years, linear, growth)")
                    })?)
                }
                None => None,
            };
            let (ctrl, right, double) = (
                arg_flag(args, "ctrl")?,
                arg_flag(args, "right")?,
                arg_flag(args, "double")?,
            );
            if let Some(why) = fill_flags_refusal(option.is_some(), ctrl, right, double) {
                return Err(why.into());
            }
            let to = if double {
                (0, 0)
            } else {
                cell_arg(args, "to")?
            };
            let from = match args.get("from") {
                Some(_) => Some(range_arg(args, "from")?),
                None => None,
            };
            sheet(app)?;
            // Refuse before `from` moves anything: a click would land in an
            // open edit or a pointing reference rather than select cells.
            fill_press_refusal(
                app.backstage,
                app.tab_more_open,
                app.fill_handle_hidden_reason(),
                from.is_some(),
            )?;
            if let Some((start, end)) = from {
                click_cell(app, start, false, false, false, window, cx);
                if end != start {
                    click_cell(app, end, true, false, false, window, cx);
                }
            }
            fill_press_refusal(
                app.backstage,
                app.tab_more_open,
                app.fill_handle_hidden_reason(),
                false,
            )?;
            let src = sheet(app)?.range();
            if double {
                app.sheet_fill_double(cx);
                let after = sheet(app)?.range();
                // The Auto Fill Options button a double-click's fill leaves
                // too; with nothing filled there is none to pick from.
                if let Some(kind) = option {
                    if after == src {
                        return Err(
                            "'option' has no fill to change: the double-click filled nothing"
                                .into(),
                        );
                    }
                    app.sheet_fill_as(kind, cx);
                }
                let mut reply = state(app, window, cx);
                if let Json::Obj(fields) = &mut reply {
                    let filled = (after != src).then(|| a1_range(after));
                    fields.push(("filled".into(), str_or_null(filled)));
                }
                return Done::ok(reply);
            }
            // Pressed and moved as the handle's and the cells' own handlers
            // press and move: a right press, and Ctrl held in each move.
            if right {
                app.sheet_fill_start_right(cx);
            } else {
                app.sheet_fill_start(cx);
            }
            if app.sheet_fill.is_none() {
                let locked = app
                    .tabs
                    .get(app.active)
                    .map(|t| t.access)
                    .filter(|a| a.locked());
                return Err(if let Some(access) = locked {
                    format!("the fill did not arm: {}", access.locked_status())
                } else if app.sheet_protected() {
                    "the fill did not arm: the sheet is protected".into()
                } else {
                    "the fill did not arm: another gesture is in flight".into()
                });
            }
            for (r, c) in drag_path((src.2, src.3), to) {
                if right {
                    app.sheet_fill_over(r, c, cx);
                } else {
                    app.grid_left_drag_over(r, c, ctrl, cx);
                }
            }
            if right {
                app.last_pointer = menu_point(app, window, None, |b| b.center());
                app.sheet_fill_end(cx);
                return Done::ok(crate::menu::read_json(app.menu.as_ref()));
            }
            app.grid_release(cx);
            if let Some(kind) = option {
                app.sheet_fill_as(kind, cx);
            }
            let after = sheet(app)?.range();
            let mut reply = state(app, window, cx);
            if let Json::Obj(fields) = &mut reply {
                let filled = (after != src).then(|| a1_range(after));
                fields.push(("filled".into(), str_or_null(filled)));
            }
            Done::ok(reply)
        }

        // A drag of the selection by its border (#670): select `from` (a
        // cell or range; the selection as it is when absent), grab its
        // top-left, and drop it with its top-left on `to`. `ctrl` copies;
        // `right` opens the drop menu, whose `choice` (a label) is then
        // clicked; `replace` answers the "There's already data here"
        // question (left open when absent).
        "border-drag" => {
            app.refuse_under_dialog()?;
            let to = cell_arg(args, "to")?;
            let (ctrl, right) = (arg_flag(args, "ctrl")?, arg_flag(args, "right")?);
            let choice = match args.get("choice") {
                Some(_) => {
                    let label = arg_str(args, "choice")?;
                    Some(crate::sheet_menus::DropChoice::from_label(label).ok_or_else(|| {
                        format!("no drop choice '{label}' (Move Here, Copy Here, Copy Here as Values Only, Copy Here as Formats Only, Link Here, Cancel)")
                    })?)
                }
                None => None,
            };
            if choice.is_some() && !right {
                return Err("'choice' is the right-drag menu's; add \"right\": true".into());
            }
            if args.get("from").is_some() {
                let (start, end) = range_arg(args, "from")?;
                sheet(app)?;
                click_cell(app, start, false, false, false, window, cx);
                if end != start {
                    click_cell(app, end, true, false, false, window, cx);
                }
            }
            let (r0, c0, _, _) = sheet(app)?.range();
            app.border_drag_start((r0, c0), right, cx);
            if app.drops.border_drag.is_none() {
                return Err(format!(
                    "the drag did not start: {}",
                    app.tabs
                        .get(app.active)
                        .map(|t| t.status.to_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "another gesture is in flight".into())
                ));
            }
            app.border_drag_over(to, ctrl, cx);
            app.last_pointer = menu_point(app, window, None, |b| b.center());
            app.border_drag_end(cx);
            if right {
                match choice {
                    Some(choice) => app.border_drop_choice(choice, cx),
                    None => return Done::ok(crate::menu::read_json(app.menu.as_ref())),
                }
            }
            match args.get("replace") {
                Some(Json::Bool(yes)) => {
                    let asked = app
                        .active_dialogs()
                        .and_then(|d| d.top())
                        .is_some_and(|d| d.owner == crate::dialog::DialogOwner::DropReplace);
                    if !asked {
                        return Err("the drop asked nothing; leave out 'replace'".into());
                    }
                    app.dialog_press(if *yes { "OK" } else { "Cancel" }, window, cx)?;
                }
                Some(_) => return Err("'replace' must be true or false".into()),
                None => {}
            }
            Done::ok(state(app, window, cx))
        }

        // The Office Clipboard pane (#669): `read` (the default), `open`,
        // `close`, `paste` item `index`, `paste-all`, `clear-all`, `delete`
        // item `index`. The same handler the pane's buttons call.
        "office-clipboard" => {
            let action = args.get_str("action").unwrap_or("read");
            if action != "read" {
                app.refuse_under_dialog()?;
                sheet(app)?;
                let index = match args.get("index") {
                    Some(_) => Some(arg_usize(args, "index")?),
                    None => None,
                };
                app.office_clip_act(action, index, cx)?;
            }
            Done::ok(Json::obj(vec![
                ("open", Json::Bool(app.office_clip.open)),
                (
                    "items",
                    Json::Arr(
                        app.office_clip
                            .items
                            .iter()
                            .map(|t| Json::Str(t.clone()))
                            .collect(),
                    ),
                ),
                ("state", state(app, window, cx)),
            ]))
        }
        // The clipboard (#699). A harness instance has a private one (it starts
        // empty and never touches the OS clipboard); `write` puts text on it
        // as another app's copy would, with an optional `rtf` (#1074) and
        // `html` table (#1248) beside it as a rich copy has. Copy, cut and paste are the app's own keys
        // and buttons (`key ctrl+c`, `ribbon-click`), not a second route.
        "clipboard" => {
            match arg_str(args, "action")? {
                "read" => {}
                "write" => {
                    let text = arg_str(args, "text")?.to_string();
                    let rtf = match args.get("rtf") {
                        None | Some(Json::Null) => None,
                        Some(Json::Str(rtf)) => Some(rtf.clone()),
                        Some(_) => return Err("'rtf' must be a string".into()),
                    };
                    let html = match args.get("html") {
                        None | Some(Json::Null) => None,
                        Some(Json::Str(html)) => Some(html.clone()),
                        Some(_) => return Err("'html' must be a string".into()),
                    };
                    // Another app's picture beside the text (#1953).
                    let image = match args.get("image_hex") {
                        None | Some(Json::Null) => None,
                        Some(Json::Str(hex)) => Some(hex_bytes(hex, "image_hex")?),
                        Some(_) => return Err("'image_hex' must be a string".into()),
                    };
                    app.clipboard_write(text.clone(), cx);
                    if let Some(rtf) = rtf {
                        app.clipboard_write_rtf(rtf, &text);
                    }
                    if let Some(html) = html {
                        app.clipboard_write_html(html, &text);
                    }
                    if let Some(image) = image {
                        app.clipboard.write_private_image(image);
                    }
                }
                "paste-special" => {
                    return Err(
                        "clipboard does not paste special: press the app's own key (key ctrl+alt+v) or menu-click Paste Special… on the Paste menu, in a sheet or a document"
                            .into(),
                    );
                }
                action @ ("copy" | "cut" | "paste") => {
                    return Err(format!(
                        "clipboard does not {action}: press the app's own key (key ctrl+c, ctrl+x, ctrl+v) or ribbon-click its button"
                    ));
                }
                other => {
                    return Err(format!(
                        "unknown clipboard action '{other}' (read, write, paste-special)"
                    ));
                }
            }
            Done::ok(clipboard_json(app, cx))
        }

        // A drag: the press plants the anchor, each cell crossed is a move, the
        // release commits whatever the moves armed. On a Project tab the ends
        // are entry-table cells, as for `click-cell`.
        "drag" => {
            app.refuse_under_dialog()?;
            let (from, to) = drag_args(args)?;
            let ctrl = arg_flag(args, "ctrl")?;
            if app.active_is_project() {
                let tab = &mut app.tabs[app.active];
                let (from_i, path) = {
                    let crate::Surface::Project(v) = &tab.surface else {
                        return Err("Project is not loaded".into());
                    };
                    if from.1 as usize >= crate::COLUMN_COUNT
                        || to.1 as usize >= crate::COLUMN_COUNT
                    {
                        return Err("Project cell is outside the entry table".into());
                    }
                    // Rows are drawn rows, as for `click-cell`; the entry row
                    // and past it move nothing (the range stops on the last
                    // task), so they map to the entry row's press/drag no-ops.
                    let count = v.ed.project().tasks.len();
                    let at = |r: u32| match crate::shown_task(&v.ed, r as usize) {
                        Some(crate::ShownRow::Task(i)) => i,
                        _ => count,
                    };
                    let path = drag_path(from, to)
                        .into_iter()
                        .map(|(r, c)| (at(r), c as usize))
                        .collect::<Vec<_>>();
                    (at(from.0), path)
                };
                crate::project_cell_press(tab, from_i, from.1 as usize, false);
                for (i, c) in path {
                    crate::project_cell_drag_over(tab, i, c);
                }
                crate::project_cell_release(tab);
                app.refocus(window, cx);
                return Done::ok(state(app, window, cx));
            }
            sheet(app)?;
            app.grid_press_cell(from, ctrl, cx);
            for (r, c) in drag_path(from, to) {
                app.grid_drag_over(r, c, cx);
            }
            app.grid_release(cx);
            Done::ok(state(app, window, cx))
        }

        // `key` and `type` through the window's own input path, as the OS
        // delivers them (#1027): the events queue on the reply and the pump
        // dispatches them through gpui, so a root that lacks its key handler
        // (Backstage's once did) never sees them, where `key` calls `on_key`.
        "real-key" | "real-type" => {
            let strokes = if verb == "real-type" {
                typed_keys(arg_str(args, "text")?)?
            } else if let Some(name) = to_field_arg(args)? {
                // As many Tabs as move the open dialog's focus to the field
                // (#1029), counted now; each is a real key-down.
                let top = app
                    .active_dialogs()
                    .and_then(|d| d.top())
                    .ok_or(crate::dialog::NONE_OPEN)?;
                (0..top.tabs_to(name)?)
                    .map(|_| parse_key("tab"))
                    .collect::<Result<_, _>>()?
            } else {
                // `times` presses the keys again that often (#1029: a
                // dropdown stepped to its first item).
                let keys = key_args(args)?;
                let times = match args.get("times") {
                    None => 1,
                    Some(v) => v
                        .as_f64()
                        .filter(|n| n.fract() == 0.0 && (1.0..=500.0).contains(n))
                        .ok_or("'times' must be a whole number from 1 to 500")?
                        as usize,
                };
                let mut all = Vec::with_capacity(keys.len() * times);
                for _ in 0..times {
                    all.extend(keys.iter().cloned());
                }
                all
            };
            let mut done = Done::ok(Json::obj(vec![("keys", Json::Num(strokes.len() as f64))]))?;
            done.wm_char = match args.get("wm_char") {
                None | Some(Json::Null) | Some(Json::Bool(false)) => WmChar::Off,
                Some(Json::Bool(true)) => WmChar::Each,
                Some(Json::Str(s)) if s == "late" => WmChar::Late,
                Some(_) => return Err("'wm_char' must be true, false or \"late\"".to_string()),
            };
            // `late` stands for a queue drained of input first: each key's
            // key-up comes before any WM_CHAR, so no debt may end at a key-up.
            let late = done.wm_char == WmChar::Late;
            done.input = strokes
                .into_iter()
                .flat_map(|keystroke| {
                    let up = late.then(|| {
                        PlatformInput::KeyUp(KeyUpEvent {
                            keystroke: keystroke.clone(),
                        })
                    });
                    std::iter::once(PlatformInput::KeyDown(key_event(keystroke))).chain(up)
                })
                .collect();
            Ok(done)
        }

        // What macOS's input context sends the input handler (#1072):
        // `setMarkedText:` (`ime-mark`, a dead key's accent or an IME's
        // provisional text, which types nothing), `insertText:` (`ime-commit`)
        // and `unmarkText` (`ime-unmark`). The handler's macOS paths, called
        // directly, so they drive them on every platform; macOS and Windows
        // register the handler, and Windows reaches it only by `win-char`'s
        // WM_CHAR.
        "ime-mark" => {
            let text = arg_str(args, "text")?;
            app.replace_and_mark_text_in_range(None, text, None, window, cx);
            Done::ok(state(app, window, cx))
        }
        "ime-commit" => {
            let text = arg_str(args, "text")?;
            app.macos_commit(text, window, cx);
            Done::ok(state(app, window, cx))
        }
        // What Windows' WM_CHAR hands the input handler (#1139): a Unicode
        // packet's text (`SendInput` with KEYEVENTF_UNICODE, which has no
        // key-down `on_key` sees), or the twin of a key: a withheld key's types
        // it (#1277), a typed key's is dropped. The handler's own method, so
        // it runs on every platform.
        "win-char" => {
            let text = arg_str(args, "text")?;
            app.windows_char(text, window, cx);
            Done::ok(state(app, window, cx))
        }
        "ime-unmark" => {
            app.unmark_text(window, cx);
            Done::ok(state(app, window, cx))
        }

        // Type text, one key event per character.
        "type" => {
            for stroke in typed_keys(arg_str(args, "text")?)? {
                press(app, stroke, window, cx);
            }
            Done::ok(state(app, window, cx))
        }

        // One key, or a list of them ("keys": ["ctrl+c", "down", "ctrl+v"]).
        "key" => {
            let strokes = key_args(args)?;
            for stroke in strokes {
                press(app, stroke, window, cx);
            }
            // Shift+F11 on a Project tab is New Window: the reply describes
            // the window it selects.
            Done::ok(state_for_selection(app, window, cx))
        }

        // Select a chart, as pressing its card does (press then release, with
        // no travel in between — the release ends the move the press armed).
        "select-chart" => {
            app.refuse_under_dialog()?;
            let idx = arg_usize(args, "index")?;
            sheet(app)?;
            let n = app.chart_count();
            if idx >= n {
                return Err(match n {
                    0 => "this sheet has no charts".to_string(),
                    _ => format!("no chart {idx}; this sheet has {n} (0..{})", n - 1),
                });
            }
            app.chart_press(idx, (0, 0), (0.0, 0.0), cx);
            app.grid_release(cx);
            Done::ok(state(app, window, cx))
        }

        // Give a reference field the keyboard, as clicking it does.
        "focus-field" => {
            app.refuse_under_dialog()?;
            let target = parse_field(arg_str(args, "field")?)?;
            if target.is_bar() && app.bar_field != Some(target) {
                return Err(format!(
                    "'{}' belongs to an entry bar that is not open; \
                     open it from the ribbon first",
                    field_name(target)
                ));
            }
            let seed = app.ref_field_seed(target).ok_or_else(|| {
                format!(
                    "'{}' is not on screen (no chart is in the panel, or it has no such series)",
                    field_name(target)
                )
            })?;
            app.ref_field_focus(target, seed, cx);
            Done::ok(state(app, window, cx))
        }

        // Read one cell: what it shows, and what re-editing it would put in the
        // editor (the formula, or the unformatted literal).
        "cell" => {
            if let Some(crate::Surface::Project(v)) = app.tabs.get(app.active).map(|t| &t.surface) {
                // Rows are drawn rows; `{uid, column}` reaches a hidden task too.
                let target = crate::project_cell_target(args, &v.ed)?;
                let c = target.col;
                if c >= crate::COLUMN_COUNT {
                    return Err("No Project column at this index".into());
                }
                let task = match target.at.ok_or("No task at this row")? {
                    crate::ShownRow::Task(i) => Some(&v.ed.project().tasks[i]),
                    crate::ShownRow::Entry => None,
                };
                let text = task
                    .map(|t| crate::project_row(&v.ed, t)[c].clone())
                    .unwrap_or_default();
                // A task a collapsed summary or the AutoFilter hides has no drawn row to name.
                let row = target.row;
                let mut out = vec![
                    (
                        "cell",
                        row.map_or(Json::Null, |r| Json::Str(a1((r as u32, c as u32)))),
                    ),
                    ("row", row.map_or(Json::Null, |r| Json::Num(r as f64))),
                    ("col", Json::Num(c as f64)),
                    ("text", Json::Str(text.clone())),
                    ("value", Json::Str(text.clone())),
                    ("empty", Json::Bool(text.is_empty())),
                    ("entry", Json::Bool(task.is_none())),
                ];
                if let Some(t) = task {
                    out.push(("id", Json::Num(f64::from(t.id))));
                    out.push(("uid", Json::Num(f64::from(t.uid))));
                }
                return Done::ok(Json::obj(out));
            }
            let (r, c) = cell_arg(args, "cell")?;
            let v = sheet(app)?;
            let raw = v.edit_string(r, c);
            Done::ok(Json::obj(vec![
                ("cell", Json::Str(a1((r, c)))),
                ("row", Json::Num(r as f64)),
                ("col", Json::Num(c as f64)),
                ("text", Json::Str(v.cell_text(r, c))),
                ("value", Json::Str(raw.clone())),
                ("empty", Json::Bool(raw.is_empty())),
                // The cell's hyperlink target, or null (#667: a typed URL).
                (
                    "hyperlink",
                    str_or_null(v.sheet().hyperlinks.get(&(r, c)).cloned()),
                ),
                // The rules that flag it, as `<ignoredError>` names them: what
                // the green indicator draws for (#675). Ignored ones are out.
                (
                    "flags",
                    Json::Arr(
                        v.cell_flags(r, c)
                            .iter()
                            .map(|rule| Json::Str(rule.attr().into()))
                            .collect(),
                    ),
                ),
                ("flagged", Json::Bool(!v.cell_flags(r, c).is_empty())),
            ]))
        }

        // The trace arrows on the active sheet (#675), in the order they were
        // drawn: `{count, arrows:[{from, to, kind, off_sheet}]}`, `from` a cell or a
        // range (named with its sheet when that is not the active one), `to`
        // the cell it points at, `kind` `trace` (blue) or `error` (red).
        "trace-read" => {
            let v = sheet(app)?;
            let wb = &v.pkg.workbook;
            let name = |si: usize, rect: (u32, u32, u32, u32)| {
                let at = gridcore::print::area::rect_name(rect);
                match wb.sheets.get(si) {
                    Some(s) if si != v.active => format!("{}!{at}", s.name),
                    _ => at,
                }
            };
            let arrows: Vec<Json> = v
                .trace_arrows()
                .iter()
                .map(|a| {
                    Json::obj(vec![
                        ("from", Json::Str(name(a.from.0, a.from.1))),
                        (
                            "to",
                            Json::Str(name(a.to.0, (a.to.1, a.to.2, a.to.1, a.to.2))),
                        ),
                        (
                            "kind",
                            Json::Str(
                                match a.kind {
                                    gridcore::audit::ArrowKind::Trace => "trace",
                                    gridcore::audit::ArrowKind::Error => "error",
                                }
                                .into(),
                            ),
                        ),
                        (
                            "off_sheet",
                            Json::Bool(a.from.0 != v.active || a.to.0 != v.active),
                        ),
                    ])
                })
                .collect();
            Done::ok(Json::obj(vec![
                ("count", Json::Num(arrows.len() as f64)),
                ("arrows", Json::Arr(arrows)),
            ]))
        }

        // How many frames the app has drawn, and a request for one more.
        //
        // The primitive a driver waits on before it measures or photographs
        // anything: a verb only marks the view dirty, so when its reply goes
        // out the frame that shows what it did has not been laid out, and the
        // probe geometry `rect` answers from is a frame older still. Asking
        // for a region straight after a verb would report — or refuse — from
        // before the change. See `Driver::settle`.
        "frame" => {
            cx.notify();
            Done::ok_drawn(Json::obj(vec![("frame", Json::Num(app.frame as f64))]))
        }

        // The window's pixels, rendered offscreen by the app itself. macOS only:
        // there a harness window is never on screen and reading another
        // process's pixels needs Screen Recording, so the driver cannot take
        // the picture from outside the way `PrintWindow` does on Windows.
        "capture" => capture(app, window),

        // Where a named region is, on the desktop, in physical pixels — so the
        // harness can crop a window capture to it. The app answers because the
        // layout is the only thing that knows; see [`Region`].
        //
        // `frame` comes back with it, and it is not decoration: a verb only
        // marks the view dirty, so the frame that SHOWS what it did has not
        // been laid out when the reply goes out. A driver reads `frame`, sends
        // its verbs, then waits for `rect` to report a higher one before
        // capturing — otherwise it would measure and photograph the frame
        // before the change.
        "rect" => {
            let region = parse_region(arg_str(args, "region")?)?;
            let b = app.region_bounds(region, window)?;
            let win = window.bounds();
            let r = screen_rect(
                (
                    f32::from(b.origin.x),
                    f32::from(b.origin.y),
                    f32::from(b.size.width),
                    f32::from(b.size.height),
                ),
                (f32::from(win.origin.x), f32::from(win.origin.y)),
                window.scale_factor(),
            );
            // Ask for a frame, so a driver that only ever calls `rect` still
            // makes progress: an idle app draws nothing, and the count it is
            // waiting on would never move.
            cx.notify();
            let mut out = vec![("region", Json::Str(region_name(region)))];
            out.extend(r.json());
            out.extend([
                ("scale", Json::Num(window.scale_factor() as f64)),
                ("frame", Json::Num(app.frame as f64)),
            ]);
            Done::ok(Json::obj(out))
        }

        // State assertions include tab metadata for every surface; spreadsheet
        // selection fields are added by state() only when a sheet is active.
        "selection" => Done::ok(state(app, window, cx)),

        // The rows a Project's entry table draws, top to bottom, without the
        // entry row. Reads only: a `tab` other than the active one stays behind.
        "rows" => {
            let i = crate::control::resolve_project_tab(&app.tabs, app.active, args.get("tab"))?;
            let crate::Surface::Project(v) = &app.tabs[i].surface else {
                return Err("Project is not loaded".into());
            };
            Done::ok(crate::rows_json(&v.ed))
        }

        // Persist and go. Every OTHER window folds its pending edits and
        // persists first: the union write appends snapshots, and quitting on
        // a stale one would lose another window's edits (#587 r1 M3). The
        // reply is written first (see the pump).
        "quit" => {
            app.persist_other_windows(cx);
            app.commit_dialog_buffers_for_exit(cx);
            crate::close::commit_pending_for_exit(&mut app.tabs);
            // Not through `on_window_should_close`: clear the run marker here
            // too, or every harness relaunch would look like a crash (#632).
            app.clean_exit(cx);
            Ok(Done {
                result: Json::obj(vec![("quitting", Json::Bool(true))]),
                quit: true,
                draw: false,
                input: Vec::new(),
                wm_char: WmChar::Off,
                retry: None,
                pending: None,
            })
        }

        other => match app.dispatch_control(other, args, window, cx) {
            Some(result) => result.and_then(Done::of),
            None => Err(format!("unknown verb '{other}'")),
        },
    }
}

/// A keystroke as the platform would hand it to the window.
fn key_event(keystroke: Keystroke) -> KeyDownEvent {
    KeyDownEvent {
        keystroke,
        is_held: false,
        prefer_character_input: false,
    }
}

/// The keys the app binds to actions rather than reading in `on_key`, and the
/// modifiers each binding carries.
///
/// gpui reserves Tab and Shift-Tab for focus traversal: it matches key
/// BINDINGS before it delivers a key-down event, so these two never reach
/// `on_key_down` and the app binds them as actions instead (the `cx.bind_keys`
/// call in `main`). A harness that pushed them into
/// `on_key` anyway would exercise a path the platform never takes — on a sheet
/// it is a silent no-op, where a real Tab commits the edit and advances a
/// cell. That is the "verb bypasses the handler under test" failure this
/// harness exists to prevent, so [`press`] re-routes them.
///
/// ⚠️ This must list exactly what `cx.bind_keys` registers; `action_bound_keys_match_the_bindings`
/// fails if the two drift.
const ACTION_KEYS: &[(&str, bool)] = &[("tab", false), ("tab", true)];

/// Whether `stroke` is one of [`ACTION_KEYS`] — i.e. gpui would dispatch it as
/// an action instead of delivering it to `on_key`.
fn is_action_key(stroke: &Keystroke) -> bool {
    let m = &stroke.modifiers;
    !m.control
        && !m.alt
        && !m.platform
        && ACTION_KEYS
            .iter()
            .any(|(key, shift)| *key == stroke.key && *shift == m.shift)
}

/// Why `fill-drag` refuses its flags together: a right drag ends in the
/// fill menu, not the Auto Fill Options button `option` picks from, and a
/// double-click or a right drag holds no Ctrl. `None` when they go together.
fn fill_flags_refusal(option: bool, ctrl: bool, right: bool, double: bool) -> Option<&'static str> {
    if right && double {
        Some("'right' and 'double' don't go together: a double-click is a left press")
    } else if right && option {
        Some(
            "'option' picks from the Auto Fill Options button; a right drag opens the fill menu instead (menu-click its kind)",
        )
    } else if ctrl && (right || double) {
        Some(
            "'ctrl' swaps copy and series on a left drag; it does nothing to a right drag or a double-click",
        )
    } else {
        None
    }
}

/// Why `fill-drag` cannot press the fill handle, or `Ok` when it can. The
/// handle is not there to press while File (backstage) covers the sheet or the
/// more-tabs list covers the window, or while the grid does not draw it
/// (`hidden`). With `selecting_from`, the verb is about to click `from`, so a
/// reason such a click clears (a selected chart) is left to the check after
/// it; the others refuse first, so a refused verb has changed nothing.
fn fill_press_refusal(
    backstage: bool,
    tab_more_open: bool,
    hidden: Option<crate::HandleHidden>,
    selecting_from: bool,
) -> Result<(), String> {
    if backstage {
        return Err("the fill handle is not shown: File (backstage) is open".into());
    }
    if tab_more_open {
        return Err("the fill handle is covered: the more-tabs list is open".into());
    }
    match hidden {
        Some(h) if !(selecting_from && h.cleared_by_a_click()) => {
            Err(format!("the fill handle is not shown: {}", h.why()))
        }
        _ => Ok(()),
    }
}

/// A click on a sheet cell, as the pointer makes it: press, the cell's click
/// handler, release.
#[allow(clippy::too_many_arguments)]
fn click_cell(
    app: &mut crate::Docxy,
    cell: (u32, u32),
    shift: bool,
    ctrl: bool,
    double: bool,
    window: &mut Window,
    cx: &mut Context<crate::Docxy>,
) {
    app.grid_press_cell(cell, ctrl, cx);
    app.cell_click(cell.0, cell.1, shift, ctrl, double, window, cx);
    app.grid_release(cx);
}

/// Deliver one keystroke the way the platform would: through the bound action
/// if gpui would match a binding first, otherwise through `on_key`.
fn press(
    app: &mut crate::Docxy,
    stroke: Keystroke,
    window: &mut Window,
    cx: &mut Context<crate::Docxy>,
) {
    if is_action_key(&stroke) {
        // The only bindings are Tab and Shift-Tab; `is_action_key` has already
        // ruled out every other modifier combination.
        if stroke.modifiers.shift {
            app.shift_tab_key(window, cx);
        } else {
            app.tab_key(window, cx);
        }
        return;
    }
    app.on_key(&key_event(stroke), window, cx);
}

/// Render the last drawn frame to an offscreen texture and leave the RGBA in
/// the sandbox; reply with where it is and how to map a desktop rect onto it.
///
/// ⚠️ This renders the scene gpui last *drew*, not what a compositor showed:
/// nothing here is ever on screen. That is what lets it work for a window that
/// was never shown, and it is why a caller must settle first — the harness's
/// `frame` verb is what draws on macOS, so a capture without one would render
/// a stale scene.
#[cfg(feature = "harness-capture")]
fn capture(app: &crate::Docxy, window: &mut Window) -> Result<Done, String> {
    let img = window
        .render_to_image()
        .map_err(|e| format!("the offscreen render failed: {e}"))?;
    let path = capture_path(&crate::config_root());
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&path, img.as_raw()).map_err(|e| format!("{}: {e}", path.display()))?;
    let win = window.bounds();
    let scale = window.scale_factor();
    let (ox, oy) = content_origin((f32::from(win.origin.x), f32::from(win.origin.y)), scale);
    Done::ok(Json::obj(vec![
        ("path", Json::Str(path.display().to_string())),
        ("width", Json::Num(img.width() as f64)),
        ("height", Json::Num(img.height() as f64)),
        ("scale", Json::Num(scale as f64)),
        ("frame", Json::Num(app.frame as f64)),
        (
            "content_origin",
            Json::obj(vec![
                ("x", Json::Num(ox as f64)),
                ("y", Json::Num(oy as f64)),
            ]),
        ),
    ]))
}

#[cfg(not(feature = "harness-capture"))]
fn capture(_app: &crate::Docxy, _window: &mut Window) -> Result<Done, String> {
    Err(CAPTURE_UNAVAILABLE.to_string())
}

#[cfg(test)]
mod tests {
    /// #1248: a bold cell with non-ASCII text reads back (and does not panic).
    #[test]
    fn the_bold_cells_of_a_table_are_read_with_non_ascii_text() {
        let html = "<table><tr><td style='font-weight:700'>M\u{fc}ller \u{20ac}</td>\
            <td>\u{e9}</td><th style=\"font-weight: bold\">\u{4e2d}</th></tr></table>";
        assert_eq!(
            super::html_bold_text(html),
            "M\u{fc}ller \u{20ac}\n\u{4e2d}"
        );
        assert_eq!(super::html_bold_text("<p>\u{e9}</p>"), "");
    }

    /// #1998: `ext-doc-read` asks again only while fewer tooltips than
    /// `until_alt_tips` were built, for `within_ms` (default 2 s).
    #[test]
    fn ext_doc_read_asks_again_until_enough_tooltips() {
        use super::ext_doc_read_retry;
        use ctlcore::json::Json;
        use std::time::Duration;
        let j = |s: &str| Json::parse(s).unwrap();
        assert_eq!(ext_doc_read_retry(&j("{}"), 0), Ok(None));
        assert_eq!(
            ext_doc_read_retry(&j(r#"{"until_alt_tips":1}"#), 0),
            Ok(Some(Duration::from_millis(2000)))
        );
        assert_eq!(
            ext_doc_read_retry(&j(r#"{"until_alt_tips":1,"within_ms":700}"#), 0),
            Ok(Some(Duration::from_millis(700)))
        );
        assert_eq!(
            ext_doc_read_retry(&j(r#"{"until_alt_tips":1}"#), 1),
            Ok(None)
        );
        assert_eq!(
            ext_doc_read_retry(&j(r#"{"until_alt_tips":2}"#), 3),
            Ok(None)
        );
        assert!(ext_doc_read_retry(&j(r#"{"until_alt_tips":1.5}"#), 0).is_err());
        assert!(ext_doc_read_retry(&j(r#"{"until_alt_tips":1,"within_ms":"x"}"#), 0).is_err());
    }

    use super::*;

    /// #1895: a shifted wheel turn is horizontal, as the platforms deliver
    /// it; a plain one stays vertical, a Ctrl one keeps its Ctrl.
    #[test]
    fn a_shifted_pointer_wheel_turns_horizontally() {
        let p = point(px(10.), px(20.));
        let wheel = |events: Vec<PlatformInput>| match events.last() {
            Some(PlatformInput::ScrollWheel(ScrollWheelEvent {
                delta: ScrollDelta::Pixels(d),
                modifiers,
                ..
            })) => ((f32::from(d.x), f32::from(d.y)), *modifiers),
            _ => panic!("no pixel wheel event"),
        };
        let (delta, mods) = wheel(wheel_events(p, -120., false, true));
        assert_eq!(delta, (-120., 0.));
        assert!(mods.shift && !mods.control);
        let (delta, mods) = wheel(wheel_events(p, -120., false, false));
        assert_eq!(delta, (0., -120.));
        assert!(!mods.shift);
        let (delta, mods) = wheel(wheel_events(p, 40., true, false));
        assert_eq!(delta, (0., 40.));
        assert!(mods.control && !mods.shift);
    }

    use docxcore::model::{Block, Document, ParProps, Paragraph, Run, RunProps, Spacing};

    fn editor(props: ParProps, run: RunProps) -> Editor {
        Editor::new(Document {
            body: vec![Block::Paragraph(Paragraph {
                props,
                content: vec![docxcore::model::Inline::Run(Run {
                    text: "abc".into(),
                    props: run,
                })],
            })],
        })
    }

    /// #699, #755: `clipboard` reports what the active tab's paste would take:
    /// the document clip on a document and the grid clip on a sheet, each only
    /// while the clipboard still holds its text, and nothing on other surfaces.
    #[test]
    fn clipboard_reports_the_clip_the_next_paste_would_use() {
        use crate::ClipRead;
        let doc = crate::Surface::Doc(editor(ParProps::default(), RunProps::default()));
        let sheet = crate::new_sheet_surface();
        let clip = crate::DocClip {
            media: Default::default(),
            clip: docxcore::editor::Clip::from_text("one\ntwo"),
            text: "one\ntwo".into(),
        };
        let grid = crate::GridClip {
            block: gridcore::edit::ClipBlock {
                cells: vec![vec![Default::default(); 3]; 2],
                ..Default::default()
            },
            text: "a\tb\tc\nd\te\tf\n".into(),
            ..Default::default()
        };
        let kind = |j: Json| j.get_str("kind").unwrap().to_string();
        let nothing = ClipRead::Nothing;
        let text = |t: &str| ClipRead::Text(t.into());

        let on_doc = clipboard_app_json(Some(&doc), Some(&clip), Some(&grid), &nothing, false);
        assert_eq!(kind(on_doc.clone()), "doc");
        assert_eq!(on_doc.get_str("text"), Some("one\ntwo"));
        let bare = clipboard_app_json(Some(&doc), None, Some(&grid), &nothing, false);
        assert_eq!(kind(bare), "none");
        let doc_echoed =
            clipboard_app_json(Some(&doc), Some(&clip), None, &text("one\r\ntwo"), false);
        assert_eq!(kind(doc_echoed), "doc");
        // Another app's copy, text or image, is newer than the document clip.
        let doc_replaced = clipboard_app_json(Some(&doc), Some(&clip), None, &text("other"), false);
        assert_eq!(kind(doc_replaced), "none");
        let doc_image =
            clipboard_app_json(Some(&doc), Some(&clip), None, &ClipRead::NotText, false);
        assert_eq!(kind(doc_image), "none");
        // #1074: an RTF with no text is another app's rich copy, newer than
        // the document clip; beside our own text it is ours.
        let doc_rich_only = clipboard_app_json(Some(&doc), Some(&clip), None, &nothing, true);
        assert_eq!(kind(doc_rich_only), "none");
        let doc_with_rtf =
            clipboard_app_json(Some(&doc), Some(&clip), None, &text("one\ntwo"), true);
        assert_eq!(kind(doc_with_rtf), "doc");

        let ours = clipboard_app_json(
            Some(&sheet),
            Some(&clip),
            Some(&grid),
            &text(&grid.text),
            false,
        );
        assert_eq!(kind(ours.clone()), "grid");
        assert_eq!(ours.get("rows"), Some(&Json::Num(2.)));
        assert_eq!(ours.get("cols"), Some(&Json::Num(3.)));
        let crlf = text(&grid.text.replace('\n', "\r\n"));
        let echoed = clipboard_app_json(Some(&sheet), None, Some(&grid), &crlf, false);
        assert_eq!(kind(echoed), "grid");
        let replaced = clipboard_app_json(Some(&sheet), None, Some(&grid), &text("x\ty"), false);
        assert_eq!(kind(replaced), "none");
        // An image copied since is newer than the grid clip; a clipboard with
        // no item at all cannot say it changed.
        let image = clipboard_app_json(Some(&sheet), None, Some(&grid), &ClipRead::NotText, false);
        assert_eq!(kind(image), "none");
        let unread = clipboard_app_json(Some(&sheet), None, Some(&grid), &nothing, false);
        assert_eq!(kind(unread), "grid");
        // #664: once copy mode is over (an Enter paste, a pasted cut, Esc),
        // the next paste pastes nothing though the text is still ours.
        let mut spent = grid.clone();
        spent.spend();
        let over = clipboard_app_json(Some(&sheet), None, Some(&spent), &text(&grid.text), false);
        assert_eq!(kind(over), "none");

        let placeholder = crate::Surface::Placeholder;
        assert_eq!(
            kind(clipboard_app_json(
                Some(&placeholder),
                Some(&clip),
                Some(&grid),
                &nothing,
                false
            )),
            "none"
        );
        assert_eq!(
            kind(clipboard_app_json(None, None, None, &nothing, false)),
            "none"
        );
    }

    /// #697: a harness instance ignores the pane it was launched from and is
    /// named by its pid; a normal instance keeps the pane id agents address.
    #[test]
    fn a_harness_instance_is_named_by_pid_whatever_pane_launched_it() {
        assert_eq!(instance_name_for(true, Some("pane-1"), 42), "suite-42");
        assert_eq!(instance_name_for(true, None, 42), "suite-42");
        assert_eq!(instance_name_for(false, Some("pane-1"), 42), "suite-pane-1");
        assert_eq!(instance_name_for(false, None, 42), "suite-42");
    }

    /// #1194: `recent-files` lists each file newest first, with its index,
    /// name, the kind of tab it opens as, and whether it still exists.
    #[test]
    fn recent_files_reports_each_file_in_order() {
        let dir = std::env::temp_dir().join(format!("docxy-recent-json-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let book = dir.join("Budget.xlsx");
        std::fs::write(&book, b"x").unwrap();
        let gone = dir.join("Letter.docx");
        let plan = dir.join("Plan.yppx");
        let reply = recent_files_json(&[book.clone(), gone, plan], None);
        let _ = std::fs::remove_dir_all(&dir);
        let files = match reply.get("files") {
            Some(Json::Arr(files)) => files.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(files.len(), 3);
        let field = |i: usize, k: &str| files[i].get(k).cloned().unwrap();
        assert_eq!(field(0, "index"), Json::Num(0.));
        assert_eq!(
            field(0, "path"),
            Json::Str(book.to_string_lossy().into_owned())
        );
        assert_eq!(field(0, "name"), Json::Str("Budget.xlsx".into()));
        assert_eq!(field(0, "kind"), Json::Str("xlsx".into()));
        assert_eq!(field(0, "exists"), Json::Bool(true));
        assert_eq!(field(1, "index"), Json::Num(1.));
        assert_eq!(field(1, "kind"), Json::Str("docx".into()));
        assert_eq!(field(1, "exists"), Json::Bool(false));
        assert_eq!(field(2, "kind"), Json::Str("project".into()));
        assert_eq!(reply.get("message"), Some(&Json::Null));
        assert_eq!(
            recent_files_json(&[], Some("gone")),
            Json::obj(vec![
                ("files", Json::Arr(vec![])),
                ("message", Json::Str("gone".into()))
            ])
        );
    }

    /// `tab-list` over one tab of every kind: a blank plan has no path, an
    /// .mpp is imported, and `active` and `dirty` are each tab's own.
    #[test]
    fn tab_list_reports_every_tab_of_every_kind() {
        let doc = |kind, title: &str| crate::DocTab {
            kind,
            title: title.to_owned().into(),
            path: None,
            surface: crate::Surface::Placeholder,
            dirty: false,
            status: "".into(),
            comments: vec![],
            tracked_comment_ids: Default::default(),
            comment_undo: Default::default(),
            comments_removed_all: false,
            balloons_hidden: false,
            used_comment_ids: Default::default(),
            pictures: Default::default(),
            run_styles: Default::default(),
            pkg: None,
            notes: vec![],
            markdown: false,
            hf_edit: None,
            bundle_html: None,
            load_failed: false,
            dialogs: crate::dialog::DialogStack::default(),
            access: crate::open_mode::Access::default(),
            last_hot: Default::default(),
            converted_docx: None,
            pending_conversion: false,
            mail: Default::default(),
            field_codes: false,
            import: Default::default(),
            comment_draft: None,
        };
        let mut word = doc(crate::Kind::Docx, "a.docx");
        word.path = Some("C:/work/a.docx".into());
        word.set_dirty();
        let book = doc(crate::Kind::Xlsx, "Untitled.xlsx");
        let blank = crate::new_project_tab("Project1");
        let mut mpp = doc(crate::Kind::Project, "plan.mpp");
        mpp.path = Some("C:/work/plan.mpp".into());
        let inbox = doc(crate::Kind::Look, "Inbox");
        let list = tab_list(
            &[word, book, blank, mpp, inbox],
            2,
            Some("Project1  -  docxy"),
            crate::accent::label(Some(crate::Kind::Project)),
            crate::BRAND,
            crate::BRAND,
        );
        assert_eq!(list.get_str("os_title"), Some("Project1  -  docxy"));
        assert_eq!(list.get("active"), Some(&Json::Num(2.)));
        assert_eq!(
            list.get_str("window_title"),
            Some("Project1  -  docxy"),
            "{list}"
        );
        let tabs = list.get("tabs").and_then(Json::as_array).unwrap();
        let row = |i: usize| {
            let t = &tabs[i];
            (
                t.get("index").cloned(),
                t.get_str("title").unwrap().to_string(),
                t.get_str("kind").unwrap().to_string(),
                t.get("path").cloned(),
                t.get("dirty").cloned(),
                t.get("imported").cloned(),
            )
        };
        let expect = |i: usize, title: &str, kind: &str, path: Option<&str>, dirty, imported| {
            (
                Some(Json::Num(i as f64)),
                title.to_string(),
                kind.to_string(),
                Some(path.map_or(Json::Null, |p| Json::Str(p.into()))),
                Some(Json::Bool(dirty)),
                Some(Json::Bool(imported)),
            )
        };
        assert_eq!(tabs.len(), 5);
        assert_eq!(
            row(0),
            expect(0, "a.docx", "docx", Some("C:/work/a.docx"), true, false)
        );
        assert_eq!(
            row(1),
            expect(1, "Untitled.xlsx", "xlsx", None, false, false)
        );
        assert_eq!(row(2), expect(2, "Project1", "project", None, false, false));
        assert_eq!(
            row(3),
            expect(
                3,
                "plan.mpp",
                "project",
                Some("C:/work/plan.mpp"),
                false,
                true
            )
        );
        assert_eq!(row(4), expect(4, "Inbox", "mail", None, false, false));
    }

    #[test]
    fn theme_set_names_parse_and_round_trip() {
        for pref in [
            crate::ThemePref::Light,
            crate::ThemePref::Dark,
            crate::ThemePref::Auto,
        ] {
            assert_eq!(parse_theme_pref(theme_pref_name(pref)), Ok(pref));
        }
        assert_eq!(parse_theme_pref(" Dark "), Ok(crate::ThemePref::Dark));
        let e = parse_theme_pref("dim").unwrap_err();
        assert!(
            e.contains("dim") && e.contains("light, dark or auto"),
            "{e}"
        );
    }

    #[test]
    fn theme_reply_resolves_preference_without_waiting_for_render() {
        use gpui::WindowAppearance;
        use gpui_component::ThemeMode;
        assert_eq!(
            crate::ThemePref::Dark.resolve(WindowAppearance::Light),
            ThemeMode::Dark
        );
        assert_eq!(
            crate::ThemePref::Light.resolve(WindowAppearance::Dark),
            ThemeMode::Light
        );
        assert_eq!(
            crate::ThemePref::Auto.resolve(WindowAppearance::Dark),
            ThemeMode::Dark
        );
        assert_eq!(
            crate::ThemePref::Auto.resolve(WindowAppearance::Light),
            ThemeMode::Light
        );
    }

    /// #1075: `appearance-set`'s `light`/`dark` are the two halves of an OS
    /// Light/Dark switch; the Vibrant macOS variants name the same halves.
    #[test]
    fn appearance_names_round_trip() {
        use gpui::WindowAppearance;
        assert_eq!(
            parse_appearance(appearance_name(WindowAppearance::Light)),
            Ok(WindowAppearance::Light)
        );
        assert_eq!(
            parse_appearance(appearance_name(WindowAppearance::Dark)),
            Ok(WindowAppearance::Dark)
        );
        assert_eq!(parse_appearance(" Dark "), Ok(WindowAppearance::Dark));
        assert_eq!(appearance_name(WindowAppearance::VibrantDark), "dark");
        assert_eq!(appearance_name(WindowAppearance::VibrantLight), "light");
        let e = parse_appearance("dim").unwrap_err();
        assert!(
            e.contains("unknown appearance 'dim'") && e.contains("light or dark"),
            "{e}"
        );
    }

    /// #1075: on Auto the theme is the OS appearance the observer recorded,
    /// whichever way the switch went.
    #[test]
    fn auto_follows_os_appearance_both_ways() {
        use gpui_component::ThemeMode;
        assert_eq!(
            crate::ThemePref::Auto.resolve(parse_appearance("dark").unwrap()),
            ThemeMode::Dark
        );
        assert_eq!(
            crate::ThemePref::Auto.resolve(parse_appearance("light").unwrap()),
            ThemeMode::Light
        );
    }

    #[test]
    fn document_fields_read_editor_and_view_values() {
        let props = ParProps {
            style_id: Some("Heading2".into()),
            align: docxcore::model::Align::Center,
            indent: 720,
            indent_right: 240,
            first_line: -120,
            num_id: Some(17),
            ilvl: 2,
            spacing: Spacing {
                before: Some(100),
                after: Some(200),
                line: Some(360),
                line_rule: Some("auto".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let run = RunProps {
            bold: true,
            italic: true,
            underline: true,
            strike: true,
            font: Some("Aptos".into()),
            size_half_pts: Some(26),
            color: Some("AABBCC".into()),
            highlight: Some("yellow".into()),
            vert_align: VertAlign::Superscript,
            ..Default::default()
        };
        let flags = ViewFlags {
            hf_edit: false,
            page: false,
            marks: true,
            ruler: true,
            navigation: true,
            comments: true,
            notes: true,
            zoom: 1.5,
            dark: true,
            gridlines: true,
            display_mode: "all",
            draw: None,
            field_codes: false,
        };
        let state = doc_state(&editor(props, run), &flags);
        assert_eq!(state.get_str("text"), Some("abc\n"));
        assert_eq!(state.get("hf_edit"), Some(&Json::Bool(false)));
        let para = state.get("para").unwrap();
        assert_eq!(para.get_usize("index"), Some(0));
        assert_eq!(para.get_str("style"), Some("Heading2"));
        assert_eq!(para.get_str("alignment"), Some("center"));
        assert_eq!(
            para.get("ind").unwrap().get("left"),
            Some(&Json::Num(720.0))
        );
        assert_eq!(
            para.get("ind").unwrap().get("right"),
            Some(&Json::Num(240.0))
        );
        assert_eq!(
            para.get("ind").unwrap().get("first_line"),
            Some(&Json::Num(-120.0))
        );
        assert_eq!(
            para.get("spacing").unwrap().get("before"),
            Some(&Json::Num(100.0))
        );
        assert_eq!(
            para.get("spacing").unwrap().get("after"),
            Some(&Json::Num(200.0))
        );
        assert_eq!(
            para.get("spacing").unwrap().get("line"),
            Some(&Json::Num(360.0))
        );
        assert_eq!(para.get("spacing").unwrap().get_str("rule"), Some("auto"));
        assert_eq!(
            para.get("list").unwrap().get("num_id"),
            Some(&Json::Num(17.0))
        );
        assert_eq!(
            para.get("list").unwrap().get("level"),
            Some(&Json::Num(2.0))
        );
        let run = state.get("run").unwrap();
        for name in ["bold", "italic", "underline", "strike"] {
            assert_eq!(run.get(name), Some(&Json::Bool(true)), "{name}");
        }
        assert_eq!(run.get_str("font"), Some("Aptos"));
        assert_eq!(run.get("size_half_pts"), Some(&Json::Num(26.0)));
        assert_eq!(run.get_str("color"), Some("AABBCC"));
        assert_eq!(run.get_str("highlight"), Some("yellow"));
        assert_eq!(run.get_str("vert_align"), Some("superscript"));
        let view = state.get("view").unwrap();
        assert_eq!(view.get_str("layout"), Some("web"));
        for name in [
            "marks",
            "ruler",
            "navigation",
            "comments_pane",
            "notes_pane",
        ] {
            assert_eq!(view.get(name), Some(&Json::Bool(true)), "{name}");
        }
        assert_eq!(view.get("zoom"), Some(&Json::Num(1.5)));
        assert_eq!(view.get_str("theme"), Some("dark"));

        let defaults = doc_state(
            &editor(ParProps::default(), RunProps::default()),
            &ViewFlags {
                hf_edit: false,
                page: true,
                marks: false,
                ruler: false,
                navigation: false,
                comments: false,
                notes: false,
                zoom: 1.0,
                dark: false,
                gridlines: true,
                display_mode: "all",
                draw: None,
                field_codes: false,
            },
        );
        assert_ne!(state.get("para"), defaults.get("para"));
        assert_ne!(state.get("run"), defaults.get("run"));
        assert_ne!(state.get("view"), defaults.get("view"));
        let at = |value: &Json, path: &[&str]| -> Json {
            path.iter()
                .fold(value, |v, key| v.get(key).unwrap())
                .clone()
        };
        for path in [
            &["para", "style"][..],
            &["para", "alignment"],
            &["para", "ind", "left"],
            &["para", "ind", "right"],
            &["para", "ind", "first_line"],
            &["para", "spacing", "before"],
            &["para", "spacing", "after"],
            &["para", "spacing", "line"],
            &["para", "spacing", "rule"],
            &["para", "list"],
            &["run", "bold"],
            &["run", "italic"],
            &["run", "underline"],
            &["run", "strike"],
            &["run", "font"],
            &["run", "size_half_pts"],
            &["run", "color"],
            &["run", "highlight"],
            &["run", "vert_align"],
            &["view", "layout"],
            &["view", "marks"],
            &["view", "ruler"],
            &["view", "navigation"],
            &["view", "comments_pane"],
            &["view", "notes_pane"],
            &["view", "zoom"],
            &["view", "theme"],
        ] {
            assert_ne!(
                at(&state, path),
                at(&defaults, path),
                "{path:?} must reflect live values"
            );
        }
    }

    #[test]
    fn selection_set_validates_before_mutating_and_preserves_direction() {
        let mut ed = editor(ParProps::default(), RunProps::default());
        select_offsets(&mut ed, 3, 1).unwrap();
        assert_eq!(ed.anchor.as_ref().unwrap().offset, 3);
        assert_eq!(ed.caret.offset, 1);
        let before = (ed.anchor.clone(), ed.caret.clone());
        assert!(select_offsets(&mut ed, 1, 4).is_err());
        assert_eq!((ed.anchor, ed.caret), before);
    }

    #[test]
    fn document_state_preserves_cross_story_endpoints() {
        let mut ed = Editor::new(Document {
            body: vec![Block::Paragraph(Paragraph {
                props: ParProps::default(),
                content: vec![
                    docxcore::model::Inline::Run(Run {
                        text: "host".into(),
                        props: RunProps::default(),
                    }),
                    docxcore::model::Inline::TextBox {
                        raw: String::new(),
                        blocks: vec![Block::Paragraph(Paragraph {
                            props: ParProps::default(),
                            content: vec![docxcore::model::Inline::Run(Run {
                                text: "box".into(),
                                props: RunProps::default(),
                            })],
                        })],
                    },
                ],
            })],
        });
        ed.set_caret(docxcore::editor::Caret::top(0, 4));
        ed.extend_selection(true);
        ed.move_right();
        let state = doc_state(
            &ed,
            &ViewFlags {
                hf_edit: false,
                page: true,
                marks: false,
                ruler: false,
                navigation: false,
                comments: false,
                notes: false,
                zoom: 1.0,
                dark: false,
                gridlines: true,
                display_mode: "all",
                draw: None,
                field_codes: false,
            },
        );
        assert_eq!(state.get("cross_story"), Some(&Json::Bool(true)));
        assert_eq!(state.get("sel"), Some(&Json::Null));
        assert_eq!(state.get("anchor").unwrap().get_str("story"), Some("main"));
        assert_eq!(state.get("anchor").unwrap().get_usize("offset"), Some(4));
        assert_eq!(
            state.get("caret").unwrap().get_str("story"),
            Some("textbox:0/1")
        );
        assert_eq!(state.get("caret").unwrap().get_usize("offset"), Some(0));
        assert_eq!(state.get_str("text"), Some("host\n"));
        assert_eq!(
            state.get("textboxes").unwrap().as_array().unwrap()[0].get_str("text"),
            Some("box\n")
        );
    }

    /// The contextual Header & Footer tab is in `ribbon-read` only while a
    /// header or footer is being edited (#641).
    #[test]
    fn ribbon_read_lists_the_header_and_footer_tab_only_while_editing() {
        let names = |in_hf: bool| -> Vec<String> {
            let json = ribbon_json_for(crate::Kind::Docx, false, false, in_hf, |_| false);
            json.get("tabs")
                .and_then(Json::as_array)
                .unwrap()
                .iter()
                .map(|t| t.get("name").and_then(Json::as_str).unwrap().to_string())
                .collect()
        };
        assert!(names(true).contains(&"Header & Footer".to_string()));
        assert!(!names(false).contains(&"Header & Footer".to_string()));
        assert!(
            ribbon_tab_by_name(crate::Kind::Docx, "Header & Footer")
                == Ok(crate::RibbonTab::HeaderFooter)
        );
    }

    #[test]
    fn ribbon_reflects_definition_and_checked_state() {
        let off = ribbon_json_for(crate::Kind::Docx, false, false, false, |_| false);
        let on = ribbon_json_for(crate::Kind::Docx, true, false, false, |c| {
            matches!(c.act, crate::Act::Bold)
        });
        let tabs = off.get("tabs").unwrap().as_array().unwrap();
        assert_eq!(tabs[0].get_str("name"), Some("File"));
        assert_eq!(tabs[0].get_str("kind"), Some("backstage"));
        assert_eq!(
            tabs.iter()
                .map(|t| t.get_str("name").unwrap())
                .collect::<Vec<_>>(),
            vec![
                "File", "Home", "Insert", "Design", "Layout", "Mailings", "Review", "View", "Help"
            ]
        );
        let tabs_on = on.get("tabs").unwrap().as_array().unwrap();
        let n = tabs_on.len();
        assert_eq!(tabs_on[n - 2].get_str("name"), Some("Table Design"));
        assert_eq!(tabs_on[n - 1].get_str("name"), Some("Table Layout"));
        let groups = tabs_on[1].get("groups").unwrap().as_array().unwrap();
        let commands: Vec<&Json> = groups
            .iter()
            .flat_map(|g| g.get("commands").unwrap().as_array().unwrap())
            .collect();
        let bold = commands
            .iter()
            .find(|c| c.get_str("id") == Some("b"))
            .unwrap();
        assert_eq!(bold.get_str("label"), Some("Bold"));
        assert_eq!(bold.get("checked"), Some(&Json::Bool(true)));
        assert!(bold.get("tip").unwrap().get_str("title").is_some());
        assert!(bold.get("key_tip").is_some());
        assert!(!on.get("qat").unwrap().as_array().unwrap().is_empty());
        assert!(
            groups
                .iter()
                .any(|g| !g.get("galleries").unwrap().as_array().unwrap().is_empty())
        );
    }

    /// #1149: a sheet's Quick Access Toolbar names the steps Undo and Redo
    /// act on, and both buttons are split.
    #[test]
    fn ribbon_read_reports_a_sheets_named_steps_1149() {
        let tip = |json: &Json, k: usize| {
            let q = &json.get("qat").unwrap().as_array().unwrap()[k];
            (
                q.get_str("label").unwrap().to_string(),
                q.get("tip").unwrap().get_str("title").unwrap().to_string(),
                q.get("enabled") == Some(&Json::Bool(true)),
                q.get("menu") == Some(&Json::Bool(true)),
            )
        };
        let mut json = ribbon_reply(Vec::new());
        set_live_qat(
            &mut json,
            crate::QatState::Sheet {
                undo: Some("Fill".into()),
                redo: Some("Typing 'abc' in A1".into()),
                repeat: None,
            },
        );
        assert_eq!(
            tip(&json, 0),
            ("Undo".into(), "Undo Fill (Ctrl+Z)".into(), true, true)
        );
        assert_eq!(
            tip(&json, 1),
            (
                "Redo".into(),
                "Redo Typing 'abc' in A1 (Ctrl+Y)".into(),
                true,
                true
            )
        );
    }

    /// #618, #619: `ribbon-read`'s Quick Access Toolbar is the one drawn: a
    /// document's live state replaces the plain Undo and Redo.
    #[test]
    fn ribbon_read_reports_the_live_qat_618_619() {
        let item = |json: &Json, id: &str| {
            json.get("qat")
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .find(|q| q.get_str("id") == Some(id))
                .cloned()
                .unwrap()
        };
        let mut json = ribbon_json_for(crate::Kind::Docx, false, false, false, |_| false);
        let redo = item(&json, "qat-redo");
        assert_eq!(redo.get_str("label"), Some("Redo"));
        assert_eq!(redo.get("enabled"), Some(&Json::Bool(true)));
        assert_eq!(
            item(&json, "qat-undo").get("menu"),
            Some(&Json::Bool(false))
        );
        set_live_qat(
            &mut json,
            crate::QatState::Doc {
                can_redo: false,
                can_repeat: false,
            },
        );
        let redo = item(&json, "qat-redo");
        assert_eq!(redo.get_str("label"), Some("Repeat"));
        assert_eq!(
            redo.get("tip").unwrap().get_str("title"),
            Some("Can't Repeat")
        );
        assert_eq!(redo.get("enabled"), Some(&Json::Bool(false)));
        assert_eq!(item(&json, "qat-undo").get("menu"), Some(&Json::Bool(true)));
        set_live_qat(
            &mut json,
            crate::QatState::Doc {
                can_redo: false,
                can_repeat: true,
            },
        );
        let redo = item(&json, "qat-redo");
        assert_eq!(
            redo.get("tip").unwrap().get_str("title"),
            Some("Repeat (Ctrl+Y)")
        );
        assert_eq!(redo.get("enabled"), Some(&Json::Bool(true)));
    }
    #[test]
    fn ribbon_lists_gantt_chart_format_only_with_a_project_gantt() {
        let names = |ribbon: &Json| {
            ribbon
                .get("tabs")
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t.get_str("name").unwrap().to_string())
                .collect::<Vec<_>>()
        };
        let on = ribbon_json_for(crate::Kind::Project, false, true, false, |c| {
            matches!(c.act, crate::Act::Project(crate::ProjectAct::CriticalTasks))
        });
        assert_eq!(
            names(&on),
            [
                "File",
                "Task",
                "Resource",
                "Report",
                "Project",
                "View",
                "Help",
                "Gantt Chart Format"
            ]
        );
        let tab = on.get("tabs").unwrap().as_array().unwrap().last().unwrap();
        assert_eq!(tab.get_str("key_tip"), Some("JF"));
        let group = &tab.get("groups").unwrap().as_array().unwrap()[0];
        assert_eq!(group.get_str("title"), Some("Bar Styles"));
        let checked = group
            .get("commands")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c.get_str("label").unwrap(), c.get("checked").cloned()))
            .collect::<Vec<_>>();
        assert_eq!(
            checked,
            [
                ("Critical Tasks", Some(Json::Bool(true))),
                ("Baseline", Some(Json::Bool(false)))
            ]
        );
        let off = ribbon_json_for(crate::Kind::Project, false, false, false, |_| false);
        assert!(!names(&off).iter().any(|n| n == "Gantt Chart Format"));
        let docx = ribbon_json_for(crate::Kind::Docx, false, true, false, |_| false);
        assert!(!names(&docx).iter().any(|n| n == "Gantt Chart Format"));
        assert!(ribbon_tab_by_name(crate::Kind::Project, "Gantt Chart Format").is_ok());
        assert!(ribbon_tab_by_name(crate::Kind::Docx, "Gantt Chart Format").is_err());
    }

    #[test]
    fn style_gallery_checked_matches_heading_preview() {
        let mut props = ParProps::default();
        props.style_id = Some("Heading1".into());
        let editor = editor(props, RunProps::default());
        let ribbon = ribbon_json_for(crate::Kind::Docx, false, false, false, |c| {
            c.gallery && crate::gallery_style_selected(&editor.caret_para_props(), c.act)
        });
        let tabs = ribbon.get("tabs").unwrap().as_array().unwrap();
        let commands: Vec<&Json> = tabs[1]
            .get("groups")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|g| g.get("commands").unwrap().as_array().unwrap())
            .collect();
        let checked = |label| {
            commands
                .iter()
                .find(|c| c.get_str("label") == Some(label))
                .unwrap()
                .get("checked")
        };
        assert_eq!(checked("Heading 1"), Some(&Json::Bool(true)));
        assert_eq!(checked("Normal"), Some(&Json::Bool(false)));
    }

    #[test]
    fn normal_paragraph_selects_only_normal_gallery_item() {
        let mut editor = editor(ParProps::default(), RunProps::default());
        let ribbon = ribbon_json_for(crate::Kind::Docx, false, false, false, |c| {
            c.gallery && crate::gallery_style_selected(&editor.caret_para_props(), c.act)
        });
        let commands = ribbon.get("tabs").unwrap().as_array().unwrap()[1]
            .get("groups")
            .unwrap()
            .as_array()
            .unwrap()[3]
            .get("commands")
            .unwrap()
            .as_array()
            .unwrap();
        let selected: Vec<&str> = commands
            .iter()
            .filter(|c| c.get("checked") == Some(&Json::Bool(true)))
            .filter_map(|c| c.get_str("label"))
            .collect();
        assert_eq!(selected, ["Normal"]);
        editor.set_space_before(Some(0));
        editor.set_space_after(Some(0));
        editor.set_line_spacing(240, "auto");
        assert!(crate::gallery_style_selected(
            &editor.caret_para_props(),
            crate::Act::NoSpacing
        ));
        assert!(!crate::gallery_style_selected(
            &editor.caret_para_props(),
            crate::Act::Normal
        ));
    }

    #[test]
    fn ribbon_resolver_falls_back_to_the_screentip_after_id_and_label() {
        use crate::{Act, ProjectAct};
        let task = crate::project_ribbon()
            .tabs
            .into_iter()
            .find(|t| t.name == "Task")
            .unwrap();
        let commands = tab_commands(&task);
        for query in ["pr-indent", "Indent", "Indent Task"] {
            assert!(
                matches!(
                    resolve_commands(&commands, "Task", query),
                    Ok(Act::Project(ProjectAct::Indent))
                ),
                "{query}"
            );
        }
        assert!(matches!(
            resolve_commands(&commands, "Task", "Link the Selected Tasks"),
            Ok(Act::Project(ProjectAct::AddLink))
        ));
        // A label beats another command's screentip, and screentip matches
        // are refused when ambiguous, as labels are.
        let cmd = |id: &str, label: &str, tip: &str, act| RibbonCommand {
            id: id.into(),
            label: label.into(),
            tip_title: tip.into(),
            tip_body: String::new(),
            key_tip: String::new(),
            act,
            gallery: false,
            menu: None,
            plugin: false,
            section: String::new(),
            palette: None,
        };
        let commands = vec![
            cmd("one", "Move", "Move Task", Act::Bold),
            cmd("two", "Other", "Move", Act::Italic),
            cmd("three", "Third", "Shared", Act::Underline),
            cmd("four", "Fourth", "Shared", Act::Bold),
        ];
        assert!(matches!(
            resolve_commands(&commands, "Task", "Move"),
            Ok(Act::Bold)
        ));
        assert!(matches!(
            resolve_commands(&commands, "Task", "Move Task"),
            Ok(Act::Bold)
        ));
        let err = resolve_commands(&commands, "Task", "Shared").unwrap_err();
        assert!(err.contains("three, four"), "{err}");
    }

    /// The Report tab's View Reports menus and their reports (#1123), each
    /// report naming the menu it sits in.
    #[test]
    fn project_report_tab_lists_view_reports() {
        let json = ribbon_json_for(crate::Kind::Project, false, false, false, |_| false);
        let report = json
            .get("tabs")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t.get_str("name") == Some("Report"))
            .unwrap();
        assert_eq!(report.get_str("kind"), Some("ribbon"));
        assert_eq!(report.get_str("key_tip"), Some("S"));
        let groups = report.get("groups").unwrap().as_array().unwrap();
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].get_str("title"), Some("View Reports"));
        let commands = groups[0].get("commands").unwrap().as_array().unwrap();
        let labels: Vec<_> = commands.iter().filter_map(|c| c.get_str("label")).collect();
        for label in ["Dashboards", "Resources", "Costs", "In Progress"] {
            assert!(labels.contains(&label), "{label}: {labels:?}");
        }
        for kind in projcore::report::ReportKind::ALL {
            let c = commands
                .iter()
                .find(|c| c.get_str("label") == Some(kind.title()))
                .unwrap_or_else(|| panic!("{kind:?}: {labels:?}"));
            let menu = commands
                .iter()
                .find(|m| m.get_str("label") == Some(kind.menu()))
                .and_then(|m| m.get_str("id"));
            assert_eq!(c.get_str("menu"), menu, "{kind:?}");
        }
        assert_eq!(commands.len(), 4 + projcore::report::ReportKind::ALL.len());
        assert!(ribbon_tab_by_name(crate::Kind::Project, "Report").is_ok());
    }

    /// #397: every command reports `enabled` from the predicate its button
    /// draws with, and a split's menu items name the split they sit in.
    #[test]
    fn ribbon_read_reports_enabled_and_the_menu_a_command_sits_in() {
        for kind in [crate::Kind::Docx, crate::Kind::Project] {
            let json = ribbon_json_for(kind, true, true, false, |_| false);
            let ribbon = crate::ribbon_for(kind);
            let mut defs: Vec<RibbonCommand> = ribbon.tabs.iter().flat_map(tab_commands).collect();
            if kind == crate::Kind::Docx {
                defs.extend(tab_commands(&crate::table_tab::table_design_tab()));
                defs.extend(tab_commands(&crate::table_tab::table_layout_tab()));
            } else {
                defs.extend(tab_commands(&crate::gantt_format_tab()));
            }
            let read: Vec<&Json> = json
                .get("tabs")
                .unwrap()
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|t| t.get("groups").unwrap().as_array().unwrap())
                .flat_map(|g| g.get("commands").unwrap().as_array().unwrap())
                .collect();
            assert_eq!(read.len(), defs.len());
            for (c, def) in read.iter().zip(&defs) {
                assert_eq!(c.get_str("id"), Some(def.id.as_str()));
                assert_eq!(
                    c.get("enabled"),
                    Some(&Json::Bool(crate::act_enabled(def.act))),
                    "{}",
                    def.id
                );
            }
        }
        let json = ribbon_json_for(crate::Kind::Project, false, false, false, |_| false);
        let schedule = json
            .get("tabs")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t.get_str("name") == Some("Project"))
            .unwrap()
            .get("groups")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .get("commands")
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c.get_str("label").unwrap(), c.get_str("menu")))
            .collect::<Vec<_>>();
        assert_eq!(
            schedule,
            [
                ("Calculate Project", None),
                ("Set Baseline", None),
                ("Set Baseline...", Some("pr-baseline")),
                ("Clear Baseline...", Some("pr-baseline")),
            ]
        );
    }

    /// #397: `ribbon-click` still finds the commands that moved into Set
    /// Baseline's menu by the names a test already uses.
    #[test]
    fn ribbon_click_names_still_reach_set_and_clear_baseline() {
        let ribbon = crate::ribbon_for(crate::Kind::Project);
        let project = ribbon.tabs.iter().find(|t| t.name == "Project").unwrap();
        let commands = tab_commands(project);
        let act = |q| resolve_commands(&commands, "Project", q);
        assert!(matches!(
            act("Set Baseline"),
            Ok(crate::Act::Project(crate::ProjectAct::Baseline))
        ));
        for q in ["Clear Baseline", "Clear Baseline...", "pr-baseline-clear"] {
            assert!(
                matches!(
                    act(q),
                    Ok(crate::Act::Project(crate::ProjectAct::ClearBaseline))
                ),
                "{q}"
            );
        }
    }

    /// #397: `menu-open {"ribbon": [...]}` finds a split button by its
    /// primary's label, and says why when the named command has no menu.
    #[test]
    fn a_ribbon_menu_target_names_a_split_button() {
        let ribbon = crate::ribbon_for(crate::Kind::Project);
        let project = ribbon.tabs.iter().find(|t| t.name == "Project").unwrap();
        assert_eq!(
            split_primary(project, "Schedule", "Set Baseline"),
            Ok("pr-baseline")
        );
        assert_eq!(
            split_primary(project, "Schedule", "Calculate Project"),
            Err("'Calculate Project' has no menu".into())
        );
        assert_eq!(
            split_primary(project, "Schedule", "Nope"),
            Err("no command 'Nope' in group 'Schedule' on tab 'Project'".into())
        );
        assert_eq!(
            split_primary(project, "Nope", "Set Baseline"),
            Err("no group 'Nope' on tab 'Project'".into())
        );
    }

    /// #397: the verbs that stand for a press close an open menu; reads,
    /// keys and the menu verbs do not.
    #[test]
    fn pointer_verbs_close_an_open_menu_and_reads_do_not() {
        for verb in [
            "click-cell",
            "drag",
            "fill-drag",
            "save-as",
            "convert",
            "ribbon-click",
            "title-tab",
            "close-tab",
            "close-window",
            "window-new",
            "window-select",
            "help-open",
            "recent-open",
            "selection-set",
            "doc-click",
            "open",
            "select-chart",
            "focus-field",
        ] {
            assert!(closes_menu(verb, &Json::obj(vec![])), "{verb}");
        }
        for verb in [
            "menu-open",
            "menu-read",
            "menu-click",
            "menu-close",
            "project-overlay",
            "key",
            "type",
            "ime-mark",
            "ime-commit",
            "ime-unmark",
            "win-char",
            "ribbon-read",
            "ribbon-layout",
            // It acts on the flyout itself, as the `menu-*` verbs on a menu.
            "ribbon-flyout",
            "clipboard",
            "dialog-read",
            "field-read",
            "dialog-catalog-check",
            "status-read",
            "last-url",
            "help-read",
            "pdf-read",
            "doc",
            "rows",
            "cell",
            "trace-read",
            "selection",
            "capture",
            "rect",
            "ping",
            "task.set",
            "pointer-click",
            "pointer-drag",
            "pointer-wheel",
            "fill-handle-into",
            "backstage-layout",
            "recent-files",
        ] {
            assert!(!closes_menu(verb, &Json::obj(vec![])), "{verb}");
        }
        let action = |a: &str| Json::obj(vec![("action", Json::Str(a.into()))]);
        assert!(closes_menu("backstage", &action("open")));
        assert!(closes_menu("backstage", &action("close")));
        assert!(!closes_menu("backstage", &action("read")), "a read");
        // #627: inspecting reads; a Remove All presses.
        assert!(!closes_menu("inspect", &Json::obj(vec![])), "a read");
        let remove = Json::obj(vec![("remove", Json::Str("comments".into()))]);
        assert!(closes_menu("inspect", &remove));
        // #1018: reading the layout is a read; showing a tab first is a press.
        assert!(!closes_menu("ribbon-layout", &Json::obj(vec![])), "a read");
        let tab = Json::obj(vec![("tab", Json::Str("Data".into()))]);
        assert!(closes_menu("ribbon-layout", &tab));
    }

    /// #1947: `ext-doc-call` takes exactly one host call, and refuses what
    /// the view has no command for.
    #[test]
    fn ext_doc_call_parses_one_host_call() {
        use crate::ext::DocFormat as F;
        use docxcore::model::Align;
        let call = |text: &str| ext_doc_call(&Json::parse(text).unwrap());
        assert_eq!(
            call(r#"{"format":"bold"}"#),
            Ok(ExtDocCall::Format(F::Bold))
        );
        assert_eq!(
            call(r#"{"format":"align-justify"}"#),
            Ok(ExtDocCall::Format(F::Align(Align::Justify)))
        );
        assert_eq!(
            call(r#"{"font":"Georgia"}"#),
            Ok(ExtDocCall::Format(F::Font("Georgia".into())))
        );
        assert_eq!(
            call(r#"{"size":10.5}"#),
            Ok(ExtDocCall::Format(F::Size(10.5)))
        );
        assert_eq!(
            call(r#"{"color":null}"#),
            Ok(ExtDocCall::Format(F::Color(None)))
        );
        assert_eq!(
            call(r#"{"highlight":"yellow"}"#),
            Ok(ExtDocCall::Format(F::Highlight(Some("yellow".into()))))
        );
        assert_eq!(call(r#"{"undo":true}"#), Ok(ExtDocCall::Undo));
        assert_eq!(call(r#"{"redo":true}"#), Ok(ExtDocCall::Redo));
        // #1977: the host's Insert, Copy and Cut.
        assert_eq!(
            call(r#"{"insert_text":"a\nb"}"#),
            Ok(ExtDocCall::InsertText("a\nb".into()))
        );
        assert_eq!(call(r#"{"copy":true}"#), Ok(ExtDocCall::Copy));
        assert_eq!(call(r#"{"cut":true}"#), Ok(ExtDocCall::Cut));
        // #1952: the host's link dialog.
        assert_eq!(
            call(r#"{"insert_link":{"text":"Beta","url":"https://b.example/"}}"#),
            Ok(ExtDocCall::Format(F::InsertLink {
                text: "Beta".into(),
                url: "https://b.example/".into()
            }))
        );
        assert_eq!(
            call(r##"{"edit_link":{"text":"","url":"#top"}}"##),
            Ok(ExtDocCall::Format(F::EditLink {
                text: String::new(),
                url: "#top".into()
            }))
        );
        assert_eq!(
            call(r#"{"remove_link":true}"#),
            Ok(ExtDocCall::Format(F::RemoveLink))
        );
        // #1953: a picture's bytes as hex, and Paste.
        assert_eq!(
            call(r#"{"insert_picture":{"hex":"89504E47ff","content_type":"image/png"}}"#),
            Ok(ExtDocCall::InsertPicture(
                vec![0x89, 0x50, 0x4e, 0x47, 0xff],
                "image/png".into()
            ))
        );
        assert_eq!(call(r#"{"paste":true}"#), Ok(ExtDocCall::Paste));
        for bad in [
            r#"{"insert_picture":"89504e47"}"#,
            r#"{"insert_picture":{"hex":"895"}}"#,
            r#"{"insert_picture":{"hex":"8950","content_type":3}}"#,
            r#"{"insert_picture":{"hex":"zz","content_type":"image/png"}}"#,
            r#"{"insert_picture":{"hex":"895","content_type":"image/png"}}"#,
            r#"{"paste":false}"#,
            r#"{"paste":true,"copy":true}"#,
            r#"{"insert_link":"https://b.example/"}"#,
            r#"{"insert_link":{"url":"https://b.example/"}}"#,
            r#"{"edit_link":{"text":"a","url":3}}"#,
            r#"{"remove_link":false}"#,
            r#"{"remove_link":true,"cut":true}"#,
            r#"{"insert_text":3}"#,
            r#"{"insert_text":null}"#,
            r#"{"cut":false}"#,
            r#"{"copy":"yes"}"#,
            r#"{"copy":true,"cut":true}"#,
            "{}",
            r#"{"format":"bold","undo":true}"#,
            r#"{"format":"sparkle"}"#,
            r#"{"size":"big"}"#,
            r#"{"color":3}"#,
            r#"{"undo":false}"#,
        ] {
            assert!(call(bad).is_err(), "{bad}");
        }
    }

    /// #2003: `ext-doc-set`'s page inset and background, each `null` for
    /// the default or a value, and what it refuses.
    #[test]
    fn ext_doc_set_parses_the_page_inset_and_background() {
        let page = |text: &str| ext_doc_page_args(&Json::parse(text).unwrap());
        assert_eq!(page("{}"), Ok((None, None)));
        assert_eq!(
            page(r##"{"page_inset":null,"page_background":null}"##),
            Ok((Some(None), Some(None)))
        );
        let (inset, bg) = page(
            r##"{"page_inset":{"top":12,"right":22,"bottom":12,"left":22},"page_background":"#262626"}"##,
        )
        .unwrap();
        assert_eq!(
            inset,
            Some(Some(Edges {
                top: px(12.),
                right: px(22.),
                bottom: px(12.),
                left: px(22.),
            }))
        );
        assert_eq!(bg, Some(Some(crate::hsla_u(0x262626))));
        let (_, bg) = page(r##"{"page_background":"262626"}"##).unwrap();
        assert_eq!(bg, Some(Some(crate::hsla_u(0x262626))));
        for bad in [
            r##"{"page_inset":{"top":12,"right":22,"bottom":12}}"##,
            r##"{"page_inset":24}"##,
            r##"{"page_inset":{"top":"a","right":0,"bottom":0,"left":0}}"##,
            r##"{"page_background":"#2626"}"##,
            r##"{"page_background":"#26262g"}"##,
            r##"{"page_background":true}"##,
        ] {
            assert!(page(bad).is_err(), "{bad}");
        }
    }

    /// #1021: `last-url` reads the page Feedback opened and what its body says.
    #[test]
    fn last_url_reports_the_page_and_the_body() {
        let none = last_url_json(None);
        assert_eq!(none.get("url"), Some(&Json::Null));
        let url = crate::about::info().feedback_url("suite");
        let got = last_url_json(Some(&url));
        assert_eq!(got.get_str("url"), Some(url.as_str()));
        assert_eq!(
            got.get_str("page"),
            Some("https://github.com/yeroo/docxy/issues/new")
        );
        assert_eq!(got.get("has_commit"), Some(&Json::Bool(true)));
        assert_eq!(got.get("has_host"), Some(&Json::Bool(false)));
        let host = last_url_json(Some("https://x/new?body=host%3A%20box%0A"));
        assert_eq!(host.get("has_host"), Some(&Json::Bool(true)));
        assert_eq!(host.get("has_commit"), Some(&Json::Bool(false)));
        assert_eq!(percent_decode("a%2"), "a%2", "a cut escape stays");
        // A PR title naming a host is not the host row.
        let mut b = crate::about::info().clone();
        b.last_pr_title = Some("fix host: name in the title bar".into());
        let titled = last_url_json(Some(&b.feedback_url("suite")));
        assert_eq!(titled.get("has_host"), Some(&Json::Bool(false)));
        assert_eq!(titled.get("has_commit"), Some(&Json::Bool(true)));
    }

    /// #627: `inspect` reports every category, a count for all but properties.
    #[test]
    fn inspection_json_reports_four_categories() {
        let found = crate::inspector::Inspection {
            comments: 2,
            comment_markers: true,
            revisions: 0,
            hidden: 1,
            hidden_unremovable: 2,
            properties: true,
        };
        let json = inspection_json(&found);
        let comments = json.get("comments").unwrap();
        assert_eq!(comments.get("found"), Some(&Json::Bool(true)));
        assert_eq!(comments.get("count"), Some(&Json::Num(2.0)));
        let revisions = json.get("revisions").unwrap();
        assert_eq!(revisions.get("found"), Some(&Json::Bool(false)));
        let hidden = json.get("hidden").unwrap();
        assert_eq!(hidden.get("count"), Some(&Json::Num(3.0)));
        assert_eq!(hidden.get("unremovable"), Some(&Json::Num(2.0)));
        let properties = json.get("properties").unwrap();
        assert_eq!(properties.get("found"), Some(&Json::Bool(true)));
        assert_eq!(properties.get("count"), None);
    }

    /// #545: a real pointer event reaches the menu's own backdrop or item, so
    /// pointer verbs must NOT pre-close an open menu the way the
    /// handler-calling press verbs do — pre-closing would eat a pointer click
    /// aimed at a menu item.
    #[test]
    fn pointer_verbs_do_not_preclose_the_menu() {
        let no_args = Json::obj(vec![]);
        assert!(!closes_menu("pointer-click", &no_args));
        assert!(!closes_menu("pointer-drag", &no_args));
        assert!(!closes_menu("pointer-wheel", &no_args));
        assert!(!closes_menu("pointer-leave", &no_args));
    }

    /// #1121: the verbs that queue pointer input from region geometry draw
    /// first; `click-cell` calls its handlers directly and reads, keys
    /// (gpui draws before a key-down itself) and handler verbs do not.
    #[test]
    fn pointer_verbs_draw_before_they_hit_test() {
        for verb in [
            "pointer-click",
            "pointer-drag",
            "pointer-move",
            "pointer-wheel",
            "fill-handle-into",
        ] {
            assert!(hit_tests_rendered_frame(verb), "{verb}");
        }
        for verb in [
            "pointer-leave",
            "click-cell",
            "drag",
            "key",
            "real-key",
            "real-type",
            "rect",
            "frame",
        ] {
            assert!(!hit_tests_rendered_frame(verb), "{verb}");
        }
    }

    /// #397: no menu opens or runs while File or the more-tabs list covers
    /// the tab, since the window draws none then.
    #[test]
    fn menus_are_refused_under_the_backstage_and_the_more_tabs_list() {
        assert_eq!(cover_refusal(false, false), Ok(()));
        assert!(
            cover_refusal(true, false)
                .unwrap_err()
                .contains("backstage")
        );
        assert!(
            cover_refusal(false, true)
                .unwrap_err()
                .contains("more-tabs list")
        );
    }

    /// #397: `menu-click` takes a label or a path of labels, not both.
    #[test]
    fn menu_click_takes_a_label_or_a_path() {
        let parse = |text: &str| Json::parse(text).unwrap();
        assert_eq!(
            menu_path(&parse(r#"{"label":"Insert Task"}"#)),
            Ok(vec!["Insert Task"])
        );
        assert_eq!(
            menu_path(&parse(r#"{"path":["Insert","Insert Task"]}"#)),
            Ok(vec!["Insert", "Insert Task"])
        );
        for bad in [
            r#"{}"#,
            r#"{"label":"A","path":["A"]}"#,
            r#"{"label":3}"#,
            r#"{"path":"A"}"#,
            r#"{"path":["A",1]}"#,
        ] {
            assert!(menu_path(&parse(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn ribbon_resolver_rejects_ambiguous_labels_and_status_is_live_text() {
        let commands = vec![
            RibbonCommand {
                id: "one".into(),
                label: "Same".into(),
                tip_title: String::new(),
                tip_body: String::new(),
                key_tip: String::new(),
                act: crate::Act::Bold,
                gallery: false,
                menu: None,
                plugin: false,
                section: String::new(),
                palette: None,
            },
            RibbonCommand {
                id: "two".into(),
                label: "Same".into(),
                tip_title: String::new(),
                tip_body: String::new(),
                key_tip: String::new(),
                act: crate::Act::Italic,
                gallery: false,
                menu: None,
                plugin: false,
                section: String::new(),
                palette: None,
            },
        ];
        let err = resolve_commands(&commands, "Home", "Same").err().unwrap();
        assert!(err.contains("one, two"));
        assert!(resolve_commands(&commands, "Home", "one").is_ok());
        let json = status_json(&[("state", "Ready".into()), ("message", "saved".into())]);
        let items = json.get("items").unwrap().as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].get_str("id"), Some("state"));
        assert_eq!(items[0].get_str("text"), Some("Ready"));
        assert_eq!(items[1].get_str("id"), Some("message"));
        assert_eq!(items[1].get_str("text"), Some("saved"));
    }

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    // ---- flag parsing ----

    /// The ordinary launch: files only, and no harness.
    #[test]
    fn plain_files_do_not_enable_the_harness() {
        let cli = parse_args(args(&[r"C:\docs\a.docx", "b.xlsx"]));
        assert!(!cli.harness);
        assert_eq!(
            cli.files,
            vec![PathBuf::from(r"C:\docs\a.docx"), PathBuf::from("b.xlsx")]
        );
        assert!(cli.unknown_flags.is_empty());
    }

    /// The flag is recognized wherever it appears, and never counted as a file.
    #[test]
    fn harness_flag_is_recognized_and_is_not_a_file() {
        let cli = parse_args(args(&["a.xlsx", HARNESS_FLAG, "b.xlsx"]));
        assert!(cli.harness);
        assert_eq!(
            cli.files,
            vec![PathBuf::from("a.xlsx"), PathBuf::from("b.xlsx")]
        );
    }

    /// #1023: `--version` and `-V` are flags, not files or unknown options; after
    /// `--` they are files.
    #[test]
    fn version_flag_is_parsed() {
        for flag in ["--version", "-V"] {
            let cli = parse_args(args(&[flag]));
            assert!(cli.version, "{flag}");
            assert!(
                cli.files.is_empty() && cli.unknown_flags.is_empty(),
                "{flag}"
            );
        }
        assert!(!parse_args(args(&["a.xlsx"])).version);
        let cli = parse_args(args(&["--", "--version"]));
        assert!(!cli.version);
        assert_eq!(cli.files, [PathBuf::from("--version")]);
    }

    /// No arguments at all is the double-click case: nothing on, nothing to open.
    #[test]
    fn empty_command_line_is_a_plain_launch() {
        assert_eq!(parse_args(args(&[])), Cli::default());
    }

    /// A near-miss must be reported, not swallowed. If `--harnes` were treated
    /// as a file it would vanish (no such file) and the app would come up
    /// looking normal while the test waited forever for a socket.
    #[test]
    fn unknown_flags_are_reported_rather_than_treated_as_files() {
        let cli = parse_args(args(&["--harnes", "--verbose"]));
        assert!(!cli.harness);
        assert!(cli.files.is_empty());
        assert_eq!(cli.unknown_flags, vec!["--harnes", "--verbose"]);
    }

    /// After `--`, a file that happens to look like our flag is still a file.
    #[test]
    fn double_dash_ends_flag_parsing() {
        let cli = parse_args(args(&["--", HARNESS_FLAG]));
        assert!(!cli.harness);
        assert_eq!(cli.files, vec![PathBuf::from(HARNESS_FLAG)]);
    }

    /// `--read-only` turns read-only on for the whole line and is not a file.
    #[test]
    fn read_only_flag_is_recognized_and_is_not_a_file() {
        let cli = parse_args(args(&["a.xlsx", READ_ONLY_FLAG, "b.docx"]));
        assert!(cli.read_only);
        assert!(!cli.harness);
        assert!(cli.unknown_flags.is_empty());
        assert_eq!(
            cli.files,
            vec![PathBuf::from("a.xlsx"), PathBuf::from("b.docx")]
        );
        assert!(!parse_args(args(&["a.xlsx"])).read_only);
    }

    /// Excel's `/r` and `/R` are the flag on Windows only; elsewhere they are
    /// absolute paths. Nothing else that merely starts with `/r` is a flag.
    #[test]
    fn slash_r_is_a_flag_on_windows_only() {
        for spelling in ["/r", "/R"] {
            assert!(is_read_only_flag(OsStr::new(spelling), true), "{spelling}");
            assert!(
                !is_read_only_flag(OsStr::new(spelling), false),
                "{spelling}"
            );
        }
        assert!(is_read_only_flag(OsStr::new(READ_ONLY_FLAG), false));
        for other in ["/ro", "/read-only", "-r", "/x", "--READ-ONLY"] {
            assert!(!is_read_only_flag(OsStr::new(other), true), "{other}");
        }
        let cli = parse_args(args(&["/r", "a.xlsx"]));
        assert_eq!(cli.read_only, cfg!(windows));
        let files: Vec<PathBuf> = if cfg!(windows) {
            vec![PathBuf::from("a.xlsx")]
        } else {
            vec![PathBuf::from("/r"), PathBuf::from("a.xlsx")]
        };
        assert_eq!(cli.files, files);
    }

    /// After `--`, the read-only spellings are files.
    #[test]
    fn double_dash_makes_read_only_spellings_files() {
        let cli = parse_args(args(&["--", READ_ONLY_FLAG, "/r"]));
        assert!(!cli.read_only);
        assert_eq!(
            cli.files,
            vec![PathBuf::from(READ_ONLY_FLAG), PathBuf::from("/r")]
        );
    }

    // ---- the env alternative ----

    #[test]
    fn env_flag_reads_on_and_off_values() {
        assert!(!env_flag(None));
        assert!(!env_flag(Some(OsString::from(""))));
        assert!(!env_flag(Some(OsString::from("0"))));
        assert!(!env_flag(Some(OsString::from("false"))));
        assert!(!env_flag(Some(OsString::from(" OFF "))));
        assert!(env_flag(Some(OsString::from("1"))));
        assert!(env_flag(Some(OsString::from("true"))));
        assert!(env_flag(Some(OsString::from("yes"))));
    }

    // ---- the isolation gate ----

    /// The happy path: an override that is somewhere else entirely.
    #[test]
    fn gate_accepts_a_sandbox_root() {
        let os = PathBuf::from(r"C:\Users\someone\AppData\Roaming");
        let root = gate(Some(OsStr::new(r"D:\runs\harness-42")), Some(&os))
            .expect("a sandbox root is accepted");
        assert_eq!(root, PathBuf::from(r"D:\runs\harness-42"));
    }

    /// No override: refuse, and say why. This is the case the whole gate exists
    /// for — starting here would write into the user's real profile.
    #[test]
    fn gate_refuses_without_an_override() {
        let err = gate(None, Some(Path::new(r"C:\Users\someone\AppData\Roaming")))
            .expect_err("no override must be refused");
        assert!(
            err.contains(CONFIG_DIR_ENV),
            "message names the variable: {err}"
        );
    }

    /// An exported-but-blank variable is a shell accident, and `config_root`
    /// already treats it as unset — so the gate must refuse it too, rather than
    /// approve a sandbox that is really the config directory.
    #[test]
    fn gate_refuses_a_blank_override() {
        let err = gate(
            Some(OsStr::new("")),
            Some(Path::new(r"C:\Users\someone\AppData\Roaming")),
        )
        .expect_err("a blank override must be refused");
        assert!(err.contains(CONFIG_DIR_ENV));
    }

    /// Pointing the override at the real config directory is the mistyped
    /// invocation that would drive the user's own instance. Refuse it, and
    /// refuse the trailing-separator and wrong-case spellings of it too.
    #[test]
    fn gate_refuses_the_real_config_directory() {
        let os = PathBuf::from(r"C:\Users\someone\AppData\Roaming");
        for spelling in [
            r"C:\Users\someone\AppData\Roaming",
            r"C:\Users\someone\AppData\Roaming\",
            r"C:/Users/someone/AppData/Roaming",
        ] {
            let err = gate(Some(OsStr::new(spelling)), Some(&os))
                .expect_err(&format!("{spelling} must be refused"));
            assert!(
                err.contains("real config directory"),
                "message says what is wrong: {err}"
            );
        }
    }

    /// With no OS config directory to compare against (an odd profile), an
    /// override is still enough — there is nothing it could collide with.
    #[test]
    fn gate_accepts_when_the_os_config_dir_is_unknown() {
        assert_eq!(
            gate(Some(OsStr::new("target/harness-cfg")), None),
            Ok(PathBuf::from("target/harness-cfg"))
        );
    }

    #[test]
    fn same_dir_ignores_separator_style_trailing_slash_and_case() {
        assert!(same_dir(
            Path::new(r"C:\Users\a\AppData\Roaming"),
            Path::new(r"C:\Users\a\AppData\Roaming\")
        ));
        assert!(same_dir(
            Path::new(r"C:\Users\a\AppData\Roaming"),
            Path::new("C:/Users/a/AppData/Roaming")
        ));
        assert!(!same_dir(
            Path::new(r"C:\Users\a\AppData\Roaming"),
            Path::new(r"C:\Users\a\AppData\Roaming2")
        ));
        if cfg!(windows) {
            assert!(same_dir(
                Path::new(r"C:\Users\a\AppData\Roaming"),
                Path::new(r"c:\users\a\appdata\roaming")
            ));
        }
    }

    /// A directory that is certainly there, for the tests that need to
    /// canonicalize something real.
    ///
    /// ⚠️ Not `std::env::temp_dir()`, which reads TMP/TEMP. Reading the
    /// environment here would race `session_and_hot_both_follow_the_override`
    /// in main.rs — same test binary, and cargo runs tests on several threads
    /// — and a getenv concurrent with that test's setenv is the undefined
    /// behaviour those calls are `unsafe` for. `CARGO_MANIFEST_DIR` is
    /// substituted at compile time, so nothing is read at run time at all.
    fn an_existing_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    }

    /// Both the lexical and filesystem-aware comparisons see through a spelling
    /// that walks out and back in.
    #[test]
    fn resolves_same_sees_through_a_dot_dot_spelling() {
        let real = an_existing_dir();
        let Some(leaf) = real.file_name().map(std::ffi::OsString::from) else {
            return; // a root directory; there is nothing to walk out of
        };
        let round_trip = real.join("..").join(leaf);
        assert!(same_dir(&round_trip, &real), "dot-dot is normalized");
        assert!(resolves_same(&round_trip, &real));
    }

    #[test]
    fn gate_refuses_a_nonexistent_component_followed_by_dot_dot() {
        let real = an_existing_dir();
        let alias = real.join("no-such-harness-dir-9f3a").join("..");
        let err = gate(Some(alias.as_os_str()), Some(&real))
            .expect_err("the unresolved spelling still names the real config root");
        assert!(err.contains("real config directory"), "{err}");
    }

    #[test]
    fn nearest_ancestor_resolution_handles_a_junction_target_with_a_missing_tail() {
        let real = PathBuf::from("real-config");
        let alias = PathBuf::from("run")
            .join("config-link")
            .join("missing")
            .join("..");
        // Model the contract supplied by `canonicalize`: the junction itself
        // resolves to the real directory, while descendants below the missing
        // component do not exist. Injecting it keeps this regression test
        // deterministic on Windows machines where creating symlinks needs an
        // elevated token or Developer Mode.
        let mut canonicalize = |path: &Path| {
            if path == Path::new("run").join("config-link") || path == real {
                Ok(real.clone())
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "synthetic missing path",
                ))
            }
        };
        assert!(
            resolves_same_with(&alias, &real, &mut canonicalize),
            "a missing tail beneath a junction still resolves to the real root"
        );
    }

    /// Distinct unresolved tails must remain unequal even though their nearest
    /// existing ancestors can be resolved.
    #[test]
    fn resolves_same_keeps_distinct_unresolved_tails_unequal() {
        let real = an_existing_dir();
        assert!(!resolves_same(
            &real.join("no-such-harness-dir-9f3a"),
            &real
        ));
        assert!(!resolves_same(
            Path::new("/no-such-harness-dir-9f3a"),
            Path::new("/no-such-harness-dir-9f3b")
        ));
    }

    // ---- discovery placement ----

    /// The discovery file must sit under the sandbox, not wherever
    /// `ctlcore::config_ctl_dir` would put it — that reads APPDATA and could
    /// name a different sandbox from the one holding session.json.
    #[test]
    fn a_capture_is_written_inside_the_sandbox_beside_the_control_socket() {
        let root = Path::new("/runs/harness-42");
        let p = capture_path(root);
        assert_eq!(p, root.join("suite").join("capture").join("last.rgba"));
        assert!(
            p.starts_with(root),
            "a capture must never leave the sandbox"
        );
    }

    /// The contract the driver's crop depends on: a region's desktop rect,
    /// minus the capture's content origin, is where that region sits in the
    /// offscreen image. Checked against the very function `rect` answers with,
    /// on fractional origins, a Retina scale, and a display left of the main one.
    #[test]
    fn a_region_rect_minus_the_content_origin_is_where_it_sits_in_the_image() {
        let cases = [
            ((370.0, 140.0), 1.0),
            ((370.5, 140.25), 2.0),
            ((-1920.0, -100.0), 1.0),
            ((0.5, 0.25), 1.5),
        ];
        for (origin, scale) in cases {
            let o = content_origin(origin, scale);
            let corner = screen_rect((0.0, 0.0, 1.0, 1.0), origin, scale);
            assert_eq!(
                (corner.x - o.0, corner.y - o.1),
                (0, 0),
                "the window's own top-left must be image pixel (0,0) at {origin:?} x{scale}"
            );
            for (x, y) in [(10.0_f32, 20.0_f32), (333.3, 77.7)] {
                let r = screen_rect((x, y, 5.0, 5.0), origin, scale);
                let (ix, iy) = ((r.x - o.0) as f32, (r.y - o.1) as f32);
                assert!(
                    (ix - x * scale).abs() <= 1.0 && (iy - y * scale).abs() <= 1.0,
                    "region at ({x},{y}) lands at ({ix},{iy}), not ~({},{}), at {origin:?} x{scale}",
                    x * scale,
                    y * scale
                );
            }
        }
    }

    #[test]
    fn a_build_without_capture_names_the_feature_to_build_with() {
        assert!(
            CAPTURE_UNAVAILABLE.contains("harness-capture"),
            "{CAPTURE_UNAVAILABLE}"
        );
    }

    #[test]
    fn control_dir_is_under_the_sandbox_root() {
        let root = Path::new(r"D:\runs\harness-42");
        let dir = control_dir(root);
        assert_eq!(dir, root.join("suite").join("ctl"));
        assert!(dir.starts_with(root));
    }

    // ---- verb arguments (pure) ----

    fn obj(pairs: &[(&str, Json)]) -> Json {
        Json::Obj(
            pairs
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )
    }

    fn s(v: &str) -> Json {
        Json::Str(v.to_string())
    }

    /// A cell reference names one cell, in any of the spellings a user types.
    #[test]
    fn parse_cell_takes_the_spellings_a1_notation_has() {
        assert_eq!(parse_cell("A1"), Ok((0, 0)));
        assert_eq!(parse_cell("b3"), Ok((2, 1)));
        assert_eq!(parse_cell(" $C$4 "), Ok((3, 2)));
        assert_eq!(parse_cell("AA100"), Ok((99, 26)));
    }

    /// A cell that does not exist is a refusal, not a clamp: a test driven at
    /// the wrong cell would still pass, which is worse than not running at all.
    #[test]
    fn parse_cell_refuses_what_is_not_a_cell() {
        for bad in ["A0", "0", "banana", "", "A1:B2", "1A", "XFE1", "A1048577"] {
            let err = parse_cell(bad).expect_err(&format!("{bad:?} must be refused"));
            assert!(
                err.contains("not a cell reference"),
                "message says what is wrong: {err}"
            );
        }
    }

    /// The `open` verb's whole guard against a green step about a document
    /// that never loaded. The loaders' success and failure wordings are the
    /// contract, so they are pinned here rather than left to a reader to
    /// notice: `Loaded::empty` hands back a real, editable tab titled with the
    /// file's own name, and the status is the only place the failure shows.
    #[test]
    fn a_status_that_does_not_start_with_loaded_is_a_failed_open() {
        for ok in [
            "loaded",
            "loaded (markdown)",
            "loaded \u{2014} 1 sheet",
            "loaded \u{2014} 3 sheets",
            "loaded (converted from PDF)",
            "recovered text from a damaged file (12 paragraphs)",
            "recovered text (3 paragraphs)",
        ] {
            assert!(!load_failed(ok), "{ok}");
        }
        for bad in [
            "read error: The system cannot find the file specified. (os error 2)",
            "load error: NotZip",
            "xlsx load error: NotZip",
            "new",
        ] {
            assert!(load_failed(bad), "{bad}");
        }
    }

    /// #610: Open and Repair's status names what it emptied or dropped, and
    /// `open mode: repair` must still read it as a load that worked; a
    /// repair that had to give up is a failed open.
    #[test]
    fn repair_status_is_not_a_load_failure() {
        let dir = crate::open_mode_tests::Scratch::new();
        let src = crate::open_mode_tests::damaged_book(&dir, "book.xlsx");
        let tab = crate::tab_from_path_mode(
            &src,
            crate::open_mode::OpenMode::Repair,
            &crate::trusted::TrustStore::default(),
        )
        .unwrap();
        assert!(
            tab.status.contains("emptied xl/styles.xml"),
            "{}",
            tab.status
        );
        assert!(!load_failed(&tab.status), "{}", tab.status);
        assert!(load_failed(
            "xlsx load error: could not repair: xl/charts/chart1.xml is damaged"
        ));
    }

    #[test]
    fn cell_arg_reports_a_missing_or_mistyped_argument() {
        let args = obj(&[("cell", s("B2"))]);
        assert_eq!(cell_arg(&args, "cell"), Ok((1, 1)));
        assert_eq!(
            cell_arg(&Json::Null, "cell"),
            Err("missing argument 'cell'".to_string())
        );
        assert_eq!(
            cell_arg(&obj(&[("cell", Json::Num(3.0))]), "cell"),
            Err("'cell' must be a string".to_string())
        );
    }

    /// #2195: `arm-task` arms a ticker within bounds, or stops it, and
    /// refuses anything else.
    #[test]
    fn arm_task_takes_a_bounded_ticker_or_stop() {
        let j = |s: &str| Json::parse(s).unwrap();
        assert_eq!(
            ticker_args(&j(r#"{"every_ms":50,"times":600}"#)),
            Ok(TickerArgs::Arm {
                every_ms: 50,
                times: 600
            })
        );
        assert_eq!(ticker_args(&j(r#"{"stop":true}"#)), Ok(TickerArgs::Stop));
        for bad in [
            r#"{}"#,
            r#"{"every_ms":50}"#,
            r#"{"times":5}"#,
            r#"{"every_ms":9,"times":5}"#,
            r#"{"every_ms":1001,"times":5}"#,
            r#"{"every_ms":50,"times":0}"#,
            r#"{"every_ms":50,"times":2001}"#,
            r#"{"every_ms":50.5,"times":5}"#,
            r#"{"every_ms":"50","times":5}"#,
            r#"{"stop":false}"#,
            r#"{"stop":true,"times":5}"#,
            r#"{"every_ms":50,"times":5,"ms":1}"#,
            r#"[]"#,
        ] {
            assert!(ticker_args(&j(bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn arg_usize_and_flag_report_their_own_shapes() {
        let args = obj(&[
            ("index", Json::Num(2.0)),
            ("shift", Json::Bool(true)),
            ("bad", Json::Num(-1.0)),
        ]);
        assert_eq!(arg_usize(&args, "index"), Ok(2));
        assert!(arg_usize(&args, "bad").is_err());
        assert!(arg_usize(&args, "nope").is_err());
        assert_eq!(arg_flag(&args, "shift"), Ok(true));
        assert_eq!(arg_flag(&args, "absent"), Ok(false)); // an omitted flag is off
        assert!(arg_flag(&obj(&[("shift", s("yes"))]), "shift").is_err());
    }

    /// #587: `window-new` takes its tab optionally; a present one must be a
    /// whole number, not below zero — the refusal names the reason.
    #[test]
    fn window_new_tab_arg_is_optional_and_refuses_bad_shapes() {
        assert_eq!(window_new_tab_arg(&obj(&[])), Ok(None));
        assert_eq!(window_new_tab_arg(&obj(&[("tab", Json::Null)])), Ok(None));
        assert_eq!(
            window_new_tab_arg(&obj(&[("tab", Json::Num(0.0))])),
            Ok(Some(0))
        );
        for bad in [Json::Num(-1.0), Json::Num(1.5), Json::Str("0".into())] {
            let err = window_new_tab_arg(&obj(&[("tab", bad)])).unwrap_err();
            assert_eq!(err, "'tab' must be a whole number, not below zero");
        }
    }

    /// #587: the window verbs that stand for a press close an open menu.
    #[test]
    fn window_verbs_close_an_open_menu() {
        let no_args = Json::obj(vec![]);
        for verb in ["window-new", "window-select"] {
            assert!(closes_menu(verb, &no_args), "{verb}");
        }
        // Reads do not press: listing and arranging leave a menu alone.
        assert!(!closes_menu("window-list", &no_args));
        assert!(!closes_menu("window-arrange", &no_args));
    }

    /// Both spellings of a drag reach the same pair of cells.
    #[test]
    fn drag_args_accepts_from_to_and_a_range() {
        assert_eq!(
            drag_args(&obj(&[("from", s("A1")), ("to", s("C5"))])),
            Ok(((0, 0), (4, 2)))
        );
        assert_eq!(
            drag_args(&obj(&[("range", s("A1:C5"))])),
            Ok(((0, 0), (4, 2)))
        );
        // A one-cell range is a drag that goes nowhere, not an error.
        assert_eq!(drag_args(&obj(&[("range", s("B2"))])), Ok(((1, 1), (1, 1))));
    }

    /// A Project's `save-as` takes the types a format plugin writes (an
    /// in-process stand-in for `.mpp` here), by extension or by format, and
    /// its refusal names them; `save-types` lists them after the built-ins.
    #[test]
    fn save_as_and_save_types_take_a_format_plugins_type() {
        use crate::Kind;
        let _plugins = crate::project_formats::tests::Override::new(vec![
            crate::project_formats::tests::mpp_writer(),
        ]);
        let base = Path::new("/sandbox/case");
        let ok = |raw: &str, format: Option<&str>| {
            save_as_target(Kind::Project, Some(base), None, raw, format, true)
        };
        assert_eq!(ok("plan.MPP", None), Ok((base.join("plan.MPP"), "mpp")));
        assert_eq!(ok("plan", Some("mpp")), Ok((base.join("plan.mpp"), "mpp")));
        assert_eq!(ok("plan", None), Ok((base.join("plan.yppx"), "yppx")));
        let refusal = "Project schedules can only be saved as .yppx, .xml (MSPDI) or .mpp";
        assert_eq!(ok("plan.txt", None).unwrap_err(), refusal);
        assert_eq!(ok("plan", Some("docx")).unwrap_err(), refusal);
        assert_eq!(
            ok("plan.xml", Some("mpp")).unwrap_err(),
            "'format' mpp does not match plan.xml, which saves as xml"
        );
        assert_eq!(
            save_types(Kind::Project, false, None).unwrap(),
            [
                ("Project schedule", vec!["yppx"]),
                ("MSPDI", vec!["xml"]),
                ("Project", vec!["mpp"])
            ]
        );
        // A plan opened from .mpp proposes .mpp, first, now that a plugin
        // writes it; a bare name takes it too, as the dialog's first filter.
        let opened = base.join("plan.mpp");
        assert_eq!(
            save_types(Kind::Project, false, Some(&opened)).unwrap()[0],
            ("Project", vec!["mpp"])
        );
        assert_eq!(
            save_as_target(Kind::Project, Some(base), Some(&opened), "copy", None, true),
            Ok((base.join("copy.mpp"), "mpp"))
        );
    }

    /// A format plugin that declares itself the default save type is what a
    /// new plan's Save As opens on, and an import's; a plan opened from a
    /// writable type keeps its own.
    #[test]
    fn save_types_open_on_a_default_plugins_type() {
        use crate::Kind;
        let _plugins = crate::project_formats::tests::Override::new(vec![
            crate::project_formats::tests::default_writer(),
        ]);
        let first = |opened: Option<&str>| {
            save_types(Kind::Project, false, opened.map(Path::new)).unwrap()[0].clone()
        };
        assert_eq!(first(None), ("Fake Project", vec!["fakeproj"]));
        assert_eq!(
            first(Some("/d/plan.mpp")),
            ("Fake Project", vec!["fakeproj"])
        );
        assert_eq!(first(Some("/d/plan.xml")), ("MSPDI", vec!["xml"]));
        assert_eq!(save_types(Kind::Project, false, None).unwrap().len(), 3);
        let base = Path::new("/sandbox/case");
        assert_eq!(
            save_as_target(Kind::Project, Some(base), None, "plan", None, true),
            Ok((base.join("plan.fakeproj"), "fakeproj"))
        );
        let xml = base.join("plan.xml");
        assert_eq!(
            save_as_target(Kind::Project, Some(base), Some(&xml), "copy", None, true),
            Ok((base.join("copy.xml"), "xml"))
        );
    }

    /// `save-types` reads the lists the Save As dialogs are built from.
    #[test]
    fn save_types_are_the_save_as_dialogs_lists() {
        use crate::Kind;
        assert_eq!(
            save_types(Kind::Project, true, None).unwrap(),
            [("Project schedule", vec!["yppx"]), ("MSPDI", vec!["xml"])]
        );
        // A plan opened from MSPDI opens Save As on MSPDI.
        assert_eq!(
            save_types(Kind::Project, true, Some(Path::new("/d/plan.xml"))).unwrap(),
            [("MSPDI", vec!["xml"]), ("Project schedule", vec!["yppx"])]
        );
        assert_eq!(
            save_types(Kind::Xlsx, true, None).unwrap(),
            [("Excel workbook", vec!["xlsx", "xlsm", "xltx", "xltm"])]
        );
        let docs = save_types(Kind::Docx, false, None).unwrap();
        assert_eq!(docs[0], ("Word document", vec!["docx"]));
        assert_eq!(docs[1], ("Markdown", vec!["md", "markdown"]));
        assert!(!docs.iter().any(|(_, exts)| exts.contains(&"html")));
        assert_eq!(
            save_types(Kind::Docx, true, None).unwrap().len(),
            docs.len() + 1
        );
        assert!(save_types(Kind::Look, true, None).is_err());
    }

    /// #804: a workbook's `save-as` refuses the names Excel's Save As does,
    /// the `.xlsx` it adds counted in the 218-character path; a document
    /// keeps its brackets.
    #[test]
    fn save_as_refuses_a_workbook_name_excel_refuses() {
        use crate::Kind;
        let base = Path::new("/sandbox/case");
        let ok = |kind, raw: &str| save_as_target(kind, Some(base), None, raw, None, true);
        // Not `a:b`: on Windows that is a path on drive A.
        for raw in ["a[b]", "a]b.xlsx", "a[b].xlsm", "ab:c", "ab|c"] {
            assert_eq!(
                ok(Kind::Xlsx, raw),
                Err(crate::SHEET_BAD_NAME.into()),
                "{raw}"
            );
        }
        // "/sandbox/case/" is 14 characters, ".xlsx" 5.
        let fits = "x".repeat(crate::SHEET_MAX_PATH - 19);
        assert_eq!(
            ok(Kind::Xlsx, &fits),
            Ok((base.join(format!("{fits}.xlsx")), "xlsx"))
        );
        assert_eq!(
            ok(Kind::Xlsx, &format!("{fits}x")),
            Err(crate::SHEET_BAD_NAME.into())
        );
        assert_eq!(
            ok(Kind::Docx, "a[b].docx"),
            Ok((base.join("a[b].docx"), "docx"))
        );
    }

    /// #699: `save-as` resolves the path the dialog would have answered with,
    /// by the app's own extension rules, and refuses what the dialog would
    /// not produce.
    #[test]
    fn save_as_resolves_the_target_and_format_by_the_apps_rules() {
        use crate::Kind;
        let base = Path::new("/sandbox/case");
        let ok = |kind, raw: &str, format: Option<&str>| {
            save_as_target(kind, Some(base), None, raw, format, true)
        };
        let at = |name: &str| base.join(name);

        assert_eq!(
            ok(Kind::Docx, "out.docx", None),
            Ok((at("out.docx"), "docx"))
        );
        assert_eq!(ok(Kind::Docx, "out.md", None), Ok((at("out.md"), "md")));
        assert_eq!(
            ok(Kind::Docx, "out.markdown", None),
            Ok((at("out.markdown"), "md"))
        );
        assert_eq!(
            ok(Kind::Docx, "out.html", None),
            Ok((at("out.html"), "html"))
        );
        assert_eq!(ok(Kind::Docx, "out", None), Ok((at("out.docx"), "docx")));
        assert_eq!(ok(Kind::Docx, "out", Some("md")), Ok((at("out.md"), "md")));
        assert_eq!(
            ok(Kind::Docx, "out", Some("html")),
            Ok((at("out.docx.html"), "html"))
        );
        // #635, #636: Plain Text, Rich Text and every Word type.
        for (name, format) in [
            ("out.txt", "txt"),
            ("out.rtf", "rtf"),
            ("out.dotx", "dotx"),
            ("out.dotm", "dotm"),
            ("out.docm", "docm"),
        ] {
            assert_eq!(ok(Kind::Docx, name, None), Ok((at(name), format)), "{name}");
        }
        for format in ["txt", "rtf", "dotx", "dotm", "docm"] {
            let name = format!("out.{format}");
            assert_eq!(
                ok(Kind::Docx, "out", Some(format)),
                Ok((at(&name), format)),
                "{format}"
            );
        }
        // #807: a format the extension does not save as is appended, as
        // Word does; the same format keeps the name.
        for (name, format, out) in [
            ("out.rtf", "txt", "out.rtf.txt"),
            ("notes.txt", "docx", "notes.txt.docx"),
            ("Letter.rtf", "dotx", "Letter.rtf.dotx"),
            ("notes.md", "docx", "notes.md.docx"),
            ("notes.odt", "docx", "notes.odt.docx"),
            ("notes.foo", "rtf", "notes.foo.rtf"),
            ("notes.txt", "html", "notes.txt.html"),
            ("notes.txt", "txt", "notes.txt"),
            ("notes.md", "md", "notes.md"),
        ] {
            assert_eq!(
                ok(Kind::Docx, name, Some(format)),
                Ok((at(out), format)),
                "{name} as {format}"
            );
        }
        // #807: a name Word refuses, before any extension is added.
        for raw in [
            "bad:name",
            "a:name",
            "b*d",
            "b?d",
            "b\"d",
            "b<d",
            "b>d",
            "b|d",
            "dir/b:d.docx",
            r"dir\b:d.docx",
        ] {
            assert_eq!(ok(Kind::Docx, raw, None), Err(DOC_BAD_NAME.into()), "{raw}");
            assert_eq!(
                ok(Kind::Docx, raw, Some("docx")),
                Err(DOC_BAD_NAME.into()),
                "{raw} as docx"
            );
        }
        // `..` names no file: refused as before, never `.docx.docx`.
        for raw in ["..", "dir/.."] {
            assert_eq!(
                ok(Kind::Docx, raw, Some("docx")),
                Err(DOC_SAVE_FORMATS.into()),
                "{raw}"
            );
        }
        // A drive-relative path would replace the folder (Windows only
        // parses the prefix).
        #[cfg(windows)]
        for raw in [r"c:sub\x.docx", "c:sub/x.docx"] {
            assert_eq!(ok(Kind::Docx, raw, None), Err(DOC_BAD_NAME.into()), "{raw}");
        }
        assert!(doc_name_ok(r"C:\dir\x.docx"));
        assert!(doc_name_ok("/dir/x.docx"));
        // Unix has no `\` separator: the resolved name holds it, refused.
        #[cfg(unix)]
        assert_eq!(
            ok(Kind::Docx, r"dir\x.docx", None),
            Err(DOC_BAD_NAME.into())
        );
        assert_eq!(
            ok(Kind::Docx, "out.odt", None),
            Err(DOC_SAVE_FORMATS.into())
        );
        assert_eq!(
            ok(Kind::Docx, "out.xlsx", None),
            Err(DOC_SAVE_FORMATS.into())
        );
        assert_eq!(
            ok(Kind::Docx, "out", Some("pdf")),
            Err(DOC_SAVE_FORMATS.into())
        );
        assert_eq!(
            save_as_target(Kind::Docx, Some(base), None, "out.html", None, false),
            Err("this build cannot write editable HTML (.html)".into())
        );

        assert_eq!(
            ok(Kind::Xlsx, "book.xlsx", None),
            Ok((at("book.xlsx"), "xlsx"))
        );
        assert_eq!(ok(Kind::Xlsx, "book", None), Ok((at("book.xlsx"), "xlsx")));
        // #727: every workbook type, by extension or by format.
        assert_eq!(
            ok(Kind::Xlsx, "book.XLSM", None),
            Ok((at("book.XLSM"), "xlsm"))
        );
        assert_eq!(
            ok(Kind::Xlsx, "book", Some("xltx")),
            Ok((at("book.xltx"), "xltx"))
        );
        assert_eq!(
            ok(Kind::Xlsx, "book.xltm", Some("xlsx")),
            Err("'format' xlsx does not match book.xltm, which saves as xltm".into())
        );
        assert_eq!(
            ok(Kind::Xlsx, "book.csv", None),
            Err(crate::SHEET_SAVE_FORMATS.into())
        );
        assert_eq!(
            ok(Kind::Xlsx, "book", Some("docx")),
            Err(crate::SHEET_SAVE_FORMATS.into())
        );
        // A format is named in any case; an empty one is refused, not taken
        // as a document format on a workbook.
        assert_eq!(
            ok(Kind::Xlsx, "book", Some("XLSX")),
            Ok((at("book.xlsx"), "xlsx"))
        );
        assert_eq!(
            ok(Kind::Docx, "out", Some(" Md ")),
            Ok((at("out.md"), "md"))
        );
        for kind in [Kind::Xlsx, Kind::Docx, Kind::Project] {
            assert!(
                ok(kind, "book", Some(""))
                    .unwrap_err()
                    .contains("'format' must not be empty")
            );
        }
        assert!(
            ok(Kind::Project, "plan", Some("xlsx"))
                .unwrap_err()
                .contains("can only be saved as .yppx or .xml")
        );

        assert_eq!(
            ok(Kind::Project, "plan", None),
            Ok((at("plan.yppx"), "yppx"))
        );
        assert_eq!(
            ok(Kind::Project, "plan.xml", None),
            Ok((at("plan.xml"), "xml"))
        );
        assert_eq!(
            ok(Kind::Project, "plan", Some("xml")),
            Ok((at("plan.xml"), "xml"))
        );
        assert!(
            ok(Kind::Project, "plan.mpp", None)
                .unwrap_err()
                .contains("can only be saved as .yppx or .xml")
        );

        let abs = if cfg!(windows) {
            "C:/elsewhere/x.docx"
        } else {
            "/elsewhere/x.docx"
        };
        assert_eq!(
            save_as_target(Kind::Docx, None, None, abs, None, true),
            Ok((PathBuf::from(abs), "docx"))
        );
        assert!(
            save_as_target(Kind::Docx, None, None, "x.docx", None, true)
                .unwrap_err()
                .contains("never been saved")
        );
        assert_eq!(
            ok(Kind::Docx, "  ", None),
            Err("save-as needs a non-empty 'path'".into())
        );
        assert_eq!(
            ok(Kind::Look, "x.docx", None),
            Err("this tab cannot be saved as a file".into())
        );
    }

    /// #707 r9 m4: `fill-drag`'s flags that cannot go together are refused
    /// rather than dropped.
    #[test]
    fn fill_drag_refuses_flags_that_do_not_go_together() {
        assert!(fill_flags_refusal(true, false, true, false).is_some());
        assert!(fill_flags_refusal(false, true, true, false).is_some());
        assert!(fill_flags_refusal(false, true, false, true).is_some());
        assert!(fill_flags_refusal(false, false, true, true).is_some());
        assert_eq!(fill_flags_refusal(true, false, false, true), None);
        assert_eq!(fill_flags_refusal(true, true, false, false), None);
        assert_eq!(fill_flags_refusal(false, false, true, false), None);
    }

    /// #699: `fill-drag` refuses before `from` is clicked when a click could
    /// not bring the handle back (an edit, a pointing reference, a cover), so
    /// a refusal changes nothing; a selected chart is left for the click to
    /// clear and refused only if the handle is still hidden after it.
    #[test]
    fn fill_drag_refuses_before_selecting_when_a_click_cannot_help() {
        use crate::HandleHidden::*;
        assert_eq!(fill_press_refusal(false, false, None, true), Ok(()));
        assert_eq!(fill_press_refusal(false, false, None, false), Ok(()));
        for selecting in [true, false] {
            assert_eq!(
                fill_press_refusal(false, false, Some(Editing), selecting),
                Err("the fill handle is not shown: a cell is being edited".into())
            );
            assert_eq!(
                fill_press_refusal(false, false, Some(Pointing), selecting),
                Err("the fill handle is not shown: a reference is being pointed at".into())
            );
            assert_eq!(
                fill_press_refusal(false, true, None, selecting),
                Err("the fill handle is covered: the more-tabs list is open".into())
            );
            assert_eq!(
                fill_press_refusal(true, false, None, selecting),
                Err("the fill handle is not shown: File (backstage) is open".into())
            );
        }
        assert_eq!(
            fill_press_refusal(false, false, Some(ObjectSelected), true),
            Ok(())
        );
        assert_eq!(
            fill_press_refusal(false, false, Some(ObjectSelected), false),
            Err("the fill handle is not shown: a chart or picture is selected".into())
        );
    }

    /// #699: `fill-drag`'s `from` takes a cell or a range.
    #[test]
    fn range_arg_takes_a_cell_or_a_range() {
        let a = |text: &str| obj(&[("from", s(text))]);
        assert_eq!(range_arg(&a("B4:B5"), "from"), Ok(((3, 1), (4, 1))));
        assert_eq!(range_arg(&a(" C2 "), "from"), Ok(((1, 2), (1, 2))));
        assert!(
            range_arg(&a("B4:"), "from")
                .unwrap_err()
                .contains("is not a cell or a range")
        );
        assert!(range_arg(&obj(&[]), "from").is_err());
    }

    /// A malformed range, and a half-given pair.
    #[test]
    fn drag_args_refuses_a_malformed_range() {
        for bad in ["A1:", ":C5", "A1:C0", "A1-C5", "everything"] {
            let err = drag_args(&obj(&[("range", s(bad))]))
                .expect_err(&format!("{bad:?} must be refused"));
            assert!(err.contains("is not a range"), "{err}");
        }
        assert_eq!(
            drag_args(&obj(&[("range", Json::Num(1.0))])),
            Err("'range' must be a string".to_string())
        );
        // `to` without `from`, and a `from` that is not a cell.
        assert_eq!(
            drag_args(&obj(&[("to", s("C5"))])),
            Err("missing argument 'from'".to_string())
        );
        assert!(drag_args(&obj(&[("from", s("A0")), ("to", s("C5"))])).is_err());
    }

    // ---- the drag path ----

    /// A drag that never leaves its cell still delivers the one move that
    /// plants the selection.
    #[test]
    fn drag_path_of_a_still_drag_is_its_own_cell() {
        assert_eq!(drag_path((2, 2), (2, 2)), vec![(2, 2)]);
    }

    /// Straight drags cross every cell on the way, starting where they began.
    #[test]
    fn drag_path_crosses_every_cell_in_a_straight_run() {
        assert_eq!(
            drag_path((0, 0), (0, 3)),
            vec![(0, 0), (0, 1), (0, 2), (0, 3)]
        );
        assert_eq!(
            drag_path((5, 1), (2, 1)),
            vec![(5, 1), (4, 1), (3, 1), (2, 1)]
        );
    }

    /// A diagonal moves both ways at once and lands exactly on its target.
    #[test]
    fn drag_path_runs_the_diagonal_to_its_end() {
        let path = drag_path((0, 0), (4, 2));
        assert_eq!(path.first(), Some(&(0, 0)));
        assert_eq!(path.last(), Some(&(4, 2)));
        assert_eq!(path.len(), 5); // one step per row, the longer axis
        // Monotone in both axes: a pointer never doubles back.
        for w in path.windows(2) {
            assert!(w[1].0 >= w[0].0 && w[1].1 >= w[0].1, "{path:?}");
        }
    }

    /// A drag down a thousand rows is sampled rather than walked cell by cell,
    /// but still starts and ends where it was told to.
    #[test]
    fn drag_path_is_capped_but_keeps_both_ends() {
        let path = drag_path((0, 0), (5000, 0));
        assert_eq!(path.first(), Some(&(0, 0)));
        assert_eq!(path.last(), Some(&(5000, 0)));
        assert!(path.len() <= MAX_DRAG_STEPS + 1, "{} cells", path.len());
    }

    // ---- keys ----

    fn stroke(spec: &str) -> Keystroke {
        parse_key(spec).unwrap_or_else(|e| panic!("{spec}: {e}"))
    }

    /// A named key carries no character: the platform filters the control
    /// character it would have produced, and the grid's handlers rely on that.
    #[test]
    fn parse_key_reads_the_named_keys() {
        let k = stroke("enter");
        assert_eq!(k.key, "enter");
        assert_eq!(k.key_char, None);
        assert!(!k.modifiers.modified());
        assert_eq!(stroke("Escape").key, "escape"); // case is not significant
        assert_eq!(stroke("f2").key, "f2");
        assert_eq!(stroke("pagedown").key, "pagedown");
        assert_eq!(stroke("alt").key, "alt");
        assert_eq!(stroke("alt").key_char, None);
        // Space is the named key that does type something.
        assert_eq!(stroke("space").key_char.as_deref(), Some(" "));
    }

    #[test]
    fn parse_key_reads_modifiers() {
        let k = stroke("ctrl+c");
        assert!(k.modifiers.control && !k.modifiers.shift);
        assert_eq!(k.key, "c");
        // A chord types nothing — or ctrl+c would put a "c" in the cell.
        assert_eq!(k.key_char, None);

        let k = stroke("shift+down");
        assert!(k.modifiers.shift);
        assert_eq!(k.key, "down");

        let k = stroke("ctrl+shift+z");
        assert!(k.modifiers.control && k.modifiers.shift);
        assert_eq!(k.key, "z");

        assert!(stroke("cmd+s").modifiers.platform);
        assert!(stroke("alt+f4").modifiers.alt);
    }

    /// An upper-case letter is the same key with shift held, which is how the
    /// platform reports it — `key` stays lower case, `key_char` is the capital.
    #[test]
    fn parse_key_reads_a_capital_as_shift_plus_the_key() {
        let k = stroke("A");
        assert_eq!(k.key, "a");
        assert!(k.modifiers.shift);
        assert_eq!(k.key_char.as_deref(), Some("A"));

        let k = stroke("a");
        assert_eq!(k.key_char.as_deref(), Some("a"));
        assert!(!k.modifiers.shift);
    }

    // ---- action-bound keys ----

    /// The list the harness re-routes must be exactly what `cx.bind_keys`
    /// registers. If a third binding is ever added and this list is not
    /// updated, the harness would push that key into `on_key` — where the app,
    /// by construction, does not read it — and every case using it would
    /// silently assert nothing. Reading main.rs's source is the only way to
    /// check a `cx.bind_keys` call from a test, and it is worth it here.
    #[test]
    fn action_bound_keys_match_the_bindings() {
        let src = include_str!("main.rs");
        let (_, after) = src
            .split_once("cx.bind_keys([")
            .expect("main.rs binds keys exactly once");
        let (block, _) = after.split_once("]);").expect("the bind_keys call closes");
        let bound: Vec<String> = block
            .lines()
            .filter_map(|l| l.split_once("KeyBinding::new(\""))
            .filter_map(|(_, rest)| rest.split_once('"'))
            .map(|(name, _)| name.to_ascii_lowercase())
            .collect();
        assert!(!bound.is_empty(), "found no bindings to compare against");

        let routed: Vec<String> = ACTION_KEYS
            .iter()
            .map(|(key, shift)| {
                if *shift {
                    format!("shift-{key}")
                } else {
                    key.to_string()
                }
            })
            .collect();
        assert_eq!(
            bound, routed,
            "the keys main.rs binds as actions and the keys `press` re-routes have drifted"
        );
        // `split_once` reads the FIRST call; a second one elsewhere would bind
        // keys this test never sees. main.rs is the only file that binds any.
        assert_eq!(
            src.matches("cx.bind_keys([").count(),
            1,
            "main.rs binds keys in more than one place; this test reads only the first"
        );
    }

    /// The routing decision itself: Tab and Shift-Tab go to the action, and a
    /// chord on the same key does not (gpui matches no binding for it, so the
    /// platform would deliver it as an ordinary key-down).
    #[test]
    fn only_the_bare_tab_chords_route_to_an_action() {
        assert!(is_action_key(&stroke("tab")));
        assert!(is_action_key(&stroke("shift+tab")));

        assert!(!is_action_key(&stroke("ctrl+tab")));
        assert!(!is_action_key(&stroke("ctrl+shift+tab")));
        assert!(!is_action_key(&stroke("alt+tab")));
        assert!(!is_action_key(&stroke("enter")));
        assert!(!is_action_key(&stroke("a")));
    }

    /// Typing a literal tab is the same press, so it must route the same way —
    /// `typed_keys` produces the very keystroke `parse_key("tab")` does.
    #[test]
    fn a_typed_tab_routes_to_the_action_too() {
        let keys = typed_keys("	").expect("a tab is typable");
        assert_eq!(keys.len(), 1);
        assert!(is_action_key(&keys[0]));
    }

    /// The separator is also a key.
    #[test]
    fn parse_key_reads_a_trailing_plus_as_the_plus_key() {
        assert_eq!(stroke("+").key, "+");
        let k = stroke("ctrl++");
        assert_eq!(k.key, "+");
        assert!(k.modifiers.control);
    }

    #[test]
    fn parse_key_refuses_what_it_cannot_press() {
        assert!(parse_key("").is_err());
        assert!(parse_key("   ").is_err());
        let err = parse_key("hyper+a").expect_err("unknown modifier");
        assert!(err.contains("unknown modifier"), "{err}");
        let err = parse_key("banana").expect_err("unknown key");
        assert!(err.contains("unknown key"), "{err}");
        assert!(parse_key("f25").is_err()); // there is no F25
    }

    /// Typing is one keystroke per character, with capitals shifted.
    #[test]
    fn typed_keys_delivers_one_keystroke_per_character() {
        let keys = typed_keys("Hi!").expect("typable");
        assert_eq!(keys.len(), 3);
        assert_eq!(keys[0].key, "h");
        assert!(keys[0].modifiers.shift);
        assert_eq!(keys[0].key_char.as_deref(), Some("H"));
        assert_eq!(keys[1].key_char.as_deref(), Some("i"));
        assert_eq!(keys[2].key, "!");
        assert_eq!(keys[2].key_char.as_deref(), Some("!"));
    }

    /// The whitespace a script is likely to hold.
    #[test]
    fn typed_keys_maps_whitespace_to_its_keys() {
        let keys = typed_keys("a b\tc\r\n").expect("typable");
        let names: Vec<&str> = keys.iter().map(|k| k.key.as_str()).collect();
        // The \r of a CRLF is dropped: it types one Enter, not two.
        assert_eq!(names, ["a", "space", "b", "tab", "c", "enter"]);
        assert_eq!(keys[5].key_char, None);
    }

    #[test]
    fn typed_keys_refuses_empty_text_and_control_characters() {
        assert!(typed_keys("").is_err());
        let err = typed_keys("a\u{7}b").expect_err("a bell is not typing");
        assert!(err.contains("control character"), "{err}");
    }

    // ---- fields ----

    #[test]
    fn parse_field_names_every_reference_field() {
        assert_eq!(parse_field("chart-range"), Ok(RefTarget::ChartRange));
        assert_eq!(parse_field("Chart-Title"), Ok(RefTarget::ChartTitle));
        assert_eq!(parse_field("categories"), Ok(RefTarget::Categories));
        assert_eq!(parse_field("series-name:0"), Ok(RefTarget::SeriesName(0)));
        assert_eq!(
            parse_field(" series-values:2 "),
            Ok(RefTarget::SeriesValues(2))
        );
        // The sort bar's field went with the bar (#691).
        assert!(parse_field("sort").is_err());
    }

    #[test]
    fn parse_field_refuses_unknown_and_unnumbered_fields() {
        let err = parse_field("chart-colour").expect_err("no such field");
        assert!(err.contains("unknown field"), "{err}");
        let err = parse_field("series-name").expect_err("which series?");
        assert!(err.contains("series number"), "{err}");
        let err = parse_field("series-values:last").expect_err("not a number");
        assert!(err.contains("not a series number"), "{err}");
    }

    /// Every name a reply can print is a name the next verb accepts.
    #[test]
    fn field_names_round_trip() {
        for t in [
            RefTarget::ChartRange,
            RefTarget::ChartTitle,
            RefTarget::Categories,
            RefTarget::SeriesName(0),
            RefTarget::SeriesValues(3),
            RefTarget::CondFormat,
        ] {
            assert_eq!(parse_field(&field_name(t)), Ok(t));
        }
    }

    // ---- reply shapes ----

    #[test]
    fn a1_names_cells_and_ranges_the_way_a_test_writes_them() {
        assert_eq!(a1((0, 0)), "A1");
        assert_eq!(a1_range((0, 0, 4, 2)), "A1:C5");
        // A one-cell range prints as the cell, not as "B2:B2".
        assert_eq!(a1_range((1, 1, 1, 1)), "B2");
    }

    // ---- region names ----

    #[test]
    fn the_plain_regions_parse() {
        assert_eq!(parse_region("window"), Ok(Region::Window));
        assert_eq!(parse_region("grid"), Ok(Region::Grid));
        assert_eq!(parse_region("chart-panel"), Ok(Region::ChartPanel));
        // Case and surrounding space are noise, as everywhere else here.
        assert_eq!(parse_region("  Chart-Panel "), Ok(Region::ChartPanel));
        assert_eq!(parse_region("gallery"), Ok(Region::Gallery));
        assert_eq!(
            parse_region("backstage-content"),
            Ok(Region::BackstageContent)
        );
        assert!(parse_region("backstage-rail:1").is_err());
        assert!(
            parse_region("gallery:1")
                .unwrap_err()
                .contains("does not take an argument")
        );
    }

    #[test]
    fn a_cell_region_takes_one_cell_or_a_range() {
        assert_eq!(parse_region("cell:B3"), Ok(Region::Cells(2, 1, 2, 1)));
        assert_eq!(parse_region("cell:A1:C5"), Ok(Region::Cells(0, 0, 4, 2)));
        // `cells:` reads better for a range and means the same thing.
        assert_eq!(parse_region("cells:A1:C5"), Ok(Region::Cells(0, 0, 4, 2)));
        assert_eq!(parse_region("cell:b3"), Ok(Region::Cells(2, 1, 2, 1)));
    }

    #[test]
    fn a_chart_region_takes_an_index() {
        assert_eq!(parse_region("chart:0"), Ok(Region::Chart(0)));
        assert_eq!(parse_region("chart:12"), Ok(Region::Chart(12)));
        assert_eq!(parse_region("picture:2"), Ok(Region::Picture(2)));
        assert!(parse_region("picture:x").is_err());
    }

    /// #545 (FIX r1 M1): `offset` is optional, is a two-number array, and is
    /// added to the resolved `to` point — the shape a drop-back-on-own-chip
    /// drag is built from.
    /// `real-key` and `key` read their keys the same way; an empty list, a
    /// non-string entry and a non-list are refused, and a bad key refuses all.
    #[test]
    fn key_args_reads_one_key_or_a_list_and_refuses_the_rest() {
        let one = Json::obj(vec![("key", Json::Str("ctrl+a".into()))]);
        assert_eq!(key_args(&one).unwrap().len(), 1);
        let list = |items: Vec<Json>| Json::obj(vec![("keys", Json::Arr(items))]);
        let two = list(vec![Json::Str("tab".into()), Json::Str("enter".into())]);
        assert_eq!(key_args(&two).unwrap().len(), 2);
        assert!(key_args(&list(vec![])).unwrap_err().contains("empty"));
        assert!(key_args(&list(vec![Json::Num(1.)])).is_err());
        assert!(key_args(&Json::obj(vec![("keys", Json::Str("tab".into()))])).is_err());
        assert!(
            key_args(&list(vec![
                Json::Str("tab".into()),
                Json::Str("hyper+a".into())
            ]))
            .is_err()
        );
        assert!(key_args(&Json::obj(vec![])).is_err());
    }

    /// #1029: `real-key`'s `to-field` presses Tab only, so it refuses any
    /// other key, `keys` and `times`.
    #[test]
    fn to_field_presses_tab_only() {
        let j = |s: &str| Json::parse(s).unwrap();
        assert_eq!(to_field_arg(&j(r#"{"to-field":"num"}"#)), Ok(Some("num")));
        assert_eq!(
            to_field_arg(&j(r#"{"key":"tab","to-field":"num"}"#)),
            Ok(Some("num"))
        );
        assert_eq!(to_field_arg(&j(r#"{"key":"down"}"#)), Ok(None));
        for bad in [
            r#"{"key":"down","to-field":"num"}"#,
            r#"{"keys":["tab"],"to-field":"num"}"#,
            r#"{"times":2,"to-field":"num"}"#,
            r#"{"to-field":3}"#,
        ] {
            assert!(to_field_arg(&j(bad)).is_err(), "{bad}");
        }
    }

    /// #1029: `pointer-click` names one target, whichever kind it is.
    #[test]
    fn pointer_click_names_one_target() {
        let j = |s: &str| Json::parse(s).unwrap();
        assert_eq!(
            one_pointer_target(&j(r#"{"dialog-tab":"Margins"}"#)),
            Ok(())
        );
        assert_eq!(
            one_pointer_target(&j(r#"{"dialog-field":"top","x":3}"#)),
            Ok(())
        );
        assert_eq!(
            one_pointer_target(&j(r#"{"dialog-tab":"A","dialog-field":"b"}"#)),
            Err("pointer-click takes one target, not dialog-field and dialog-tab".into())
        );
        assert!(one_pointer_target(&j(r#"{"region":"grid","input":"formula-bar"}"#)).is_err());
    }

    /// #1207: `pointer-click` presses the left button unless told the right
    /// one, and only a region takes a right-click.
    #[test]
    fn pointer_click_button_is_left_unless_right_on_a_region() {
        let j = |s: &str| Json::parse(s).unwrap();
        assert_eq!(
            pointer_button(&j(r#"{"region":"bar:2"}"#)),
            Ok(MouseButton::Left)
        );
        assert_eq!(
            pointer_button(&j(r#"{"region":"bar:2","button":"left"}"#)),
            Ok(MouseButton::Left)
        );
        assert_eq!(
            pointer_button(&j(r#"{"region":"bar:2","button":"right"}"#)),
            Ok(MouseButton::Right)
        );
        for bad in [
            r#"{"region":"bar:2","button":"middle"}"#,
            r#"{"region":"bar:2","button":2}"#,
        ] {
            assert_eq!(
                pointer_button(&j(bad)),
                Err(r#"'button' must be "left" or "right""#.into()),
                "{bad}"
            );
        }
        for not_region in [
            r#"{"at":"fill-handle","button":"right"}"#,
            r#"{"dialog-tab":"Margins","button":"right"}"#,
            r#"{"input":"formula-bar","button":"right"}"#,
        ] {
            assert_eq!(
                pointer_button(&j(not_region)),
                Err("a right-click names a 'region'".into()),
                "{not_region}"
            );
        }
        let events = click_events_with(point(px(3.), px(4.)), MouseButton::Right);
        assert!(matches!(
            events.as_slice(),
            [
                PlatformInput::MouseMove(_),
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Right,
                    ..
                }),
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Right,
                    ..
                }),
            ]
        ));
    }

    /// `pointer-click`'s `x` and `y` are optional, and a present one must
    /// be a number.
    #[test]
    fn field_numbers_are_optional() {
        assert_eq!(field_num(&Json::obj(vec![]), "x"), Ok(None));
        assert_eq!(
            field_num(&Json::obj(vec![("x", Json::Num(5.))]), "x"),
            Ok(Some(5.0))
        );
        let bad = Json::obj(vec![("y", Json::Str("5".into()))]);
        assert_eq!(field_num(&bad, "y"), Err("'y' must be a number".into()));
    }

    #[test]
    fn drag_offset_is_an_optional_two_number_pair() {
        let no_offset = Json::obj(vec![]);
        assert_eq!(drag_offset(&no_offset), Ok(None));
        let with = Json::obj(vec![(
            "offset",
            Json::Arr(vec![Json::Num(6.), Json::Num(-3.5)]),
        )]);
        assert_eq!(drag_offset(&with), Ok(Some((6.0, -3.5))));
        for bad in [
            Json::obj(vec![("offset", Json::Str("6,0".into()))]),
            Json::obj(vec![("offset", Json::Arr(vec![Json::Num(6.)]))]),
            Json::obj(vec![(
                "offset",
                Json::Arr(vec![Json::Num(6.), Json::Num(0.), Json::Num(1.)]),
            )]),
            Json::obj(vec![(
                "offset",
                Json::Arr(vec![Json::Num(6.), Json::Str("0".into())]),
            )]),
        ] {
            assert!(drag_offset(&bad).is_err(), "{bad}");
        }
    }

    /// An unknown region must name itself in the refusal and list the ones
    /// there are. A test that mistyped `chart_panel` would otherwise get a
    /// rectangle-shaped silence and no idea why.
    #[test]
    fn an_unknown_region_is_refused_by_name() {
        let e = parse_region("chart_panel").unwrap_err();
        assert!(e.contains("chart_panel"), "{e}");
        assert!(e.contains("chart-panel"), "{e}");
        assert!(parse_region("").is_err());
    }

    #[test]
    fn a_region_argument_that_names_nothing_is_refused() {
        // A prefix with nothing after it.
        let e = parse_region("cell:").unwrap_err();
        assert!(e.contains("cell:B3"), "{e}");
        assert!(parse_region("cell").unwrap_err().contains("needs a cell"));
        // Not a cell, and not a range either.
        assert!(parse_region("cell:banana").is_err());
        // Rows count from 1, so there is no row 0 — the same strictness
        // `parse_cell` has, for the same reason.
        assert!(parse_region("cell:A0").is_err());
        assert!(parse_region("cell:A1:").is_err());
        // A chart index has to be one.
        let e = parse_region("chart:last").unwrap_err();
        assert!(e.contains("last"), "{e}");
        assert!(parse_region("chart:-1").is_err());
        assert!(parse_region("chart").unwrap_err().contains("chart:0"));
        // Regions with no argument never accept a suffix. Interactive commands
        // use this parser directly, so they must be as strict as scripts.
        for name in ["window:1", "grid:typo", "chart-panel:"] {
            let e = parse_region(name).expect_err("an argument-less region rejects a suffix");
            assert!(e.contains("does not take an argument"), "{name}: {e}");
        }
    }

    /// Every name a reply prints is a name the next request accepts.
    #[test]
    fn region_names_round_trip() {
        for r in [
            Region::Window,
            Region::TitleTabs,
            Region::TabPrev,
            Region::TabNext,
            Region::TabMore,
            Region::TabMoreItem(19),
            Region::TabChip(3),
            Region::TabClose(2),
            Region::Grid,
            Region::ChartPanel,
            Region::Cells(2, 1, 2, 1),
            Region::Cells(0, 0, 4, 2),
            Region::Chart(3),
            Region::Picture(2),
            Region::Gantt,
            Region::Bar(3),
            Region::ProjectHeading(0),
            Region::ProjectHeading(3),
            Region::ProjectHeading(7),
            Region::ProjectHeadingArrow(5),
            Region::ProjectHeadingEdge(2),
            Region::ProjectHbarTable,
            Region::ProjectHbarChart,
            Region::ProjectVbar,
            Region::ProjectTimeline,
            Region::ProjectTimelineBoxLeft,
            Region::ProjectTimelineBoxRight,
            Region::ProjectTimelineGrip,
            Region::ProjectSplit,
            Region::Gallery,
            Region::Ribbon,
            Region::RibbonFlyout,
            Region::RibbonGroup(6),
            Region::RibbonLaunch("Number"),
            Region::RibbonLaunch("Page Setup"),
            Region::GalleryMore("fixture.wide"),
            Region::ExtRibbonCmd("fx.reply"),
            Region::RibbonCmd("bold"),
            Region::Pane(crate::help_tab::Pane::Navigation),
            Region::Pane(crate::help_tab::Pane::OfficeClipboard),
            Region::BackstageExt("fx.account"),
            Region::ExtEnabled("fixture"),
            Region::ExtEnabled("plugin:yppx_fixture"),
            Region::PluginSetting("yppx_fixture:level:up"),
            Region::BackstageRailItem("bs-open"),
            Region::BackstageRailItem("bs-export-doc"),
            Region::BackstageContent,
            Region::BackstageRail,
            Region::FilterButton(1),
            Region::DvArrow,
            Region::DvItem(2),
            Region::DocBar("doc-vbar"),
            Region::DocBar("doc-hbar-right"),
            Region::Qat("qat-undo"),
            Region::Qat("qat-redo"),
            Region::Qat("qat-undo-arrow"),
            Region::Qat("qat-redo-arrow"),
            Region::DocLine {
                block: 3,
                row: 1,
                end: true,
            },
            Region::DocLine {
                block: 0,
                row: 0,
                end: false,
            },
        ] {
            assert_eq!(parse_region(&region_name(r)), Ok(r));
        }
        // A one-cell region prints as the cell, not as a degenerate range.
        assert_eq!(region_name(Region::Cells(2, 1, 2, 1)), "cell:B3");
        assert_eq!(region_name(Region::Cells(0, 0, 4, 2)), "cell:A1:C5");
        assert!(parse_region("gantt:1").is_err());
        // #1208: a heading is named by its column, in any case, spaces and all.
        assert_eq!(
            parse_region("project-heading:duration"),
            Ok(Region::ProjectHeading(3))
        );
        assert_eq!(
            region_name(Region::ProjectHeading(3)),
            "project-heading:Duration"
        );
        assert_eq!(
            parse_region("project-heading:Resource Names"),
            Ok(Region::ProjectHeading(7))
        );
        assert!(
            parse_region("project-heading:Nope")
                .unwrap_err()
                .contains("no Project column 'Nope' (ID, Task Mode, Name, Duration")
        );
        assert!(parse_region("project-heading").is_err());
        assert!(parse_region("project-vbar:1").is_err());
        assert!(parse_region("project-timeline:1").is_err());
        // #2077: a pane by its id; an unknown one names the ids.
        assert_eq!(
            parse_region("pane:office-clipboard"),
            Ok(Region::Pane(crate::help_tab::Pane::OfficeClipboard))
        );
        let e = parse_region("pane:outline").unwrap_err();
        assert!(
            e.contains("no pane 'outline'") && e.contains("pane:navigation"),
            "{e}"
        );
        assert!(parse_region("pane").is_err());
        // #2195: a suite File rail item by its id without `bs-`; an unknown
        // one names them.
        assert_eq!(
            parse_region("bs-rail:open"),
            Ok(Region::BackstageRailItem("bs-open"))
        );
        let e = parse_region("bs-rail:opn").unwrap_err();
        assert!(
            e.contains("no File rail item 'opn'") && e.contains("bs-rail:open"),
            "{e}"
        );
        assert!(parse_region("bs-rail").is_err());
        assert!(parse_region("project-split:1").is_err());
        assert!(parse_region("bar:abc").is_err());
        assert!(parse_region("bar:").is_err());
        assert!(parse_region("tab-chip").is_err());
        assert!(parse_region("tab-chip:x").is_err());
        assert!(parse_region("tab-close").is_err());
        assert!(parse_region("tab-close:x").is_err());
        assert_eq!(parse_region("tab-close:1"), Ok(Region::TabClose(1)));
        // A launcher is named by its group's title (#1164), any title: a
        // plugin's group may draw one (#1669); `launch_title` resolves it.
        assert_eq!(
            parse_region("ribbon-launch:number"),
            Ok(Region::RibbonLaunch("number"))
        );
        assert_eq!(
            parse_region("ribbon-launch:Nope"),
            Ok(Region::RibbonLaunch("Nope"))
        );
        assert!(parse_region("ribbon-launch").is_err());
        assert!(parse_region("ribbon-launch:").is_err());
    }

    /// #1669: a launcher region names its group in any case, and finds the
    /// title as drawn; a group without a launcher is an error, and a title
    /// the tab lacks is left for the probe lookup to report.
    #[test]
    fn a_launcher_title_resolves_on_the_shown_tab() {
        let groups = [("Number", true), ("Styles", false), ("Fixture", true)];
        assert_eq!(launch_title(&groups, "number"), Ok("Number"));
        assert_eq!(launch_title(&groups, "fixture"), Ok("Fixture"));
        let e = launch_title(&groups, "styles").unwrap_err();
        assert_eq!(e, "the ribbon group Styles draws no launcher");
        assert_eq!(launch_title(&groups, "Nope"), Ok("Nope"));
    }

    /// #545: the drag arms once a pressed move lands more than 2px from the
    /// press (so a from→to distance of about 2.25px or less never arms and
    /// acts as a click), the 8 moves interpolate strictly between the ends,
    /// and the press/release land exactly on the region centres.
    #[test]
    fn pointer_drag_path_visits_the_ends_with_eight_moves_between() {
        let from = point(px(10.), px(20.));
        let to = point(px(410.), px(220.));
        let path = pointer_drag_path(from, to);
        assert_eq!(path.len(), 10, "the two ends plus 8 moves");
        assert_eq!(path.first(), Some(&from), "press at the source");
        assert_eq!(path.last(), Some(&to), "release at the target");
        let mut last_dist = 0.0f32;
        for (i, p) in path.iter().enumerate() {
            // Endpoints are asserted above; intermediates are strictly
            // between the ends on each axis (or on it when the drag is
            // constant on that axis).
            if i != 0 && i != path.len() - 1 {
                for (v, a, b) in [
                    (f32::from(p.x), f32::from(from.x), f32::from(to.x)),
                    (f32::from(p.y), f32::from(from.y), f32::from(to.y)),
                ] {
                    let (lo, hi) = (a.min(b), a.max(b));
                    assert!(
                        (v > lo && v < hi) || (lo == hi && v == lo),
                        "step {i}: {v} not inside [{lo}, {hi}]"
                    );
                }
            }
            let dist = ((f32::from(p.x) - f32::from(from.x)).powi(2)
                + (f32::from(p.y) - f32::from(from.y)).powi(2))
            .sqrt();
            assert!(dist >= last_dist, "step {i} regresses");
            last_dist = dist;
        }
    }

    /// #545 (FIX r2 m1): with the moves at k/9 of the distance, gpui arms the
    /// drag on the first pressed move more than 2px from the press. A 6px
    /// drag (what the drop-back-on-own-chip case uses) arms it; a 2px drag
    /// never does and acts as a click.
    #[test]
    fn pointer_drag_path_arms_a_drag_only_past_2px_from_the_press() {
        let dist_from_press = |p: &Point<Pixels>, press: &Point<Pixels>| {
            ((f32::from(p.x) - f32::from(press.x)).powi(2)
                + (f32::from(p.y) - f32::from(press.y)).powi(2))
            .sqrt()
        };
        // The pressed moves drag_events actually sends: the eight between
        // the ends and the ninth at the destination.
        let pressed_moves = |from: Point<Pixels>, to: Point<Pixels>| {
            drag_events(&pointer_drag_path(from, to))
                .into_iter()
                .filter_map(|e| match e {
                    PlatformInput::MouseMove(m) => {
                        (m.pressed_button == Some(MouseButton::Left)).then_some(m.position)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let press = point(px(100.), px(100.));
        let short = pressed_moves(press, point(px(106.), px(100.)));
        assert!(
            short.iter().any(|p| dist_from_press(p, &press) > 2.0),
            "a 6px drag must arm gpui's drag"
        );
        assert_eq!(
            short.last(),
            Some(&point(px(106.), px(100.))),
            "the destination gets a pressed move, so the drag sees the final cell"
        );
        let tiny = pressed_moves(press, point(px(102.), px(100.)));
        assert!(
            tiny.iter().all(|p| dist_from_press(p, &press) <= 2.0),
            "a 2px drag must never arm — it acts as a click"
        );
    }

    /// #545: the pointer-click reply names the more-tabs item whose probe
    /// bounds contain the clicked point, or -1 — the drift guard that keeps
    /// the fill-handle case honest about where the point landed.
    #[test]
    fn item_at_point_picks_the_containing_more_tabs_item() {
        let mut probes = crate::Probes::default();
        let item = |i: usize, y: f32| {
            (
                format!("tab-more-item:{i}"),
                gpui::Bounds::new(point(px(100.), px(y)), size(px(220.), px(28.))),
            )
        };
        probes.last = vec![item(0, 40.), item(1, 68.), item(2, 96.)];
        assert_eq!(item_at_point(&probes, point(px(150.), px(80.))), 1);
        // A point over no item's bounds — beside the list, or past its end.
        assert_eq!(item_at_point(&probes, point(px(400.), px(80.))), -1);
        assert_eq!(item_at_point(&probes, point(px(150.), px(300.))), -1);
        // No probes recorded yet (no frame drawn): nothing contains the point.
        let empty = crate::Probes::default();
        assert_eq!(item_at_point(&empty, point(px(150.), px(80.))), -1);
        // The frame on screen (next) wins over the finished one (last): with
        // the items shifted down 100px in next, a point inside the shifted
        // item 1 resolves, and a point inside only the stale last bounds
        // does not. Same pattern as Probes' own current() test.
        probes.next = vec![item(0, 140.), item(1, 168.), item(2, 196.)];
        assert_eq!(item_at_point(&probes, point(px(150.), px(180.))), 1);
        assert_eq!(item_at_point(&probes, point(px(150.), px(80.))), -1);
        // The on-screen list is shorter: an item only the stale frame
        // records is not reported — a pointer would not hit it either.
        probes.next = vec![item(0, 140.)];
        assert_eq!(item_at_point(&probes, point(px(150.), px(80.))), -1);
    }

    /// FIX r5 of #1149: `fill-handle-into` takes the corner inside a target
    /// nearest that target's centre, counts the edges as inside, and reports
    /// the nearest corner when none fits.
    #[test]
    fn pick_fill_corner_fits_on_the_edge_and_names_the_nearest_miss() {
        let target = Bounds::new(point(px(100.), px(40.)), size(px(200.), px(20.)));
        let at = |x: f32, y: f32| point(px(x), px(y));
        let pick = |targets: &[Bounds<Pixels>], corners: &[((u32, u32), Point<Pixels>)]| {
            pick_fill_corner(targets, corners).map(|f| (f.target, f.cell, f.at))
        };
        // Two fit; the one nearer the centre (200, 50) wins.
        let corners = [
            ((2, 12), at(120., 45.)),
            ((2, 13), at(185., 52.)),
            ((3, 13), at(185., 70.)),
        ];
        assert_eq!(pick(&[target], &corners), Ok((0, (2, 13), at(185., 52.))));
        // Exactly on the edges, top-left and bottom-right: inside.
        let corner = [((0, 0), at(100., 40.))];
        assert_eq!(pick(&[target], &corner), Ok((0, (0, 0), at(100., 40.))));
        let corner = [((0, 1), at(300., 60.))];
        assert_eq!(pick(&[target], &corner), Ok((0, (0, 1), at(300., 60.))));
        // Half a pixel past the right edge misses.
        assert!(pick(&[target], &[((0, 2), at(300.5, 50.))]).is_err());
        // Of two targets, the one a corner sits nearer the middle of: a row
        // line can miss one item's inset band and cross the next one's.
        let below = Bounds::new(point(px(100.), px(70.)), size(px(200.), px(20.)));
        assert_eq!(
            pick(
                &[target, below],
                &[((4, 3), at(150., 41.)), ((5, 3), at(190., 79.))]
            ),
            Ok((1, (5, 3), at(190., 79.)))
        );
        // A miss reports the nearest corner, its target and its distance.
        let miss = pick_fill_corner(
            &[target, below],
            &[((5, 5), at(50., 50.)), ((1, 20), at(306., 98.))],
        );
        assert_eq!(
            miss,
            Err(Some(FillCorner {
                target: 1,
                cell: (1, 20),
                at: at(306., 98.),
                off: 10.
            }))
        );
        assert_eq!(pick_fill_corner(&[target], &[]), Err(None));
        assert_eq!(pick_fill_corner(&[], &corners), Err(None));
    }

    // ---- logical rect -> physical screen pixels ----

    #[test]
    fn an_unscaled_rect_is_offset_by_the_window_origin() {
        let r = screen_rect((10.0, 20.0, 100.0, 50.0), (300.0, 200.0), 1.0);
        assert_eq!(
            r,
            ScreenRect {
                x: 310,
                y: 220,
                w: 100,
                h: 50
            }
        );
    }

    #[test]
    fn a_scaled_rect_scales_both_the_offset_and_the_size() {
        let r = screen_rect((10.0, 20.0, 100.0, 50.0), (300.0, 200.0), 2.0);
        assert_eq!(
            r,
            ScreenRect {
                x: 620,
                y: 440,
                w: 200,
                h: 100
            }
        );
    }

    /// Adjacent regions must still be adjacent after conversion. Rounding the
    /// origin and scaling the size separately leaves a seam at some scroll
    /// positions and an overlap at others, and a border probe would then sample
    /// the wrong side of the line.
    #[test]
    fn adjacent_rects_stay_adjacent_at_a_fractional_scale() {
        let scale = 1.5;
        let mut x = 0.0f32;
        let mut prev_right: Option<i32> = None;
        // Widths that do not land on whole physical pixels at 1.5x.
        for w in [37.0f32, 51.0, 40.0, 63.0, 19.0] {
            let r = screen_rect((x, 0.0, w, 10.0), (0.5, 0.25), scale);
            if let Some(p) = prev_right {
                assert_eq!(r.x, p, "a gap or an overlap opened at x={x}");
            }
            prev_right = Some(r.x + r.w as i32);
            x += w;
        }
    }

    /// A window on a monitor left of the primary one has a negative origin, and
    /// the rect has to survive it rather than wrapping through zero.
    #[test]
    fn a_negative_window_origin_is_kept() {
        let r = screen_rect((10.0, 10.0, 20.0, 20.0), (-1920.0, -100.0), 1.0);
        assert_eq!(r.x, -1910);
        assert_eq!(r.y, -90);
        assert_eq!((r.w, r.h), (20, 20));
    }

    /// A zero-size region is a legitimate answer (a collapsed panel); a
    /// negative one is not, and must not wrap round to an enormous width.
    #[test]
    fn degenerate_sizes_clamp_to_zero() {
        let r = screen_rect((10.0, 10.0, 0.0, 0.0), (0.0, 0.0), 1.0);
        assert_eq!((r.w, r.h), (0, 0));
        let r = screen_rect((10.0, 10.0, -50.0, -50.0), (0.0, 0.0), 1.0);
        assert_eq!((r.w, r.h), (0, 0));
    }

    /// A scale factor of zero would collapse every region onto a point, and a
    /// harness would crop nothing at all rather than fail loudly.
    #[test]
    fn a_nonsense_scale_falls_back_to_unscaled() {
        for bad in [0.0, -2.0, f32::NAN] {
            let r = screen_rect((10.0, 20.0, 30.0, 40.0), (0.0, 0.0), bad);
            assert_eq!(
                r,
                ScreenRect {
                    x: 10,
                    y: 20,
                    w: 30,
                    h: 40
                },
                "scale {bad}"
            );
        }
    }
}
