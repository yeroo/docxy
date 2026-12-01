//! The suite-level verbs' decisions (#2327), without a window.
use super::*;
use core::prelude::v1::test;

fn word(title: &str) -> DocTab {
    blank_docx_tab(title)
}

fn sheet(title: &str) -> DocTab {
    let mut tab = blank_docx_tab(title);
    tab.kind = Kind::Xlsx;
    tab.surface = new_sheet_surface();
    tab
}

/// A scratch directory, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("suite-control-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn tabs_list_rows_name_kind_title_path_dirty_and_active() {
    let mut tabs = vec![
        word("Notes.docx"),
        sheet("Book1.xlsx"),
        new_project_tab("Project1"),
    ];
    tabs[0].path = Some(PathBuf::from("/tmp/Notes.docx"));
    tabs[1].dirty = true;
    let mut mail = word("Inbox");
    mail.kind = Kind::Look;
    mail.surface = Surface::Placeholder;
    tabs.push(mail);
    let list = tabs_list(&tabs, 1);
    assert_eq!(list.get("active").and_then(Json::as_usize), Some(1));
    let rows = list.get("tabs").and_then(Json::as_array).unwrap();
    let kinds: Vec<&str> = rows.iter().map(|r| r.get_str("kind").unwrap()).collect();
    assert_eq!(kinds, ["word", "sheet", "project", "mail"]);
    assert_eq!(rows[0].get_str("path"), Some("/tmp/Notes.docx"));
    assert_eq!(rows[1].get("path"), Some(&Json::Null));
    assert_eq!(rows[1].get("dirty").and_then(Json::as_bool), Some(true));
    assert_eq!(rows[1].get("active").and_then(Json::as_bool), Some(true));
    assert_eq!(rows[0].get("active").and_then(Json::as_bool), Some(false));
    assert_eq!(
        rows[3].get("placeholder").and_then(Json::as_bool),
        Some(true)
    );
    assert!(rows[0].get("placeholder").is_none());
    assert_eq!(tabs_list(&[], 0).get("active"), Some(&Json::Null));
}

#[test]
fn close_refuses_unsaved_changes_unless_discarded() {
    let mut tab = word("Notes.docx");
    assert_eq!(close_check(&tab, false), Ok(()));
    tab.dirty = true;
    assert_eq!(close_check(&tab, false), Err(CLOSE_DIRTY.into()));
    assert_eq!(close_check(&tab, true), Ok(()));
    // Under its own dialog it waits, discard or not.
    let d = crate::reopen_dialog(Path::new("/tmp/Notes.docx"), OpenMode::Normal);
    tab.dialogs.push(d);
    assert_eq!(
        close_check(&tab, true),
        Err(crate::close::CLOSE_DIALOG_FIRST.into())
    );
}

#[test]
fn save_needs_a_name_where_save_would_ask_for_one() {
    let dir = Scratch::new("save");
    let mut tab = word("Notes.docx");
    assert_eq!(save_check(&tab), Err(SAVE_NEEDS_NAME.into()), "never saved");
    let path = dir.0.join("Notes.docx");
    tab.path = Some(path.clone());
    assert_eq!(save_check(&tab), Ok(path.clone()));
    tab.access.read_only = true;
    assert_eq!(save_check(&tab), Err(SAVE_NEEDS_NAME.into()), "read-only");
    tab.access.read_only = false;
    tab.access.protected = true;
    assert_eq!(save_check(&tab), Err(tab.access.locked_status().into()));
    let mut help = word("Help");
    help.kind = Kind::Help;
    assert_eq!(save_check(&help), Err(NOTHING_TO_SAVE.into()));
}

#[test]
fn save_as_refuses_an_existing_file_unless_replaced() {
    let dir = Scratch::new("save-as");
    let mut tab = sheet("Book1.xlsx");
    let other = dir.0.join("Other.xlsx");
    std::fs::write(&other, b"x").unwrap();
    let e = save_as_check(&tab, &other.to_string_lossy(), false).unwrap_err();
    assert!(e.contains("exists") && e.contains("replace"), "{e}");
    assert_eq!(
        save_as_check(&tab, &other.to_string_lossy(), true),
        Ok(other.clone())
    );
    // A relative path needs the tab's folder.
    assert!(save_as_check(&tab, "Rel.xlsx", false).is_err());
    // The tab's own file is no other file.
    tab.path = Some(other.clone());
    assert_eq!(save_as_check(&tab, "Other.xlsx", false), Ok(other.clone()));
    let new = dir.0.join("New.xlsx");
    assert_eq!(save_as_check(&tab, "New.xlsx", false), Ok(new));
    // A Word document is not saved as a workbook.
    assert!(save_as_check(&word("Notes.docx"), &other.to_string_lossy(), true).is_err());
}

#[test]
fn kinds_are_named_as_tabs_list_names_them() {
    assert_eq!(kind_name(Kind::Docx), "word");
    assert_eq!(kind_name(Kind::Xlsx), "sheet");
    assert_eq!(kind_name(Kind::Look), "mail");
    assert_eq!(
        kind_name(Kind::Ext(crate::ext_kinds::ExtId::intern("fixture"))),
        "fixture"
    );
}

#[test]
fn agent_control_is_on_until_a_saved_session_turns_it_off() {
    use crate::control::saved_agent_control;
    let dir = Scratch::new("agent-setting");
    assert!(saved_agent_control(&dir.0), "no session yet");
    let path = session_path_in(&dir.0);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, br#"{"tabs":[],"active":0}"#).unwrap();
    assert!(
        saved_agent_control(&dir.0),
        "a session from before the setting"
    );
    std::fs::write(&path, br#"{"tabs":[],"active":0,"agent_control":false}"#).unwrap();
    assert!(!saved_agent_control(&dir.0));
    std::fs::write(&path, b"not json").unwrap();
    assert!(saved_agent_control(&dir.0), "an unreadable session");
    assert!(Session::default().agent_control);
}

/// A save or a close that keeps work waits while the person types: the
/// UI's would commit it for them.
#[test]
fn saves_and_closes_wait_for_what_the_person_is_typing() {
    // A workbook's cell entry, on a clean tab: refused, unless discarded.
    let mut book = sheet("Book1.xlsx");
    if let Surface::Sheet(v) = &mut book.surface {
        v.editing = Some("half".into());
        v.edit_origin = Some((0, 4, 2));
    }
    let e = typing_check(&book).unwrap_err();
    assert_eq!(
        e,
        "a cell entry is open on Sheet1!C5: finish or cancel it first"
    );
    assert_eq!(close_check(&book, false), Err(e));
    assert_eq!(close_check(&book, true), Ok(()));
    // A Project cell.
    let mut plan = crate::project_tab_from_path(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../uiharness/fixtures/gantt-indent.xml"),
    );
    if let Surface::Project(v) = &mut plan.surface {
        v.col = crate::COL_NAME;
        v.open_cell(Some("Pending")).unwrap();
    }
    assert_eq!(typing_check(&plan), Err(PROJECT_CELL_OPEN.into()));
    // The header or footer.
    let mut doc = word("Notes.docx");
    assert_eq!(typing_check(&doc), Ok(()));
    doc.hf_edit = Some(HfEdit {
        editor: Editor::new(empty_doc()),
        part_name: "word/header1.xml".into(),
        is_header: true,
        section: 0,
        variant: docxcore::package::HeaderVariant::Default,
        show_text: true,
    });
    assert_eq!(typing_check(&doc), Err(crate::control_doc::HF_OPEN.into()));
}

/// The window waits for what the person has open on it: a window buffer,
/// or the Project prompt of the tab in front.
#[test]
fn the_window_is_busy_while_a_buffer_or_the_project_prompt_is_open() {
    let doc = word("Notes.docx");
    assert_eq!(window_busy_of(None, Some(&doc)), Ok(()));
    assert_eq!(window_busy_of(None, None), Ok(()));
    assert_eq!(
        window_busy_of(Some("a sheet is being renamed"), Some(&doc)),
        Err("a sheet is being renamed".into())
    );
    let mut plan = crate::project_tab_from_path(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../uiharness/fixtures/gantt-indent.xml"),
    );
    assert_eq!(window_busy_of(None, Some(&plan)), Ok(()));
    if let Surface::Project(v) = &mut plan.surface {
        v.open_prompt(crate::project::PromptKind::Find);
        assert!(v.prompt.is_some());
    }
    assert_eq!(
        window_busy_of(None, Some(&plan)),
        Err(PROJECT_PROMPT_OPEN.into())
    );
}

/// Every verb that switches, opens, creates, closes or saves a tab waits
/// for the window (`open` among them, which the harness keeps for itself,
/// so only this reaches it); the reads and the window's activation do not.
#[test]
fn the_tab_verbs_are_the_ones_that_wait_for_the_window() {
    for verb in ["tab.activate", "open", "new", "close", "save", "save-as"] {
        assert!(verb_waits_for_window(verb), "{verb}");
    }
    for verb in ["tabs.list", "app-info", "window.activate", "doc.read"] {
        assert!(!verb_waits_for_window(verb), "{verb}");
    }
}

/// `read_only` opens a workbook read-only, and only a workbook: any other
/// file would open writable, which a save would write over.
#[test]
fn read_only_is_for_workbooks_and_the_row_says_it() {
    let at = |name: &str| PathBuf::from("/tmp").join(name);
    assert_eq!(
        open_mode_for(&at("Book.xlsx"), true),
        Ok(OpenMode::ReadOnly)
    );
    assert_eq!(open_mode_for(&at("Book.xlsx"), false), Ok(OpenMode::Normal));
    for name in ["Notes.docx", "Notes.md", "Plan.xml", "Paper.pdf"] {
        assert_eq!(
            open_mode_for(&at(name), true),
            Err(READ_ONLY_WORKBOOKS.into()),
            "{name}"
        );
        assert_eq!(open_mode_for(&at(name), false), Ok(OpenMode::Normal));
    }
    let mut tabs = vec![sheet("Book1.xlsx")];
    let row = |tabs: &[DocTab]| tab_row(tabs, 0, 0).get("read_only").and_then(Json::as_bool);
    assert_eq!(row(&tabs), Some(false));
    tabs[0].access.read_only = true;
    assert_eq!(row(&tabs), Some(true));
}

/// A close that keeps work waits for a Word comment being written; Don't
/// Save (`discard`) does not.
#[test]
fn a_close_waits_for_a_comment_being_written() {
    let mut tab = word("Notes.docx");
    tab.comment_draft = Some(CommentDraft {
        text: "Half".into(),
        caret: 4,
        sel: false,
        len: 4,
    });
    assert_eq!(
        close_check(&tab, false),
        Err(crate::control_doc::COMMENT_OPEN.into())
    );
    assert_eq!(close_check(&tab, true), Ok(()));
}

/// A workbook with a VB project, as an .xlsm holds it.
fn vba_sheet(title: &str) -> DocTab {
    let mut pkg = gridcore::xlsx::new_xlsx();
    let rels = String::from_utf8_lossy(pkg.part("xl/_rels/workbook.xml.rels").unwrap()).replace(
        "</Relationships>",
        r#"<Relationship Id="rId99" Type="http://schemas.microsoft.com/office/2006/relationships/vbaProject" Target="vbaProject.bin"/></Relationships>"#,
    );
    pkg.set_part("xl/_rels/workbook.xml.rels", rels.into_bytes());
    pkg.set_part("xl/vbaProject.bin", b"VBA".to_vec());
    let pkg = gridcore::xlsx::load_xlsx(&gridcore::xlsx::save_xlsx_as(
        &pkg,
        gridcore::xlsx::SpreadsheetKind::MacroWorkbook,
    ))
    .unwrap();
    assert_eq!(pkg.macro_features(), ["VB project"]);
    let mut tab = sheet(title);
    if let Surface::Sheet(v) = &mut tab.surface {
        v.pkg = pkg;
    }
    tab
}

/// Saving a macro workbook as a macro-free type asks first in the UI: an
/// agent's save is refused in the question's words and writes nothing,
/// unless `drop_macros`, which writes it and drops the VB project.
#[test]
fn a_save_that_would_drop_macros_needs_drop_macros() {
    let dir = Scratch::new("macros");
    let mut tab = vba_sheet("Book1.xlsm");
    let free = dir.0.join("Free.xlsx");
    let e = macro_check(&tab, &free, false).unwrap_err();
    assert!(
        e.starts_with(
            "The following features cannot be saved in macro-free workbooks: VB project."
        ) && e.ends_with("Pass drop_macros: true to save without them."),
        "{e}"
    );
    assert!(!free.exists());
    // A macro type keeps them, and needs nothing.
    assert_eq!(macro_check(&tab, &dir.0.join("Kept.xlsm"), false), Ok(()));
    // With drop_macros: written, and the VB project gone from the tab.
    assert_eq!(macro_check(&tab, &free, true), Ok(()));
    write_workbook(&mut tab, &free, true).unwrap();
    assert!(free.exists());
    let Surface::Sheet(v) = &tab.surface else {
        unreachable!()
    };
    assert!(!v.pkg.has_vba_project());
    assert_eq!(
        macro_check(&tab, &free, false),
        Ok(()),
        "nothing left to lose"
    );
}
