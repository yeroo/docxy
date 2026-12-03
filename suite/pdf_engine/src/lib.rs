//! The suite's PDF engine (#2337): every part of the PDF view that needs
//! PdfCraft, out of the suite's dylib.
//!
//! - The `--pdf-worker` child (#2245): every byte of a PDF is parsed, drawn
//!   and read for text here, in a copy of the host exe, `<exe> --pdf-worker
//!   <file> [<ms>]`, handled at the very top of the suite's `run` before any
//!   window. A file that crashes, aborts, overflows the stack or eats memory
//!   there costs a page placeholder, never the suite. The protocol (a line of
//!   JSON per request and answer, a raster's pixels after their line) is
//!   `docxy-pdf-wire`'s; the parent's side is the suite's `pdf_view::worker`.
//!   The child reads its file once and keeps one `PageRenderer`; it ends at
//!   the end of its input, or by its own watchdog when one request runs past
//!   twice its own timeout (a spin the suite can no longer kill).
//! - Convert to editable document with the layout (#2257, [`convert`]), in
//!   the suite's converting child.
//! - A page's text ([`PdfText`] over PdfCraft's `PageText`), the printers,
//!   the papers and page ranges (#2258), for the suite's view and dialogs.
//!
//! Why a crate of its own: the suite library is a Rust dylib, and a Windows
//! DLL exports at most 65,535 symbols (LNK1189). PdfCraft and what it brings
//! (hayro, lopdf, vello, fonts) were about 14,700 of the dylib's exports.
//! The suite library never names this crate (outside its unit tests); the
//! host exe does, and hands [`engine()`] to the suite as
//! `ext::Extensions::pdf`. Linked into the exe, it reaches the suite's
//! shared crates (docxcore, serde) through the dylib.

use docxy_pdf_wire::*;
use pdfcraft_render::{PageText, TextGlyph};
use serde::Serialize;
use std::ffi::OsString;
use std::io::{BufRead, Write};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub mod convert;
mod doc;

/// The engine: what the host exe passes the suite.
pub fn engine() -> &'static dyn PdfEngine {
    &Engine
}

/// The one [`PdfEngine`]: PdfCraft's.
struct Engine;

impl PdfEngine for Engine {
    fn child_main(&self, args: &[OsString]) -> Option<i32> {
        child_main(args)
    }

    fn serve(
        &self,
        bytes: Result<Arc<Vec<u8>>, String>,
        input: &mut dyn BufRead,
        output: &mut dyn Write,
    ) {
        serve(bytes, input, output, None, |_| {});
    }

    fn page_text(&self, wire: TextWire) -> Result<Arc<dyn PdfText>, String> {
        page_text(wire).map(text)
    }

    fn convert(&self, bytes: &[u8]) -> Result<ConvertedDoc, String> {
        convert::convert(bytes)
    }

    fn printers(&self) -> Vec<PrinterInfo> {
        printers()
    }

    fn papers(&self) -> &'static [(&'static str, (f64, f64))] {
        &PAPERS
    }

    fn matching_paper(&self, size: (f64, f64)) -> Option<usize> {
        pdfcraft_print::matching_paper(size)
    }

    fn select_pages(
        &self,
        count: usize,
        range: &str,
        labels: &[String],
    ) -> Result<Vec<usize>, String> {
        select_pages(count, range, labels)
    }
}

/// PdfCraft's papers, as a static the trait can lend.
static PAPERS: [(&str, (f64, f64)); pdfcraft_print::PAPERS.len()] = pdfcraft_print::PAPERS;

/// A page's text for the suite: PdfCraft's own.
pub fn text(t: PageText) -> Arc<dyn PdfText> {
    Arc::new(Text(t))
}

/// [`PdfText`] over PdfCraft's `PageText`.
#[derive(Debug)]
struct Text(PageText);

impl PdfText for Text {
    fn len(&self) -> usize {
        self.0.glyphs.len()
    }

    fn truncated(&self) -> bool {
        self.0.truncated
    }

    fn text_of(&self, range: Range<usize>) -> String {
        self.0.text_of(range)
    }

    fn plain_text(&self) -> String {
        self.0.plain_text()
    }

    fn find_opts(
        &self,
        needle: &str,
        case_sensitive: bool,
        whole_words: bool,
    ) -> Vec<Range<usize>> {
        self.0.find_opts(needle, case_sensitive, whole_words)
    }

    fn nearest(&self, x: f32, y: f32) -> Option<usize> {
        self.0.nearest(x, y)
    }

    fn word_at(&self, i: usize) -> Option<(usize, usize)> {
        self.0.word_at(i)
    }

    fn line_at(&self, i: usize) -> Option<(usize, usize)> {
        self.0.line_at(i)
    }

    fn line_rects(&self, range: Range<usize>) -> Vec<[f32; 4]> {
        self.0.line_rects(range)
    }

    fn glyph_rect(&self, i: usize) -> Option<[f32; 4]> {
        self.0.glyphs.get(i).map(|g| g.rect)
    }
}

/// The system's printers, the default first, each with its default paper:
/// `lpstat` and the queues' PPDs on CUPS, `EnumPrinters` on Windows. Slow.
fn printers() -> Vec<PrinterInfo> {
    let printers = pdfcraft_print::spool::printers();
    let mut out: Vec<PrinterInfo> = printers
        .into_iter()
        .map(|p| {
            let paper = pdfcraft_print::printer_default_paper(&p.name)
                .and_then(|(_, size)| pdfcraft_print::matching_paper(size));
            let shown = if p.description.trim().is_empty() || p.description == p.name {
                p.name.clone()
            } else {
                format!("{} ({})", p.description, p.name)
            };
            PrinterInfo {
                name: p.name,
                shown,
                default: p.default,
                paper,
            }
        })
        .collect();
    out.sort_by_key(|p| !p.default);
    out
}

/// `range` of a document of `count` pages labelled `labels`, or why not.
fn select_pages(count: usize, range: &str, labels: &[String]) -> Result<Vec<usize>, String> {
    pdfcraft_print::select_pages(
        count,
        Some(range),
        labels,
        pdfcraft_print::range::Subset::All,
        false,
    )
    .map_err(|e| e.said(&pdfcraft_print::in_english))
    .and_then(|p| {
        if p.is_empty() {
            Err(pdfcraft_print::PrintError::NoPages.said(&pdfcraft_print::in_english))
        } else {
            Ok(p)
        }
    })
}

// ---- the child --------------------------------------------------------------

/// The child's side: when the command line asks for a worker, serve and
/// return the exit code. Called first thing in `run`.
fn child_main(args: &[OsString]) -> Option<i32> {
    if args.get(1).and_then(|a| a.to_str()) != Some(FLAG) {
        return None;
    }
    let Some(path) = args.get(2) else {
        eprintln!("docxy: {FLAG} <file.pdf> [<timeout ms>]");
        return Some(EXIT_USAGE);
    };
    let timeout = args
        .get(3)
        .and_then(|a| a.to_str())
        .and_then(|s| s.parse::<u64>().ok())
        .map_or(TIMEOUT, Duration::from_millis);
    Some(run(Path::new(path), timeout, |_| {}))
}

/// Public for the suite's worker tests, whose child (the test binary) runs
/// it with a misbehaving `before`.
///
/// Serve `path` on this process's stdin and stdout, under a watchdog that
/// ends the process when one request runs past twice its own timeout
/// ([`Op::timeout`] of `timeout`). `before`
/// sees each request first (the tests' misbehaving children).
pub fn run(path: &Path, timeout: Duration, before: impl FnMut(&Op)) -> i32 {
    first_to_go();
    limit_memory();
    let bytes = std::fs::read(path)
        .map(Arc::new)
        .map_err(|e| format!("the file could not be read: {e}"));
    let busy = Arc::new(Busy::new(timeout));
    watchdog(busy.clone(), timeout.saturating_mul(2));
    let stdin = std::io::stdin().lock();
    let stdout = std::io::BufWriter::new(std::io::stdout().lock());
    serve(bytes, stdin, stdout, Some(&busy), before);
    0
}

/// When the request being answered started (ms since `base`, 0: none),
/// and how long it may run before the watchdog ends the child: twice its
/// own timeout ([`Op::timeout`], #2258), from the child's `timeout`.
#[derive(Default)]
struct Busy {
    since: AtomicU64,
    limit_ms: AtomicU64,
    base: std::sync::OnceLock<Instant>,
    timeout: Duration,
}

impl Busy {
    fn now(&self) -> u64 {
        let base = self.base.get_or_init(Instant::now);
        // Never 0, which means idle.
        base.elapsed().as_millis() as u64 + 1
    }

    fn new(timeout: Duration) -> Busy {
        Busy {
            timeout,
            ..Busy::default()
        }
    }

    fn start(&self, op: &Op) {
        let limit = op.timeout(self.timeout).saturating_mul(2);
        self.limit_ms.store(
            u64::try_from(limit.as_millis()).unwrap_or(u64::MAX),
            Ordering::SeqCst,
        );
        self.since.store(self.now(), Ordering::SeqCst);
    }

    /// How long the request being answered may run.
    fn limit(&self) -> Duration {
        Duration::from_millis(self.limit_ms.load(Ordering::SeqCst))
    }

    fn stop(&self) {
        self.since.store(0, Ordering::SeqCst);
    }

    /// How long the current request has run.
    fn running(&self) -> Option<Duration> {
        let since = self.since.load(Ordering::SeqCst);
        (since != 0).then(|| Duration::from_millis(self.now().saturating_sub(since)))
    }
}

/// End the process when one request runs past its limit ([`Busy::start`];
/// `limit`, an ordinary request's, sets how often it looks): a child
/// spinning in a page whose parent is gone, or no longer waits, never
/// stops otherwise.
fn watchdog(busy: Arc<Busy>, limit: Duration) {
    let step = (limit / 8).clamp(Duration::from_millis(10), Duration::from_millis(500));
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(step);
            if busy.running().is_some_and(|ran| ran > busy.limit()) {
                std::process::exit(EXIT_WATCHDOG);
            }
        }
    });
}

/// Answer requests from `input` on `output` until `input` ends: the hello
/// line first, then one answer per request. A file that could not be read
/// answers every request with why.
fn serve(
    bytes: Result<Arc<Vec<u8>>, String>,
    mut input: impl BufRead,
    mut output: impl Write,
    busy: Option<&Busy>,
    mut before: impl FnMut(&Op),
) {
    let hello = Hello {
        hello: HELLO.into(),
        protocol: PROTOCOL,
    };
    if write_line(&mut output, &hello).is_err() || output.flush().is_err() {
        return;
    }
    let mut served: Option<doc::Served> = None;
    let mut line = String::new();
    loop {
        line.clear();
        match input.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let (head, body) = match serde_json::from_str::<Request>(line.trim()) {
            Ok(req) => {
                if let Some(b) = busy {
                    b.start(&req.op);
                }
                before(&req.op);
                let answered = match &bytes {
                    Ok(bytes) => served
                        .get_or_insert_with(|| doc::Served::new(bytes.clone()))
                        .answer(req.id, &req.op),
                    Err(why) => (failed(req.id, why.clone()), Vec::new()),
                };
                if let Some(b) = busy {
                    b.stop();
                }
                answered
            }
            Err(e) => (
                failed(0, format!("a request the reader does not know: {e}")),
                Vec::new(),
            ),
        };
        if write_line(&mut output, &head).is_err()
            || output.write_all(&body).is_err()
            || output.flush().is_err()
        {
            return;
        }
        // A form operation panicked: its working copy may be half changed,
        // so this child serves nothing more (#2255).
        if head.fatal {
            return;
        }
    }
}

fn write_line(out: &mut impl Write, value: &impl Serialize) -> std::io::Result<()> {
    serde_json::to_writer(&mut *out, value)?;
    out.write_all(b"\n")
}

fn failed(id: u64, why: String) -> Head {
    Head {
        id,
        error: Some(why),
        ..Head::default()
    }
}

/// `inspect`'s answer as the view needs it.
fn doc_meta(info: &pdfcraft_render::DocInfo) -> DocMeta {
    let mut outline = Vec::new();
    flatten(&info.outline, 0, &mut outline);
    DocMeta {
        pages: info
            .pages
            .iter()
            .map(|p| PageMeta {
                w: finite(p.width).max(1.),
                h: finite(p.height).max(1.),
                rotation: p.rotation,
                label: p.label.clone(),
            })
            .collect(),
        outline,
        title: info.title.clone().filter(|t| !t.trim().is_empty()),
        author: info.author.clone().filter(|t| !t.trim().is_empty()),
        version: info.pdf_version.clone(),
        ..DocMeta::default()
    }
}

fn flatten(items: &[pdfcraft_render::OutlineItem], depth: usize, out: &mut Vec<Bookmark>) {
    for item in items {
        if out.len() >= MAX_BOOKMARKS {
            return;
        }
        out.push(Bookmark {
            title: item.title.clone(),
            page: item.page,
            depth,
        });
        flatten(&item.children, depth + 1, out);
    }
}

/// Public for the suite's form tests, which compare PdfCraft's own drawing
/// of a page with the worker's pixels.
///
/// Premultiplied RGBA (the renderer's) as straight BGRA (gpui's images).
/// Pages are drawn over white, so alpha is 255 and only red and blue swap;
/// a pixel with less is un-premultiplied too.
pub fn straight_bgra(rgba: &[u8]) -> Vec<u8> {
    straight::<true>(rgba)
}

/// Premultiplied RGBA as straight RGBA, as a PNG takes it (#2258).
pub(crate) fn straight_rgba(rgba: &[u8]) -> Vec<u8> {
    straight::<false>(rgba)
}

/// Premultiplied RGBA un-premultiplied, in BGRA order when `BGR`.
fn straight<const BGR: bool>(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for &[r, g, b, a] in rgba.as_chunks::<4>().0 {
        let un = |c: u8| match a {
            255 => c,
            0 => 0,
            a => ((c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8,
        };
        if BGR {
            out.extend_from_slice(&[un(b), un(g), un(r), a]);
        } else {
            out.extend_from_slice(&[un(r), un(g), un(b), a]);
        }
    }
    out
}

fn finite(v: f32) -> f32 {
    if v.is_finite() { v } else { 0. }
}

/// JSON has no NaN: a broken box is sent as zeros.
fn text_wire(t: &PageText) -> TextWire {
    let f4 = |r: [f32; 4]| r.map(finite);
    TextWire {
        glyphs: t
            .glyphs
            .iter()
            .map(|g| GlyphWire {
                t: g.text.clone(),
                r: f4(g.rect),
                q: g.quad.map(|p| p.map(finite)),
                d: g.direction.map(finite),
            })
            .collect(),
        line_of: t.line_of.clone(),
        space_before: t.space_before.clone(),
        truncated: t.truncated,
    }
}

fn page_text(w: TextWire) -> Result<PageText, String> {
    let n = w.glyphs.len();
    if w.line_of.len() != n || w.space_before.len() != n {
        return Err(DIED.into());
    }
    Ok(PageText {
        glyphs: w
            .glyphs
            .into_iter()
            .map(|g| TextGlyph {
                text: g.t,
                rect: g.r,
                quad: g.q,
                direction: g.d,
            })
            .collect(),
        line_of: w.line_of,
        space_before: w.space_before,
        truncated: w.truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixels_go_over_as_straight_bgra() {
        // Opaque: red and blue swap.
        assert_eq!(straight_bgra(&[10, 20, 30, 255]), vec![30, 20, 10, 255]);
        // Half covered: un-premultiplied.
        assert_eq!(straight_bgra(&[50, 0, 100, 128]), vec![199, 0, 100, 128]);
        assert_eq!(straight_bgra(&[0, 0, 0, 0]), vec![0, 0, 0, 0]);
    }
}
