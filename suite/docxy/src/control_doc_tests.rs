//! Word control verbs on demo tabs (#2327), without a window.
use super::*;
use crate::control::Effect;
use core::prelude::v1::test;

fn args(text: &str) -> Json {
    Json::parse(text).unwrap()
}

/// A Word tab of three paragraphs, clean.
fn word() -> DocTab {
    let mut tab = blank_docx_tab("Notes.docx");
    if let Surface::Doc(ed) = &mut tab.surface {
        agent::replace_range(ed, 0, 0, "Alpha\nBeta\nGamma").unwrap();
    }
    tab.dirty = false;
    tab
}

fn sheet() -> DocTab {
    let mut tab = blank_docx_tab("Book1.xlsx");
    tab.kind = Kind::Xlsx;
    tab.surface = new_sheet_surface();
    tab
}

fn call(tabs: &mut [DocTab], verb: &str, a: &str) -> Result<(Json, Effect), String> {
    doc_verb(tabs, 0, verb, &args(a), DocPolicy::default()).expect("a Word verb")
}

fn texts(tab: &DocTab) -> Vec<String> {
    docxcore::import::paragraph_texts(&editor(tab).doc)
}

/// The QAT's Undo on a Word tab: `with_editor`'s edit, `ed.undo()`.
fn ui_undo(tab: &mut DocTab) {
    tab.edit_with(|ed| {
        let done = ed.undo();
        (done, done)
    });
}

#[test]
fn reads_answer_terminal_docxys_shapes() {
    let mut tabs = vec![word()];
    let (path, effect) = call(&mut tabs, "doc.path", "{}").unwrap();
    assert_eq!(effect, Effect::default());
    assert_eq!(path.get_str("format"), Some("docx"));
    assert_eq!(path.get("blocks").and_then(Json::as_usize), Some(3));
    assert_eq!(path.get("tab").and_then(Json::as_usize), Some(0));
    assert_eq!(path.get("modified").and_then(Json::as_bool), Some(false));
    let (read, _) = call(&mut tabs, "doc.read", r#"{"range":"1..2"}"#).unwrap();
    assert_eq!(read.get_str("text"), Some("Beta\n\nGamma"));
    assert_eq!(read.get("total").and_then(Json::as_usize), Some(3));
    let (found, _) = call(&mut tabs, "doc.find", r#"{"query":"gam"}"#).unwrap();
    assert_eq!(found.get("count").and_then(Json::as_usize), Some(1));
    let (export, _) = call(&mut tabs, "doc.export", r#"{"format":"text"}"#).unwrap();
    assert!(export.get_str("text").unwrap().contains("Beta"));
    let (stats, _) = call(&mut tabs, "doc.stats", "{}").unwrap();
    assert_eq!(stats.get("paragraphs").and_then(Json::as_usize), Some(3));
    for verb in [
        "doc.outline",
        "doc.metadata",
        "doc.comments",
        "doc.notes",
        "doc.header",
        "doc.footer",
    ] {
        call(&mut tabs, verb, "{}").unwrap_or_else(|e| panic!("{verb}: {e}"));
    }
    assert!(!tabs[0].dirty, "a read leaves the tab clean");
}

/// Each write is one step on the tab's own undo stack: it dirties the tab,
/// bumps the edit generation and repaints, and the UI's Undo gives the
/// original back.
#[test]
fn every_write_is_one_undo_step_through_the_tabs_own_undo() {
    let writes = [
        ("doc.insert", r#"{"at":1,"text":"New"}"#),
        ("doc.append", r#"{"text":"Last"}"#),
        ("doc.replace-range", r#"{"start":0,"end":1,"text":"One"}"#),
        ("doc.replace-all", r#"{"query":"a","text":"o"}"#),
        ("doc.format", r#"{"start":0,"end":2,"patch":{"bold":true}}"#),
        ("doc.set-style", r#"{"start":0,"style":"Heading1"}"#),
    ];
    for (verb, a) in writes {
        let mut tabs = vec![word()];
        let before = editor(&tabs[0]).doc.clone();
        let generation = crate::edit_generation();
        let (_, effect) = call(&mut tabs, verb, a).unwrap_or_else(|e| panic!("{verb}: {e}"));
        assert!(effect.repaint && effect.activity, "{verb}");
        assert!(tabs[0].dirty, "{verb} dirties the tab");
        assert!(
            crate::edit_generation() > generation,
            "{verb} bumps the generation"
        );
        assert_ne!(editor(&tabs[0]).doc, before, "{verb} changed nothing");
        ui_undo(&mut tabs[0]);
        assert_eq!(editor(&tabs[0]).doc, before, "{verb} is one undo step");
    }
}

#[test]
fn undo_and_redo_verbs_move_the_same_stack() {
    let mut tabs = vec![word()];
    call(&mut tabs, "doc.insert", r#"{"at":0,"text":"Top"}"#).unwrap();
    assert_eq!(texts(&tabs[0])[0], "Top");
    let (undone, _) = call(&mut tabs, "doc.undo", "{}").unwrap();
    assert_eq!(undone.get("done").and_then(Json::as_bool), Some(true));
    assert_eq!(texts(&tabs[0])[0], "Alpha");
    let (redone, _) = call(&mut tabs, "doc.redo", "{}").unwrap();
    assert_eq!(redone.get("done").and_then(Json::as_bool), Some(true));
    assert_eq!(texts(&tabs[0])[0], "Top");
}

#[test]
fn replace_all_with_no_match_changes_nothing() {
    let mut tabs = vec![word()];
    let (reply, effect) = call(
        &mut tabs,
        "doc.replace-all",
        r#"{"query":"zzz","text":"y"}"#,
    )
    .unwrap();
    assert_eq!(reply.get("replaced").and_then(Json::as_usize), Some(0));
    assert_eq!(effect, Effect::default());
    assert!(!tabs[0].dirty);
}

#[test]
fn a_verb_aimed_at_another_kind_of_tab_names_the_kind() {
    let mut tabs = vec![sheet(), word()];
    let e = call(&mut tabs, "doc.read", "{}").unwrap_err();
    assert_eq!(e, "the active tab is not a Word document");
    let e = call(&mut tabs, "doc.read", r#"{"tab":0}"#).unwrap_err();
    assert_eq!(e, "tab 0 is not a Word document");
    // `tab` by title finds the Word tab among the others.
    let (path, _) = call(&mut tabs, "doc.path", r#"{"tab":"notes"}"#).unwrap();
    assert_eq!(path.get("tab").and_then(Json::as_usize), Some(1));
    let e = call(&mut tabs, "doc.path", r#"{"tab":"book1"}"#).unwrap_err();
    assert_eq!(e, "no Word tab matches 'book1'");
}

#[test]
fn locked_and_view_only_documents_refuse_writes_in_the_uis_words() {
    let mut tabs = vec![word()];
    tabs[0].access.protected = true;
    let e = call(&mut tabs, "doc.insert", r#"{"at":0,"text":"x"}"#).unwrap_err();
    assert_eq!(e, tabs[0].access.locked_status());
    // Reads still answer.
    call(&mut tabs, "doc.read", "{}").unwrap();
    tabs[0].access.protected = false;
    tabs[0].access.marked_final = true;
    let e = call(&mut tabs, "doc.undo", "{}").unwrap_err();
    assert_eq!(e, tabs[0].access.locked_status());
    tabs[0].access.marked_final = false;
    let view_only = DocPolicy { view_only: true };
    let e = doc_verb(
        &mut tabs,
        0,
        "doc.append",
        &args(r#"{"text":"x"}"#),
        view_only,
    )
    .unwrap()
    .unwrap_err();
    assert_eq!(e, VIEW_ONLY_STATUS);
    assert_eq!(texts(&tabs[0]).len(), 3, "nothing was written");
    assert!(!tabs[0].dirty);
}

#[test]
fn markdown_lists_take_the_documents_list_ids() {
    // A document with no package keeps docxy's own lists, 1 and 2, which
    // its first save defines, as Bullets does.
    let mut tabs = vec![word()];
    call(
        &mut tabs,
        "doc.append",
        r#"{"text":"- one\n- two\n\n1. first","markdown":true}"#,
    )
    .unwrap();
    let ids: Vec<Option<i32>> = editor(&tabs[0])
        .doc
        .body
        .iter()
        .filter_map(|b| match b {
            Block::Paragraph(p) => Some(p.props.num_id),
            _ => None,
        })
        .filter(Option::is_some)
        .collect();
    assert_eq!(ids, vec![Some(1), Some(1), Some(2)]);

    // A Word document whose own numId 1 is not docxy's: the reserved ids,
    // defined in its numbering part.
    let mut tab = word();
    let mut pkg = docxcore::package::new_package(editor(&tab).doc.clone());
    pkg.add_markdown_numbering();
    assert!(pkg.set_part(
        "word/numbering.xml",
        br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:numbering xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:abstractNum w:abstractNumId="0"><w:lvl w:ilvl="0"><w:numFmt w:val="bullet"/></w:lvl></w:abstractNum><w:abstractNum w:abstractNumId="1"><w:lvl w:ilvl="0"><w:numFmt w:val="decimal"/></w:lvl></w:abstractNum><w:num w:numId="1"><w:abstractNumId w:val="0"/></w:num><w:num w:numId="2"><w:abstractNumId w:val="1"/></w:num></w:numbering>"#
            .to_vec(),
    ));
    tab.pkg = Some(pkg);
    let reserved = ListIds::of_package(tab.pkg.as_ref());
    assert_ne!(reserved.id(true), 1);
    let mut tabs = vec![tab];
    call(
        &mut tabs,
        "doc.append",
        r#"{"text":"- one","markdown":true}"#,
    )
    .unwrap();
    let last = editor(&tabs[0])
        .doc
        .body
        .iter()
        .rev()
        .find_map(|b| match b {
            Block::Paragraph(p) => p.props.num_id,
            _ => None,
        });
    assert_eq!(last, Some(reserved.id(true)));
    let numbering = tabs[0]
        .pkg
        .as_ref()
        .unwrap()
        .part_text("word/numbering.xml")
        .unwrap();
    assert!(
        numbering.contains(&format!("w:numId=\"{}\"", reserved.id(true))),
        "{numbering}"
    );
}

#[test]
fn doc_save_is_the_hosts() {
    let mut tabs = vec![word()];
    assert!(doc_verb(&mut tabs, 0, "doc.save", &args("{}"), DocPolicy::default()).is_none());
    assert!(doc_verb(&mut tabs, 0, "cell.get", &args("{}"), DocPolicy::default()).is_none());
}

#[test]
fn the_header_editor_a_dialog_and_track_changes_refuse_in_the_uis_words() {
    let mut tabs = vec![word()];
    tabs[0].hf_edit = Some(HfEdit {
        editor: Editor::new(empty_doc()),
        part_name: "word/header1.xml".into(),
        is_header: true,
        section: 0,
        variant: docxcore::package::HeaderVariant::Default,
        show_text: true,
    });
    for verb in ["doc.insert", "doc.undo"] {
        let e = call(&mut tabs, verb, r#"{"at":0,"text":"x"}"#).unwrap_err();
        assert_eq!(e, HF_OPEN, "{verb}");
    }
    call(&mut tabs, "doc.read", "{}").unwrap();
    tabs[0].hf_edit = None;

    let d = crate::reopen_dialog(std::path::Path::new("/tmp/Notes.docx"), OpenMode::Normal);
    let title = d.title.clone();
    tabs[0].dialogs.push(d);
    let e = call(&mut tabs, "doc.append", r#"{"text":"x"}"#).unwrap_err();
    assert_eq!(e, format!("a dialog is open: {title}"));
    tabs[0].dialogs.clear();

    if let Surface::Doc(ed) = &mut tabs[0].surface {
        ed.set_track_changes(Some(docxcore::editor::TrackAuthor {
            author: "Agent".into(),
            clock: || "2026-12-01T00:00:00Z".into(),
        }));
    }
    let e = call(&mut tabs, "doc.append", r#"{"text":"- x","markdown":true}"#).unwrap_err();
    assert!(e.starts_with("Track Changes is on"), "{e}");
    assert_eq!(texts(&tabs[0]).len(), 3, "nothing was written");
    assert!(!tabs[0].dirty);
}

fn ed_mut(tab: &mut DocTab) -> &mut Editor {
    let Surface::Doc(ed) = &mut tab.surface else {
        panic!("a document")
    };
    ed
}

/// The person's caret and selection stay on their own text: an edit
/// before them moves them with it, one after or a format leaves them, one
/// over them puts the caret at the edit's start.
#[test]
fn the_persons_caret_and_selection_stay_on_their_text() {
    let mut tabs = vec![word()];
    // "Gamma" is block 2: the caret after "Gam", the selection "am".
    ed_mut(&mut tabs[0]).caret = Caret::top(2, 3);
    ed_mut(&mut tabs[0]).anchor = Some(Caret::top(2, 1));
    call(&mut tabs, "doc.insert", r#"{"at":0,"text":"New\nNewer"}"#).unwrap();
    assert_eq!(editor(&tabs[0]).caret, Caret::top(4, 3));
    assert_eq!(editor(&tabs[0]).anchor, Some(Caret::top(4, 1)));
    assert_eq!(texts(&tabs[0])[4], "Gamma");
    call(&mut tabs, "doc.append", r#"{"text":"Last"}"#).unwrap();
    call(
        &mut tabs,
        "doc.format",
        r#"{"start":0,"end":5,"patch":{"bold":true}}"#,
    )
    .unwrap();
    call(
        &mut tabs,
        "doc.replace-range",
        r#"{"start":0,"text":"Top"}"#,
    )
    .unwrap();
    assert_eq!(editor(&tabs[0]).caret, Caret::top(4, 3), "edits elsewhere");
    assert_eq!(editor(&tabs[0]).anchor, Some(Caret::top(4, 1)));
    // An edit over the selection: the caret goes to its start, no selection.
    call(
        &mut tabs,
        "doc.replace-range",
        r#"{"start":3,"end":4,"text":"Over"}"#,
    )
    .unwrap();
    assert_eq!(editor(&tabs[0]).caret, Caret::top(3, 0));
    assert_eq!(editor(&tabs[0]).anchor, None);
}

#[test]
fn a_comment_being_written_refuses_writes() {
    let mut tabs = vec![word()];
    tabs[0].comment_draft = Some(CommentDraft {
        text: "Half a thought".into(),
        caret: 4,
        sel: false,
        len: 14,
    });
    let e = call(&mut tabs, "doc.insert", r#"{"at":0,"text":"x"}"#).unwrap_err();
    assert_eq!(e, COMMENT_OPEN);
    assert!(!tabs[0].dirty);
    call(&mut tabs, "doc.read", "{}").unwrap();
}

/// Replace All keeps the person's caret on its character: past the matches
/// before it in its paragraph, and a selection elsewhere survives.
#[test]
fn replace_all_keeps_the_caret_on_its_character() {
    let mut tabs = vec![word()];
    // "Gamma": the caret before its second "m", the selection from "B|eta".
    ed_mut(&mut tabs[0]).caret = Caret::top(2, 3);
    ed_mut(&mut tabs[0]).anchor = Some(Caret::top(1, 1));
    let (reply, _) = call(
        &mut tabs,
        "doc.replace-all",
        r#"{"query":"a","text":"XY","case_sensitive":true}"#,
    )
    .unwrap();
    assert_eq!(reply.get("replaced").and_then(Json::as_usize), Some(4));
    assert_eq!(texts(&tabs[0])[2], "GXYmmXY");
    // One "a" (one character) became "XY" before it: one further on, still
    // before the second "m".
    assert_eq!(editor(&tabs[0]).caret, Caret::top(2, 4));
    assert_eq!(editor(&tabs[0]).anchor, Some(Caret::top(1, 1)));

    // A caret inside a match goes to its start.
    let mut tabs = vec![word()];
    ed_mut(&mut tabs[0]).caret = Caret::top(2, 2);
    call(
        &mut tabs,
        "doc.replace-all",
        r#"{"query":"amm","text":"o"}"#,
    )
    .unwrap();
    assert_eq!(texts(&tabs[0])[2], "Goa");
    assert_eq!(editor(&tabs[0]).caret, Caret::top(2, 1));
    assert_eq!(editor(&tabs[0]).anchor, None);
}
