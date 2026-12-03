//! What both sides of the suite's PDF worker share (#2245, #2337): the
//! protocol's requests and answers, its constants, the password type, the
//! child's process limits, and the interface to the PDF engine.
//!
//! The suite library (`docxy_suite`, a Rust dylib) links this crate and
//! never PdfCraft: a Windows DLL exports at most 65,535 symbols, and the
//! PDF stack alone is about 14,700 of the dylib's exports (#2337). The
//! engine (`docxy-pdf-engine`: the `--pdf-worker` child, the PDF
//! conversion, the printers and page ranges, a page's text) is linked into
//! the host exe instead, which hands it to the suite as
//! `ext::Extensions::pdf`, a [`PdfEngine`]. The suite reaches PdfCraft only
//! through that trait and [`PdfText`].
//!
//! Keep this crate small and free of PdfCraft: everything in it is in the
//! dylib.

use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::{BufRead, Write};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// The most memory a converting child may commit (#2256, #2257): every
/// child on Windows (its Job), the PDF worker and a PDF conversion's child
/// on Linux too ([`limit_memory`]). The suite's
/// `convert_child::MEMORY_LIMIT` is this.
pub const MEMORY_LIMIT: usize = 2 << 30;

/// The hidden flag that makes the suite a PDF worker.
pub const FLAG: &str = "--pdf-worker";
/// The longest one request may take, and a conversion's bound (the
/// suite's `convert_child::TIMEOUT` is this).
pub const TIMEOUT: Duration = Duration::from_secs(20);
/// What a page the worker did not draw in time says.
pub const TOO_LONG: &str = "it took too long to draw";
/// What a page says when the worker died on it, or answered nonsense.
pub const DIED: &str = "the PDF reader stopped on it";
/// The child's exit code when its watchdog ends it.
pub const EXIT_WATCHDOG: i32 = 4;
/// The child's exit code on a bad command line.
pub const EXIT_USAGE: i32 = 2;
/// The first line a worker writes.
pub const HELLO: &str = "docxy-pdf-worker";
/// The protocol's revision, in the hello line: 2 adds links, notes and the
/// form to `info`, and the form's operations (#2255); 3 the password
/// (`unlock`), a locked file's answer and the file's security (#2256); 4
/// printing, a page as a PNG and pages as a PDF of their own (#2258).
pub const PROTOCOL: u32 = 4;
/// How many times [`TIMEOUT`] a whole-document job may take (#2258): a
/// print or a page range extracted reads and writes every page it takes,
/// so it gets a budget of its own, `JOB_FACTOR` × the child's timeout (60 s
/// by default); its watchdog is twice that, as every request's is.
pub const JOB_FACTOR: u32 = 3;
/// The longest answer line read (a page's text as JSON).
pub const MAX_LINE: u64 = 256 << 20;
/// The most pixel bytes one answer may carry (8192 × 8192 BGRA).
pub const MAX_PIXEL_BYTES: usize = 8192 * 8192 * 4;
/// The most bookmarks the outline keeps.
pub const MAX_BOOKMARKS: usize = 10_000;
/// The largest file a save hands over (bytes after its line).
pub const MAX_SAVE_BYTES: usize = 1 << 31;
/// What a save onto a file another program changed says (#2255).
pub const CHANGED: &str = "the file was changed by another program since it was opened; \
     use Save As to keep your values in another file";
/// What a view says when the unsaved form values could not be set again in
/// a new reader (#2255).
pub const VALUES_LOST: &str = "the PDF reader stopped and the form values \
     not yet saved could not be restored";

/// A PDF's password (#2256): never printed (`Debug` shows `Secret(..)`),
/// cleared from memory when dropped. It goes to the child on its stdin
/// only, never on its command line or in its environment.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Secret(zeroize::Zeroizing<String>);

impl Secret {
    pub fn new(password: String) -> Secret {
        Secret(zeroize::Zeroizing::new(password))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl Serialize for Secret {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for Secret {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Secret, D::Error> {
        String::deserialize(d).map(Secret::new)
    }
}

/// What the worker is asked.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Op {
    /// The pages (size, rotation, label), the outline and the document's
    /// title and author.
    Info,
    /// Page `page` (0-based) drawn at `scale` device pixels per point.
    Pixels { page: usize, scale: f32 },
    /// Page `page`'s text in reading order.
    Text { page: usize },
    /// Fill the form field `name` (#2255): the answer is the form after it,
    /// and the pages whose fields show something else now.
    SetField { name: String, value: FieldValue },
    /// The fills of [`Op::SetField`]s again, at once, in a new child: the
    /// the suite's `Worker` sends it, never the view.
    SetFields { values: Vec<(String, FieldValue)> },
    /// The form's fields as they are now.
    Fields,
    /// The child: the bytes a save writes (an incremental update when it
    /// can be one), after their line. The suite's `Worker` sends it.
    Save,
    /// The child: the bytes the last `save` gave were written; take them as
    /// the file. The suite's `Worker` sends it.
    Saved,
    /// The parent: save to `path` (the file itself, or Save As). The
    /// the suite's `Worker` asks the child for the bytes and writes them; never sent
    /// to the child.
    SaveTo { path: PathBuf },
    /// Open an encrypted file with `password` (#2256), user or owner: the
    /// answer is `info`'s, or locked (`wrong`) when it does not open it.
    /// The suite's `Worker` sends it again first to every new child.
    Unlock { password: Secret },
    /// Print (#2258): the pages laid out on sheets as drawn (unsaved form
    /// values too), then handed to the spooler, or written to a folder.
    Print { job: PrintJob },
    /// Page `page` as a PNG at `dpi` (capped as the renderer caps a page),
    /// its bytes after the line (#2258).
    Png { page: usize, dpi: f64 },
    /// `pages` (0-based, in this order) as a new PDF of their own, as drawn,
    /// its bytes after the line (#2258).
    ExtractPages { pages: Vec<usize> },
    /// The parent: export to `path` (#2258). The suite's `Worker` asks the child
    /// for each page's PNG, or for the pages' PDF, and writes the files;
    /// never sent to the child.
    ExportTo { export: Export, path: PathBuf },
}

impl Op {
    /// The form's operations, which the view sends before any page; a print
    /// or an export goes in the same queue (#2258), after the fills before it.
    pub fn is_form(&self) -> bool {
        matches!(
            self,
            Op::SetField { .. }
                | Op::SetFields { .. }
                | Op::Fields
                | Op::SaveTo { .. }
                | Op::Print { .. }
                | Op::ExportTo { .. }
        )
    }

    /// The longest this request may take, given the child's `timeout`
    /// (#2258): a whole-document job ([`JOB_FACTOR`] times it), else `timeout`.
    pub fn timeout(&self, timeout: Duration) -> Duration {
        match self {
            Op::Print { .. } | Op::ExtractPages { .. } => timeout.saturating_mul(JOB_FACTOR),
            _ => timeout,
        }
    }
}

/// A print job on the wire (#2258): what `pdfcraft_print::Settings` and
/// `spool::Job` take (theirs are not serde). The pages are 0-based, in
/// print order, parsed by the parent from what was typed; the child checks
/// them against its own page count again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PrintJob {
    pub pages: Vec<usize>,
    /// The paper's name in `pdfcraft_print::PAPERS` (`None`: a size of its
    /// own), and its size in points, portrait.
    pub paper_name: Option<String>,
    pub paper: (f64, f64),
    pub sizing: Sizing,
    pub orientation: Orient,
    pub content: PrintContent,
    /// `None`: the system's default printer.
    pub printer: Option<String>,
    pub copies: u32,
    pub collate: bool,
    pub title: String,
    pub spool: Spool,
}

/// Page sizing, as Acrobat's Print dialog names it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Sizing {
    Fit,
    Actual,
    /// Shrink oversized pages.
    Shrink,
    /// A scale of the page's size, percent.
    Custom {
        percent: f64,
    },
}

/// The sheets' orientation: Auto turns a sheet for a landscape page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Orient {
    Auto,
    Portrait,
    Landscape,
}

/// Acrobat's Comments and forms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PrintContent {
    /// The page, its form fields and every printable comment.
    DocumentAndMarkups,
    /// The page and its form fields.
    Document,
    FormFieldsOnly,
}

/// Where a print job goes (#2258): the system's spooler, or (a harness, a
/// test) a folder that takes `job-<n>.pdf` and `job-<n>.json` instead. The
/// parent chooses; nothing in the child's environment does.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Spool {
    System,
    Dir { dir: PathBuf },
}

/// What a print answers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Printed {
    /// Sheets sent (one page each).
    pub sheets: usize,
    /// What the spooler calls the job (CUPS's request id), or the job file
    /// written for a [`Spool::Dir`].
    pub job: String,
}

/// An export (#2258), as [`Op::ExportTo`] does it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Export {
    /// One PNG per page at `dpi`: one page to the path picked, several each
    /// to its own name beside it (the suite's `png_names`).
    Png { pages: Vec<usize>, dpi: f64 },
    /// The pages as one new PDF.
    Pdf { pages: Vec<usize> },
}

impl Export {
    /// The extension its file takes: `png` or `pdf`.
    pub fn extension(&self) -> &'static str {
        match self {
            Export::Png { .. } => "png",
            Export::Pdf { .. } => "pdf",
        }
    }
}

/// What an export wrote.
#[derive(Clone, Debug, PartialEq)]
pub struct Exported {
    pub files: Vec<PathBuf>,
    /// PNG: the resolution the pages were drawn at when the renderer drew
    /// one at less than asked (its size caps), the lowest.
    pub dpi_used: Option<f64>,
    /// Files that were at the names, moved aside, and could not be removed
    /// after: where they are (the status says so).
    pub left: Vec<PathBuf>,
}

/// A form field's new value on the wire (#2255).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum FieldValue {
    /// A text field's text, or an editable combo box's typed text.
    Text { text: String },
    /// A check box on or off.
    Check { on: bool },
    /// Turn on widget `index` of a check box or radio group.
    Widget { index: usize },
    /// A combo or list box's options, by position in its options.
    Choice { picked: Vec<usize> },
}

/// A link on a page (#2255): where it is in view space (points, y down,
/// after `/Rotate`, as the text layer), and where it goes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LinkMeta {
    pub page: usize,
    pub rect: [f32; 4],
    /// The areas it is active over when not the whole of `rect`, each four
    /// corners (`x y` four times).
    #[serde(default)]
    pub quads: Vec<[f32; 8]>,
    pub go: LinkGo,
}

/// Where a link goes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum LinkGo {
    /// A web or mail address (the view opens only `http`, `https` and
    /// `mailto`).
    Uri { uri: String },
    /// A place in this document: page `page`, its view-space point (a
    /// coordinate the destination leaves as it is is `None`), the zoom an
    /// `/XYZ` asks for, and whether it fits the page's width (`/FitH`).
    Page {
        page: usize,
        x: Option<f32>,
        y: Option<f32>,
        zoom: Option<f32>,
        fit_width: bool,
    },
    /// What the view does not do (a script, a launch, a layer change, another
    /// file), as the status line names it.
    Other { what: String },
}

/// Where a [`LinkGo::Other`] text names the app: the worker is a child with
/// no integration plugin, so the host that shows the text puts its own name
/// there (`form::named`).
pub const APP_NAME: &str = "{app}";

/// A comment whose text shows in a pop-up on hover (#2255).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NoteMeta {
    pub page: usize,
    /// Where it shows on the page, view space.
    pub rect: [f32; 4],
    pub subtype: String,
    pub author: Option<String>,
    /// Its `/M`, as `inspect` writes it out.
    pub date: Option<String>,
    pub contents: String,
}

/// What kind of form field (#2255).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FieldKind {
    Text,
    Check,
    Radio,
    Button,
    Combo,
    List,
    Signature,
}

/// A list box's rows on its widget, as PdfCraft draws them (points).
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ListRowsMeta {
    /// The first option shown.
    pub top: usize,
    /// From the widget's top edge to the first row.
    pub inset: f32,
    pub row: f32,
}

/// One widget of a field: where it shows (view space), and for a check box
/// or radio button its on state and whether it is on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WidgetMeta {
    pub page: Option<usize>,
    pub rect: [f32; 4],
    pub on_state: Option<String>,
    pub on: bool,
    pub hidden: bool,
    pub read_only: bool,
    /// Its place in the document's tab order.
    pub tab: usize,
    pub list: Option<ListRowsMeta>,
}

/// A terminal form field (#2255).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FieldMeta {
    pub name: String,
    pub kind: FieldKind,
    /// Text: its text; check box and radio: the on state that is on;
    /// choice: the picked export values.
    pub value: Vec<String>,
    /// Choice: the picked options, by position.
    #[serde(default)]
    pub picked: Vec<usize>,
    /// Choice: (export value, text shown).
    #[serde(default)]
    pub options: Vec<(String, String)>,
    pub read_only: bool,
    pub required: bool,
    pub multiline: bool,
    pub password: bool,
    pub comb: bool,
    /// A combo box that takes typed text.
    pub edit: bool,
    pub multi: bool,
    pub max_len: Option<usize>,
    pub tooltip: Option<String>,
    /// The text size its `/DA` asks for, points (0: fit the widget).
    pub font_size: f32,
    pub widgets: Vec<WidgetMeta>,
}

impl FieldMeta {
    /// Nothing filled in: what a required field's red outline shows.
    pub fn is_empty(&self) -> bool {
        match self.kind {
            FieldKind::Check | FieldKind::Radio => !self.widgets.iter().any(|w| w.on),
            FieldKind::Combo | FieldKind::List => {
                self.picked.is_empty() && self.value.iter().all(|v| v.is_empty())
            }
            _ => self.value.iter().all(|v| v.is_empty()),
        }
    }

    /// Whether a person can fill it: not read-only, and a kind the view
    /// fills (push buttons and signatures are not).
    pub fn fillable(&self) -> bool {
        !self.read_only && !matches!(self.kind, FieldKind::Button | FieldKind::Signature)
    }
}

/// The form as a view needs it (#2255).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FormMeta {
    pub fields: Vec<FieldMeta>,
    /// A signature field holds a signature: saving changes invalidates it.
    pub signed: bool,
    /// A save appends to the file (an incremental update) rather than
    /// writing it anew, as a damaged file is.
    pub incremental: bool,
}

/// What a form operation answers: the form now, and the pages whose
/// fields show something else (to draw again).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct FormState {
    pub fields: Vec<FieldMeta>,
    #[serde(default)]
    pub pages: Vec<usize>,
}

#[derive(Serialize, Deserialize)]
pub struct Request {
    pub id: u64,
    #[serde(flatten)]
    pub op: Op,
}

/// One page as `inspect` reads it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PageMeta {
    /// Displayed size in points, after `/Rotate` and `/UserUnit`.
    pub w: f32,
    pub h: f32,
    /// Clockwise, in degrees.
    pub rotation: u16,
    pub label: String,
}

/// One bookmark of the outline, flattened in reading order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Bookmark {
    pub title: String,
    /// 0-based; `None` for a bookmark that goes to no page here.
    pub page: Option<usize>,
    /// 0 for a top-level bookmark.
    pub depth: usize,
}

/// What `info` answers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DocMeta {
    pub pages: Vec<PageMeta>,
    pub outline: Vec<Bookmark>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub version: String,
    /// Every page's links, in view space (#2255).
    #[serde(default)]
    pub links: Vec<LinkMeta>,
    /// The comments with text to show on hover.
    #[serde(default)]
    pub notes: Vec<NoteMeta>,
    #[serde(default)]
    pub form: FormMeta,
    /// An encrypted file's security handler and what its password allows
    /// (#2256); `None` for a file that is not encrypted.
    #[serde(default)]
    pub security: Option<SecurityMeta>,
}

/// What an encrypted file allows (#2256), as the password it was opened
/// with reads `/P`: the owner password allows everything.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SecurityMeta {
    /// The cipher, as the status line names it: `RC4 40-bit`, `AES 256-bit`.
    pub method: String,
    /// Opened with the owner password.
    pub owner: bool,
    pub print: bool,
    pub copy: bool,
    pub modify: bool,
    pub annotate: bool,
    pub fill_forms: bool,
    /// Pages may be taken into a new file (#2258): assembly and copying,
    /// as PdfCraft's Extract Pages asks.
    #[serde(default)]
    pub extract: bool,
}

impl SecurityMeta {
    /// What the file withholds, as the status line lists it: empty when
    /// nothing is (the owner password, or a file that allows everything).
    pub fn restrictions(&self) -> Vec<&'static str> {
        if self.owner {
            return Vec::new();
        }
        let mut out = Vec::new();
        for (allowed, what) in [
            (self.print, "printing"),
            (self.copy, "copying"),
            (self.modify, "changes"),
            (self.annotate, "comments"),
            (self.fill_forms, "filling in forms"),
        ] {
            if !allowed {
                out.push(what);
            }
        }
        out
    }
}

/// Why `info` or `unlock` did not open the file (#2256).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Locked {
    /// Encrypted: it needs a password.
    Needs,
    /// The password given does not open it.
    Wrong,
}

/// A glyph on the wire: PdfCraft's `TextGlyph` with short names.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GlyphWire {
    pub t: String,
    pub r: [f32; 4],
    pub q: [[f32; 2]; 4],
    pub d: [f32; 2],
}

/// PdfCraft's `PageText` on the wire.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TextWire {
    pub glyphs: Vec<GlyphWire>,
    pub line_of: Vec<u32>,
    pub space_before: Vec<bool>,
    pub truncated: bool,
}

/// An answer's line.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Head {
    pub id: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub info: Option<DocMeta>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<TextWire>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub form: Option<FormState>,
    /// A save's file: `bytes` bytes follow the line.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bytes: usize,
    /// The child goes after this answer (a form operation panicked, and its
    /// working document may be half changed): the parent starts another.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fatal: bool,
    /// The file needs a password, or the one given is wrong (#2256).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<Locked>,
    /// A print's answer (#2258).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub printed: Option<Printed>,
    /// A PNG's resolution as drawn (#2258): `bytes` PNG bytes follow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dpi: Option<f64>,
    /// A raster's size; `len` pixel bytes follow the line.
    #[serde(default)]
    pub w: u32,
    #[serde(default)]
    pub h: u32,
    #[serde(default)]
    pub len: usize,
}

pub fn is_zero(n: &usize) -> bool {
    *n == 0
}

#[derive(Serialize, Deserialize)]
pub struct Hello {
    pub hello: String,
    pub protocol: u32,
}

/// The worker child's first step (with [`limit_memory`]).
///
/// On Linux, the child asks to be the first process the OOM killer takes,
/// before the suite that started it. Nothing to do elsewhere: Windows runs
/// it in a memory-limited job, and macOS has no such knob.
pub fn first_to_go() {
    #[cfg(target_os = "linux")]
    let _ = std::fs::write("/proc/self/oom_score_adj", "1000");
}

/// On Linux, the child limits its own memory (#2256), as Windows' job
/// limits it from outside: past [`MEMORY_LIMIT`] of
/// data an allocation fails and the child aborts, and the parent answers
/// the page with why. `RLIMIT_DATA`, not `RLIMIT_AS`: glibc's per-thread
/// arenas reserve address space they never use, which an address-space
/// limit counts. No core is written for that abort (`RLIMIT_CORE` 0).
/// Only ever in a child process: the engine's worker `run`, and the
/// suite's `convert_child::child_main` for a PDF conversion (#2257, whose
/// parent retries a child that died by the PDF's text). Never in
/// [`PdfEngine::serve`], which also runs in the suite's process (its
/// `Spawn::InProcess`), nor anywhere else in the suite's process.
pub fn limit_memory() {
    #[cfg(target_os = "linux")]
    {
        use std::ffi::{c_int, c_ulong};
        #[repr(C)]
        struct Rlimit {
            cur: c_ulong,
            max: c_ulong,
        }
        // The asm-generic numbering, which x86_64 and aarch64 Linux use.
        const RLIMIT_DATA: c_int = 2;
        const RLIMIT_CORE: c_int = 4;
        unsafe extern "C" {
            fn setrlimit(resource: c_int, rlim: *const Rlimit) -> c_int;
        }
        let set = |resource, n: usize| {
            let n = c_ulong::try_from(n).unwrap_or(c_ulong::MAX);
            let r = Rlimit { cur: n, max: n };
            // SAFETY: `r` is a valid `struct rlimit` for the call's length.
            unsafe { setrlimit(resource, &r) };
        };
        set(RLIMIT_CORE, 0);
        set(RLIMIT_DATA, MEMORY_LIMIT);
    }
}

/// What a fill of a form the file does not let be filled answers (#2256).
pub const NO_FILLING: &str = "this PDF's permissions do not allow filling in its form";
/// What a print of a file that does not allow printing answers (#2258).
pub const NO_PRINTING: &str = "this PDF's permissions do not allow printing";
/// What a PNG export of a file that does not allow copying answers.
pub const NO_COPYING: &str = "this PDF's permissions do not allow copying its content, so its pages cannot be saved as pictures";
/// What a PDF export of a file that does not allow taking its pages answers.
pub const NO_EXTRACTING: &str =
    "this PDF's permissions do not allow its pages to be saved into another file";

/// A page's text as the view reads it (#2337): PdfCraft's `PageText`
/// behind the engine, so its search, hit tests and reading order stay
/// PdfCraft's own and are never copied into the suite. Glyph indexes are
/// the text's, in reading order.
pub trait PdfText: Send + Sync + std::fmt::Debug {
    /// How many glyphs.
    fn len(&self) -> usize;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The text was cut short (the reader's glyph cap).
    fn truncated(&self) -> bool;
    /// The text of glyphs `range`, line breaks and spaces put back.
    fn text_of(&self, range: Range<usize>) -> String;
    /// The whole page's text.
    fn plain_text(&self) -> String;
    /// Where `needle` is, any case, as glyph ranges.
    fn find(&self, needle: &str) -> Vec<Range<usize>> {
        self.find_opts(needle, false, false)
    }
    /// Where `needle` is, as glyph ranges.
    fn find_opts(&self, needle: &str, case_sensitive: bool, whole_words: bool)
    -> Vec<Range<usize>>;
    /// The glyph nearest the point `(x, y)` (view space, points).
    fn nearest(&self, x: f32, y: f32) -> Option<usize>;
    /// The word glyph `i` is in, as `(first, end)`.
    fn word_at(&self, i: usize) -> Option<(usize, usize)>;
    /// The line glyph `i` is in, as `(first, end)`.
    fn line_at(&self, i: usize) -> Option<(usize, usize)>;
    /// The boxes glyphs `range` cover, one per line run.
    fn line_rects(&self, range: Range<usize>) -> Vec<[f32; 4]>;
    /// Glyph `i`'s box (view space, points), if there is one.
    fn glyph_rect(&self, i: usize) -> Option<[f32; 4]>;
}

/// A printer as the Print dialog offers it (#2258).
#[derive(Clone, Debug, PartialEq)]
pub struct PrinterInfo {
    /// What the spooler knows it by (`lp -d`).
    pub name: String,
    /// What the list shows: the printer's own description and its name
    /// when they differ (a CUPS queue cannot hold dots or spaces).
    pub shown: String,
    pub default: bool,
    /// Its default paper, as an index into [`PdfEngine::papers`], when the
    /// spooler says and it is one of them.
    pub paper: Option<usize>,
}

/// What an importer made: the document, and the package holding its media
/// when it has any (a Web Page's images, a PDF's pictures and header and
/// footer parts).
pub struct ConvertedDoc {
    pub doc: docxcore::model::Document,
    pub base: Option<docxcore::package::Package>,
}

impl ConvertedDoc {
    pub fn plain(doc: docxcore::model::Document) -> Self {
        ConvertedDoc { doc, base: None }
    }
}

/// The PDF engine (#2337): everything of the suite's PDF view that needs
/// PdfCraft. The host exe links `docxy-pdf-engine` and passes its
/// `engine()` as `ext::Extensions::pdf`; a host that passes none has no PDF
/// view (its tab says so) and converts a PDF by its text alone.
pub trait PdfEngine: Send + Sync {
    /// The `--pdf-worker` child (`<exe> --pdf-worker <file> [<ms>]`): its
    /// exit code when `args` ask for one, else `None`. Called first thing in
    /// the suite's `run`, before any window.
    fn child_main(&self, args: &[OsString]) -> Option<i32>;
    /// Answer requests from `input` on `output` until `input` ends, over the
    /// file's `bytes` (or why they could not be read): the worker's protocol,
    /// in this process (unit tests and `DOCXY_CONVERT_IN_PROCESS=1`), with
    /// no watchdog.
    fn serve(
        &self,
        bytes: Result<Arc<Vec<u8>>, String>,
        input: &mut dyn BufRead,
        output: &mut dyn Write,
    );
    /// A page's text from the worker's answer; `Err` when it makes no sense.
    fn page_text(&self, wire: TextWire) -> Result<Arc<dyn PdfText>, String>;
    /// Convert to editable document with the PDF's layout (#2257), or as
    /// the text importer does when that fails or keeps nothing.
    fn convert(&self, bytes: &[u8]) -> Result<ConvertedDoc, String>;
    /// The system's printers, the default first, each with its default
    /// paper (#2258). Slow: call it on a thread of its own.
    fn printers(&self) -> Vec<PrinterInfo>;
    /// The papers the Print dialog offers: name and size in points,
    /// portrait. US Letter first.
    fn papers(&self) -> &'static [(&'static str, (f64, f64))];
    /// The paper of [`Self::papers`] a page of `size` points matches,
    /// either way round.
    fn matching_paper(&self, size: (f64, f64)) -> Option<usize>;
    /// The 0-based pages `range` (as typed: `1-3, 6, 9-`, or page labels)
    /// names in a document of `count` pages labelled `labels`, or why it
    /// names none, in English.
    fn select_pages(
        &self,
        count: usize,
        range: &str,
        labels: &[String],
    ) -> Result<Vec<usize>, String>;
}

/// Whether the point `(x, y)` lies in the quadrilateral `q` (`x1 y1 … x4
/// y4`), edges included: the union of the four triangles its corners make,
/// as writers disagree on the corners' order. PdfCraft's own
/// (`pdfcraft-render`'s `link_area.rs`, rev eeee51ff), copied so the
/// suite's link hit test needs no PdfCraft (#2337).
pub fn quad_contains(q: &[f32; 8], x: f32, y: f32) -> bool {
    if !(x.is_finite() && y.is_finite()) {
        return false;
    }
    let p = [[q[0], q[1]], [q[2], q[3]], [q[4], q[5]], [q[6], q[7]]];
    [[0, 1, 2], [0, 1, 3], [0, 2, 3], [1, 2, 3]]
        .iter()
        .any(|&[a, b, c]| triangle_contains(p[a], p[b], p[c], [x, y]))
}

/// Worked in `f64`: in `f32` the cross products of far-apart finite
/// corners overflow to infinity and their differences to NaN, which no sign
/// test rejects.
fn triangle_contains(a: [f32; 2], b: [f32; 2], c: [f32; 2], p: [f32; 2]) -> bool {
    let [a, b, c, p] = [a, b, c, p].map(|[x, y]| [f64::from(x), f64::from(y)]);
    let cross = |o: [f64; 2], u: [f64; 2], v: [f64; 2]| {
        (u[0] - o[0]) * (v[1] - o[1]) - (u[1] - o[1]) * (v[0] - o[0])
    };
    // A triangle with no area holds no point (it would otherwise hold its
    // whole line).
    if cross(a, b, c) == 0.0 {
        return false;
    }
    let (d1, d2, d3) = (cross(a, b, p), cross(b, c, p), cross(c, a, p));
    let negative = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let positive = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(negative && positive)
}

/// The paragraph style new header (`Header`) or footer (`Footer`) content
/// uses: the suite's header and footer editing, and a converted PDF's
/// running headers and footers (#2257).
pub fn style_id(is_header: bool) -> &'static str {
    if is_header { "Header" } else { "Footer" }
}

/// One empty paragraph in the Header or Footer style: a new part's content.
pub fn empty_content(is_header: bool) -> String {
    format!(
        "<w:p><w:pPr><w:pStyle w:val=\"{}\"/></w:pPr></w:p>",
        style_id(is_header)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quad_holds_its_inside_and_edges_in_any_corner_order() {
        // Counterclockwise from bottom-left, and the text-markup order.
        let ccw = [0., 0., 10., 0., 10., 5., 0., 5.];
        let markup = [0., 5., 10., 5., 0., 0., 10., 0.];
        for q in [ccw, markup] {
            assert!(quad_contains(&q, 5., 2.5));
            assert!(quad_contains(&q, 0., 0.));
            assert!(quad_contains(&q, 10., 5.));
            assert!(!quad_contains(&q, 10.5, 2.5));
            assert!(!quad_contains(&q, f32::NAN, 1.));
        }
        // No area: holds nothing.
        assert!(!quad_contains(&[0., 0., 1., 1., 2., 2., 3., 3.], 1., 1.));
    }

    #[test]
    fn the_shared_bounds_are_the_conversions() {
        assert_eq!(TIMEOUT, Duration::from_secs(20));
        assert!(Op::Print { job: print_job() }.timeout(TIMEOUT) == TIMEOUT * JOB_FACTOR);
    }

    fn print_job() -> PrintJob {
        PrintJob {
            pages: vec![0],
            paper_name: None,
            paper: (612., 792.),
            sizing: Sizing::Fit,
            orientation: Orient::Auto,
            content: PrintContent::Document,
            printer: None,
            copies: 1,
            collate: true,
            title: String::new(),
            spool: Spool::System,
        }
    }
}
