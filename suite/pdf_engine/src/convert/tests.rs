//! The conversion's own checks (#2257): the fallback to the text importer
//! and the code colours and text-box twins. The corpus conversions, checked
//! as the tab saves them, are the suite's (`pdf_view/convert_tests.rs`).

use super::*;
use docxcore::model::Block;
use std::path::Path;

fn corpus(name: &str) -> Vec<u8> {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../corpus/pdf-view/{name}.pdf"));
    std::fs::read(path).unwrap()
}

/// A paragraph's text, through text boxes too.
fn text(b: &Block) -> String {
    match b {
        Block::Paragraph(p) => p
            .content
            .iter()
            .map(|i| match i {
                Inline::TextBox { blocks, .. } => blocks.iter().map(text).collect(),
                other => other.text(),
            })
            .collect(),
        other => other.plain_text(),
    }
}

fn simple_pdf() -> Vec<u8> {
    let md = docxcore::markdown::from_markdown("Words the text importer reads.\n");
    docxcore::export::to_pdf(&md, &docxcore::export::PdfOptions::default())
}

#[test]
fn a_failing_or_panicking_pdfcraft_step_falls_back() {
    let pdf = simple_pdf();
    let texts = |c: ConvertedDoc| c.doc.body.iter().map(text).collect::<String>();
    let failed = convert_with(&pdf, |_| Err("PdfCraft refused it".into())).unwrap();
    assert!(failed.base.is_none(), "the text importer's document");
    assert!(texts(failed).contains("Words the text importer reads."));
    let panicked = convert_with(&pdf, |_| panic!("a bug in the layout step")).unwrap();
    assert!(texts(panicked).contains("Words the text importer reads."));
    // The layout step's own document when it has one.
    let own = convert_with(&pdf, layout).unwrap();
    assert!(own.base.is_some());
}

/// The layout step stops at its clock checks and its block cap, so the
/// text importer still has time in the same child (#2257 r1, r2).
#[test]
fn a_layout_past_its_limits_falls_back_to_the_text_importer() {
    let bytes = corpus("convert");
    let now = Instant::now();
    let far = now + Duration::from_secs(600);
    let falls_back = |limits: Limits, why: &str| {
        assert_eq!(layout_within(&bytes, limits).err().as_deref(), Some(why));
        let c = convert_with(&bytes, |b| layout_within(b, limits)).unwrap();
        assert!(c.base.is_none(), "the text importer's document");
        let all: String = c.doc.body.iter().map(text).collect();
        assert!(all.contains("spoonbills"), "{all}");
    };
    // Reading past its time.
    falls_back(
        Limits {
            read: now,
            done: far,
            blocks: MAX_LAYOUT_BLOCKS,
        },
        LAYOUT_TOO_LONG,
    );
    // Read in time, but the export and its loading late.
    falls_back(
        Limits {
            read: far,
            done: now,
            blocks: MAX_LAYOUT_BLOCKS,
        },
        LAYOUT_TOO_LONG,
    );
    // More blocks than the cap (convert.pdf has about 50).
    falls_back(
        Limits {
            read: far,
            done: far,
            blocks: 10,
        },
        LAYOUT_TOO_BIG,
    );
    // The real limits convert it, and leave the text importer a third of
    // the child's time after the export's.
    assert!(layout(&bytes).unwrap().is_some());
    assert!(READ_TIME < DONE_TIME);
    assert!(docxy_pdf_wire::TIMEOUT - DONE_TIME >= Duration::from_secs(6));
}

#[test]
fn a_conversion_that_keeps_nothing_falls_back() {
    let blank = docxcore::export::to_pdf(
        &docxcore::markdown::from_markdown(""),
        &docxcore::export::PdfOptions::default(),
    );
    assert!(layout(&blank).unwrap().is_none());
    let why = convert(&blank).err().expect("the text importer's error");
    assert_eq!(why, docxcore::import::import_pdf(&blank).err().unwrap());
    let kept_nothing = convert_with(&simple_pdf(), |_| Ok(None)).unwrap();
    assert!(kept_nothing.base.is_none());
}

#[test]
fn code_colours_are_exact_and_never_black() {
    for k in [1, 2, 255, 256, 65_535, 65_536, MAX_CODES] {
        let hex = hex(code_color(k)).unwrap();
        assert_eq!(code_of(&hex, MAX_CODES), Some(k), "{hex}");
    }
    assert_eq!(code_of("000000", 10), None);
    assert_eq!(code_of("00000B", 10), None);
    assert_eq!(code_of("FF0000", 10), None);
}

#[test]
fn twin_copies_are_the_identical_text_box_contents() {
    let raw = "<w:r><mc:AlternateContent><mc:Choice><w:txbxContent><w:p>a</w:p></w:txbxContent>\
               </mc:Choice><mc:Fallback><w:txbxContent><w:p>a</w:p></w:txbxContent>\
               <w:txbxContent><w:p>b</w:p></w:txbxContent></mc:Fallback></mc:AlternateContent></w:r>";
    let twins = twin_copies(raw);
    assert_eq!(twins.len(), 2);
    assert!(twins.iter().all(|r| &raw[r.clone()] == "<w:p>a</w:p>"));
    let nested = "<w:txbxContent><w:txbxContent>x</w:txbxContent></w:txbxContent>";
    assert!(twin_copies(nested).is_empty());
}
