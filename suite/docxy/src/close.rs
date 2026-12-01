//! Single-tab close always asks about dirty work: removing a tab also removes
//! it from hot-exit recovery. `ask_on_close` only governs closing the window.
//!
//! The question is an in-app dialog on the tab's own [`DialogStack`] (#629),
//! never a native box: Word's "Save your changes to this file?" with a File
//! name, a location and More options... for a document, and the plain "Save
//! changes to … before closing?" for a workbook or a Project. Its presses
//! come through [`Docxy::close_prompt_click`].
use super::*;
use crate::dialog::DialogId;
use crate::dialog::catalog;
use crate::dialog::{Button, ButtonRole, Control, ControlKind, Dialog, DialogOwner, Value};
use ctlcore::json::Json;
use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CloseAnswer {
    Save,
    Discard,
    Cancel,
}

#[derive(Debug, PartialEq, Eq)]
enum CloseStep {
    /// Clean: remove it.
    Remove,
    /// Dirty, with no answer yet: open the close prompt.
    Ask,
    /// Dirty, answered Don't Save: remove it, keeping a draft if it qualifies.
    Discard,
    Save,
    Keep,
    Refuse(String),
}

impl CloseStep {
    /// Whether the tab goes away without saving. Neither kind of removal
    /// activates the tab first, so the previous active tab is kept.
    fn removes(&self) -> bool {
        matches!(self, Self::Remove | Self::Discard)
    }
}

/// Whether closing a tab keeps its last AutoRecover copy as a draft (#613):
/// a workbook `discarded` with Don't Save, with AutoRecover on (`minutes`)
/// and "Keep the last AutoRecovered version" on (`keep`), and a hot-exit
/// write while it was unsaved (`last_hot`). A window close comes here only
/// for a tab answered Don't Save in its per-document questions (#630); a
/// silent one keeps every tab as a tab (hot exit).
fn should_keep_draft(
    kind: Kind,
    minutes: u32,
    keep: bool,
    discarded: bool,
    last_hot: Option<&std::path::Path>,
) -> bool {
    discarded && kind == Kind::Xlsx && minutes > 0 && keep && last_hot.is_some()
}

/// Keep `tab`'s draft under `root` when [`should_keep_draft`] says so, the
/// tab `discarded` (a Don't Save close, or Document Recovery's original,
/// #1225): `None` when it does not, else where the draft went or why it was
/// not kept.
pub(crate) fn keep_closed_draft(
    root: &std::path::Path,
    tab: &DocTab,
    discarded: bool,
    minutes: u32,
    keep: bool,
    now: std::time::SystemTime,
) -> Option<Result<PathBuf, String>> {
    let last_hot = tab.last_hot.borrow();
    let sidecar = last_hot.as_deref();
    if !should_keep_draft(tab.kind, minutes, keep, discarded, sidecar) {
        return None;
    }
    sidecar.map(|s| recover::keep_draft(root, &tab.title, s, now))
}

/// Where a draft that could not be kept is reported. The tab is already
/// gone, so the status line of whichever tab is left; with none left, a
/// warning, except under the harness (no native modal there), whose
/// `close-tab` reply carries it.
#[derive(Debug, PartialEq, Eq)]
enum DraftErrorTo {
    Status,
    Dialog,
    Reply,
}

fn draft_error_to(tabs_left: bool, harness: bool) -> DraftErrorTo {
    match (tabs_left, harness) {
        (true, _) => DraftErrorTo::Status,
        (false, false) => DraftErrorTo::Dialog,
        (false, true) => DraftErrorTo::Reply,
    }
}

fn commit_pending_for_close(tab: &mut DocTab) -> Result<(), String> {
    if !commit_project_cell(tab) {
        // Keep the exact error: Project clears it on correction by comparing
        // the status with the cell editor's last_error.
        return Err(tab.status.to_string());
    }
    // An unfinished sheet formula (`=SUM(A1`) refuses too, as an invalid
    // Project buffer does: closing would drop what was typed.
    commit_changed_cell(tab)?;
    exit_hf_tab(tab);
    crate::pdf_view::host::commit_pdf_tab(tab);
    Ok(())
}

/// Window close and harness `quit`: fold every tab's pending edit into what
/// hot-exit persists. Best-effort, never refuses: an invalid Project buffer,
/// like a sheet cell editor holding an entry the sheet refuses (an unfinished
/// formula such as `=SUM(A1`), stays uncommitted and the last committed model
/// is persisted. Header/footer
/// is flushed rather than exited, so a cancelled window close keeps the user in
/// header/footer mode.
pub(crate) fn commit_pending_for_exit(tabs: &mut [DocTab]) {
    for tab in tabs {
        flush_level_pass(tab);
        let _ = commit_project_cell(tab);
        let _ = commit_changed_cell(tab);
        flush_hf_tab(tab);
        crate::pdf_view::host::commit_pdf_tab(tab);
    }
}

/// What the sheet-rename bar's Enter commits: rename the sheet and retarget
/// the charts this session authored, which the workbook-side ref rewrite
/// (`rename_sheet`) cannot see. `false` — nothing changed — when the tab
/// takes no edits, isn't a workbook, or the name was declined: already taken,
/// or one Excel refuses (`gridcore::sheet::sheet_name_error`, whose reason the
/// rename bar's Enter shows on the status line).
pub(crate) fn commit_rename_buffer(tab: &mut DocTab, idx: usize, buf: &str) -> bool {
    if tab.access.locked() {
        return false;
    }
    let Surface::Sheet(v) = &mut tab.surface else {
        return false;
    };
    if !v.rename_sheet(idx, buf) {
        return false;
    }
    tab.dirty = true;
    true
}

/// The exit path's rename commit ([`commit_rename_buffer`] minus one quirk).
/// The rename bar seeds its buffer with the sheet's current name, so a merely
/// OPEN bar holds an unchanged buffer — and `rename_sheet` takes a same-name
/// rename (its taken-name check looks at the OTHER sheets, and it trims), so
/// a sheet loaded as "Data " would be renamed to "Data", rewriting formulas
/// and dirtying the tab for nothing. The skip therefore compares both sides
/// trimmed — `rename_sheet`'s own semantics; a case-only rename still
/// commits, its trims differ. Enter's path keeps the quirk, Must-not-change.
pub(crate) fn commit_rename_buffer_for_exit(tab: &mut DocTab, idx: usize, buf: &str) -> bool {
    let unchanged = match &tab.surface {
        Surface::Sheet(v) => v
            .pkg
            .workbook
            .sheets
            .get(idx)
            .is_some_and(|s| s.name.trim() == buf.trim()),
        _ => true,
    };
    if unchanged {
        return false;
    }
    commit_rename_buffer(tab, idx, buf)
}

/// What the cell-comment bar's Enter commits: the buffer onto `cell` — the
/// cell the bar opened on, not the live selection — an empty one deleting
/// the comment there. `false` — nothing changed — when the tab takes no
/// edits or isn't a workbook; a damaged sheet's refusal says so on the tab's
/// status.
pub(crate) fn commit_comment_buffer(
    tab: &mut DocTab,
    cell: (usize, u32, u32),
    author: &str,
    text: &str,
) -> bool {
    if tab.access.locked() {
        return false;
    }
    let Surface::Sheet(v) = &mut tab.surface else {
        return false;
    };
    // The view takes the undo step itself: the whole package.
    if !v.comment_cell_at(cell, author, text) {
        tab.status = DAMAGED_SHEET_STATUS.into();
        return false;
    }
    tab.dirty = true;
    true
}

/// The comment bar's leave commit (`Docxy::sheet_comment_bar_leave`: a cell
/// press or click, a right-click, a Name Box click, Go To / Go To Special
/// as the dialog opens, Previous/Next Comment, a row/column
/// insert/delete, or the exit path). A CHANGED buffer commits to the bar's
/// cell — the one the bar opened on, as Enter, Save and the bar's own label
/// target it — whatever the selection did meanwhile. `seed` — the raw text
/// the bar opened with — serves only the skip decision, so an untouched bar
/// never deletes or copies after a click moved the selection: the commit is
/// skipped when the buffer equals the seed (raw compare — a file-loaded note
/// keeps its whitespace, so a note "note\n" seeds "note\n" and a bar opened
/// to read it must not rewrite it as "note"), or the commit could not change
/// the TARGET cell: the note on it already trims to the buffer (committing
/// would only restamp its author), or it has no note and the buffer is empty
/// (the delete that isn't). Enter's own path is [`commit_comment_buffer`].
pub(crate) fn commit_comment_buffer_for_exit(
    tab: &mut DocTab,
    cell: (usize, u32, u32),
    seed: &str,
    author: &str,
    text: &str,
) -> bool {
    let noop = match &tab.surface {
        Surface::Sheet(v) => {
            let trimmed = text.trim();
            text == seed
                || match v
                    .pkg
                    .comments()
                    .iter()
                    .find(|cm| cm.sheet == cell.0 && cm.row == cell.1 && cm.col == cell.2)
                {
                    Some(cm) => cm.text.trim() == trimmed,
                    None => trimmed.is_empty(),
                }
        }
        _ => true,
    };
    if noop {
        return false;
    }
    commit_comment_buffer(tab, cell, author, text)
}

/// Commit a sheet's open cell editor unless it was seeded from a cell and left
/// unchanged. `commit_edit` also skips that case, but taking the buffer here
/// would close the editor; cancelled close or Save As must leave it open.
/// `Err` (the reason, also put in the tab's status) when the sheet refused the
/// entry — an unfinished formula, one over the cell limit, or one that breaks
/// its cell's data-validation rule, whatever the rule's alert style (no alert
/// is shown here, so Save and close never let a rule-breaking entry in behind
/// the user's back) — and the editor stays open with the text.
fn commit_changed_cell(tab: &mut DocTab) -> Result<(), String> {
    if let Surface::Sheet(v) = &mut tab.surface
        && v.editing.is_some()
        && !v.edit_untouched()
    {
        let changed = v.commit_edit();
        if v.editing.is_some() {
            // The alert a rule-breaking entry would raise is not shown from
            // here; nothing is left waiting on it.
            v.dv_pending = None;
            let message = v
                .entry_error
                .take()
                .unwrap_or_else(|| "the cell entry could not be committed".into());
            tab.status = message.clone().into();
            return Err(message);
        }
        tab.dirty |= changed;
        if changed {
            // A cell entry is an edit outside any document's undo history:
            // a document's Repeat record is stale after it (#618).
            crate::bump_edit_generation();
            v.anchor = v.sel;
            v.clear_areas();
            // A circle the entry made is warned about after Save's own
            // status (#759).
            tab.note_new_circles();
        }
    }
    Ok(())
}

/// Apply the cell-editor part of Save before choosing a target and writing.
/// Keep this path shared with close so Save cannot reparse an untouched editor.
/// `Err` when the editor holds an entry the sheet refuses: Save must not write
/// (or mark clean) a workbook without what is being typed.
pub(crate) fn prepare_sheet_save(tab: &mut DocTab) -> Result<(), String> {
    commit_changed_cell(tab)
}

/// The PDF tab a window close or Quit stops for (#2255): when the close
/// would not ask (`asked` false, "ask before closing" off), the first PDF
/// tab with values hot exit cannot keep. A close that asks asks about it
/// with the rest.
pub(crate) fn pdf_stops_close(asked: bool, tabs: &[DocTab]) -> Option<usize> {
    if asked {
        None
    } else {
        crate::pdf_view::host::unsaved_pdf(tabs)
    }
}

/// What closing `tab` does: `answer` is how a dirty tab was answered, or
/// `None` when it has not been asked yet.
fn close_step(tab: &mut DocTab, answer: Option<CloseAnswer>) -> CloseStep {
    if let Err(message) = commit_pending_for_close(tab) {
        return CloseStep::Refuse(message);
    }
    if !tab.dirty {
        return CloseStep::Remove;
    }
    match answer {
        Some(CloseAnswer::Save) => CloseStep::Save,
        Some(CloseAnswer::Discard) => CloseStep::Discard,
        Some(CloseAnswer::Cancel) => CloseStep::Keep,
        None => CloseStep::Ask,
    }
}

/// Whether a close prompt for `tab` would go unseen: under a dialog of its
/// own, or under the app's (Document Recovery, #1225), which is shown over
/// every tab's. Either is closed first, so the close or quit stops there.
pub(crate) fn prompt_hidden(tab: &DocTab, app_dialogs: &crate::dialog::DialogStack) -> bool {
    tab.dialogs.is_open() || app_dialogs.is_open()
}

/// What a tab with a dialog open says when it is asked to close: the
/// dialog is staged work of its own, so it is closed first.
pub(crate) const CLOSE_DIALOG_FIRST: &str = "Close the open dialog first";

/// What More options... says under the harness, which cannot open a native
/// Save As dialog.
const MORE_OPTIONS_HARNESS: &str =
    "a harness instance cannot open the Save As dialog; use the File name and location";

/// Word's close prompt's title.
pub(crate) const SAVE_PROMPT_TITLE: &str = "Save your changes to this file?";

/// How a window close asks about unsaved tabs (#587).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloseAsk {
    /// The window's X / Alt+F4: ask only when "ask before closing" is on.
    Setting,
    /// A harness instance's own close: never ask; its quit must end the run.
    HarnessQuit,
    /// A window of a multi-window run: ask whenever something is unsaved,
    /// whatever the setting says. Hot-exit only covers a QUIT; a closed
    /// secondary window is not restored, so silently dropping its unsaved
    /// work is data loss.
    Force,
}

/// Whether a window close of this kind asks about unsaved tabs.
pub(crate) fn asks(ask: CloseAsk, ask_on_close: bool) -> bool {
    match ask {
        CloseAsk::Setting => ask_on_close,
        CloseAsk::HarnessQuit => false,
        CloseAsk::Force => true,
    }
}

/// Whether the app's Quit (⌘Q, #1071) asks about a window's unsaved tabs:
/// as the last window's X does, in every window, so a quit with "ask
/// before closing" off is the silent hot exit however many windows are
/// open. Never in a harness, whose own close never asks.
pub(crate) fn quit_asks(ask_on_close: bool, harness: bool) -> bool {
    ask_on_close && !harness
}

/// A window's agreement to the app's Quit (#1071), recorded while the quit
/// still asks the other windows. Nothing is applied yet: the answers take
/// effect only once every window has agreed ([`Docxy::apply_quit`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct QuitAgreed {
    /// The window's tabs when it agreed.
    tabs: Vec<TabId>,
    /// The tabs answered Don't Save, by index, each with its content's
    /// [`tab_stamp`] when it was answered.
    discards: Vec<(usize, Option<u64>)>,
    /// Whether the quit asks this window ([`quit_asks`]): then every unsaved
    /// tab must have been answered, whether or not a question was shown.
    asked: bool,
}

impl QuitAgreed {
    pub(crate) fn new(tabs: Vec<TabId>, discards: Vec<(usize, Option<u64>)>, asked: bool) -> Self {
        QuitAgreed {
            tabs,
            discards,
            asked,
        }
    }

    /// The tabs answered Don't Save, by index.
    fn discarded(&self) -> Vec<usize> {
        self.discards.iter().map(|&(i, _)| i).collect()
    }

    /// Whether the agreement still stands for a window whose tabs are now
    /// `tabs`, unsaved as `dirty` says, tab `i`'s content stamped
    /// `stamp(i)`. A tab that came, went or moved voids it (the answers
    /// name tabs by index). In a window the quit asks, so does an unsaved
    /// tab nobody answered Don't Save (edited after its Save, or after the
    /// window agreed with nothing unsaved), and a tab answered Don't Save
    /// that was edited after the answer: its new work was never asked
    /// about. A window the quit does not ask keeps its agreement: its edits
    /// are written when the quit goes ahead.
    pub(crate) fn holds(
        &self,
        tabs: &[TabId],
        dirty: &[bool],
        stamp: impl Fn(usize) -> Option<u64>,
    ) -> bool {
        self.tabs == tabs
            && (!self.asked
                || (dirty
                    .iter()
                    .enumerate()
                    .all(|(i, d)| !d || self.discards.iter().any(|&(j, _)| j == i))
                    && self.discards.iter().all(|&(i, s)| stamp(i) == s)))
    }
}

/// A stamp of tab `t`'s content, to tell whether it changed: a hash of
/// what hot exit writes for it ([`hot_bytes`]), so of everything a save
/// keeps (for a document its body, headers and footers once flushed,
/// comments and their resolved state, and Track Changes). The writers
/// read no clock, so it changes only with the content. `None` for a tab
/// with no content of its own (a placeholder, a conversion not done yet),
/// which nothing can edit.
pub(crate) fn tab_stamp(t: &DocTab) -> Option<u64> {
    use std::hash::Hasher as _;
    let (_, bytes) = hot_bytes(t)?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    h.write(&bytes);
    Some(h.finish())
}

/// How a window's close asks, with `windows` open (#587): a non-last
/// window always asks, a harness's own close never does, and otherwise
/// the setting decides. The app's Quit asks [`quit_asks`] instead.
pub(crate) fn close_ask(windows: usize, harness: bool) -> CloseAsk {
    if windows > 1 {
        CloseAsk::Force
    } else if harness {
        CloseAsk::HarnessQuit
    } else {
        CloseAsk::Setting
    }
}

/// Whether the tab's Save writes its own file, as it is (not Save As): what
/// an unchanged File name and location mean in the close prompt.
fn saves_in_place(tab: &DocTab) -> bool {
    tab.path.is_some() && !tab.access.save_needs_dialog() && !tab.import.binary_source
}

/// The close prompt's File name, its fixed extension and its locations for
/// a document tab.
#[derive(Debug, PartialEq, Eq)]
struct PromptName {
    stem: String,
    /// The tab's own save extension (`.md`, `.html`, …) when it saves in
    /// place, else `.docx`: a new name keeps it.
    ext: String,
    locations: Vec<PathBuf>,
}

/// [`PromptName`] for `tab`, offering `known` folders (Documents, Desktop)
/// after its own.
fn prompt_name(tab: &DocTab, known: &[PathBuf]) -> PromptName {
    let in_place = saves_in_place(tab);
    // A tab that saves in place keeps its own extension, whatever it is
    // (none at all included), so an unchanged name is its own file.
    let ext = match tab.path.as_deref().filter(|_| in_place) {
        Some(p) => p
            .extension()
            .map_or_else(String::new, |e| format!(".{}", e.to_string_lossy())),
        None => ".docx".into(),
    };
    let name = match tab.path.as_deref().filter(|_| in_place) {
        Some(path) => file_name(path),
        None => doc_save_as_name(tab),
    };
    let stem = name
        .strip_suffix(&ext)
        .or_else(|| {
            let lower = name.to_ascii_lowercase();
            lower
                .ends_with(&ext.to_ascii_lowercase())
                .then(|| &name[..name.len() - ext.len()])
        })
        .unwrap_or(&name)
        .to_string();
    // The tab's own folder first: its file's, or an imported document's
    // original's.
    let own_dir = doc_import::save_dir(tab)
        .map(Path::to_path_buf)
        .or_else(|| {
            tab.path
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
        })
        .map(|d| {
            if d.as_os_str().is_empty() {
                PathBuf::from(".")
            } else {
                d
            }
        });
    // A tab that saves as (read-only, repaired, converted) never proposes
    // its own file: Save would write over what was opened that way.
    let names_own = |stem: &str| {
        let own = tab.path.as_deref();
        own_dir
            .as_deref()
            .is_some_and(|dir| writes_own_file(own, Some(&dir.join(format!("{stem}{ext}")))))
    };
    let stem = if !in_place && names_own(&stem) {
        format!("{stem} (copy)")
    } else {
        stem
    };
    let mut locations: Vec<PathBuf> = Vec::new();
    for dir in own_dir.into_iter().chain(known.iter().cloned()) {
        if !locations.iter().any(|l| l == &dir) {
            locations.push(dir);
        }
    }
    if locations.is_empty() {
        locations.push(PathBuf::from("."));
    }
    PromptName {
        stem,
        ext,
        locations,
    }
}

/// The folders every close prompt offers after the tab's own. A harness
/// instance offers its sandbox instead, so a script never writes into the
/// user's own folders.
fn known_locations(harness: bool) -> Vec<PathBuf> {
    if harness {
        return vec![config_root()];
    }
    let known: Vec<PathBuf> = [dirs::document_dir(), dirs::desktop_dir()]
        .into_iter()
        .flatten()
        .collect();
    if known.is_empty() {
        dirs::home_dir().into_iter().collect()
    } else {
        known
    }
}

/// Where the close prompt's Save writes.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PromptSave {
    /// The tab's own file, as Save would.
    InPlace,
    /// A new file.
    To(PathBuf),
}

/// The characters Word refuses in a file name.
const BAD_NAME_CHARS: [char; 9] = ['\\', '/', ':', '*', '?', '"', '<', '>', '|'];

/// Where Save goes for the File name `stem` in `location`, with the fixed
/// extension `ext`: the tab's own file in place when that is what it names
/// and the tab saves in place (`in_place`), else that new file. The tab's
/// own file (`own`) when it does not save in place, an existing other file,
/// an empty name and one with characters a file name cannot hold are
/// refused.
fn prompt_target(
    stem: &str,
    ext: &str,
    location: &Path,
    own: Option<&Path>,
    in_place: bool,
) -> Result<PromptSave, String> {
    let mut stem = stem.trim();
    // A typed extension is the fixed one: `report.docx` is `report`.
    if stem.len() > ext.len()
        && stem
            .to_ascii_lowercase()
            .ends_with(&ext.to_ascii_lowercase())
    {
        stem = stem[..stem.len() - ext.len()].trim_end();
    }
    if stem.is_empty() {
        return Err("Type a file name to save the document".into());
    }
    if stem.contains(BAD_NAME_CHARS) || stem.chars().any(char::is_control) {
        return Err(
            "A file name can't contain any of these characters: \\ / : * ? \" < > |".into(),
        );
    }
    let target = location.join(format!("{stem}{ext}"));
    let own_file = own.is_some_and(|own| writes_own_file(Some(own), Some(&target)));
    if own_file && in_place {
        return Ok(PromptSave::InPlace);
    }
    if own_file {
        // Opened read-only, repaired or converted: Save is Save As, which
        // never writes over the tab's own file from here.
        return Err(format!(
            "{} was not opened for saving in place; choose another name, or use More options...",
            file_name(&target)
        ));
    }
    if target.exists() {
        return Err(format!(
            "{} already exists; choose another name, or use More options... to replace it",
            file_name(&target)
        ));
    }
    Ok(PromptSave::To(target))
}

/// Word's close prompt for a document tab.
fn doc_prompt(name: &PromptName, quit: bool) -> Dialog {
    let mut d = Dialog::message(
        catalog::SAVE_ON_CLOSE,
        SAVE_PROMPT_TITLE,
        String::new(),
        &[],
        DialogOwner::SaveOnClose { quit },
    );
    d.text = None;
    let mut location = Control::new(
        "location",
        "Choose a Location:",
        ControlKind::Dropdown,
        Value::Choice(Some(0)),
    );
    location.items = name
        .locations
        .iter()
        .map(|l| l.display().to_string())
        .collect();
    d.controls = vec![
        Control::new(
            "file-name",
            "File name:",
            ControlKind::Text,
            Value::Text(name.stem.clone()),
        ),
        Control::new(
            "extension",
            "",
            ControlKind::Label,
            Value::Text(name.ext.clone()),
        ),
        location,
    ];
    d.buttons = vec![
        Button {
            default: true,
            ..Button::new("Save", ButtonRole::Accept)
        },
        Button::new("Don't Save", ButtonRole::Accept),
        Button::new("Cancel", ButtonRole::Cancel),
        Button::new("More options...", ButtonRole::Apply),
    ];
    d.focus = Some(0);
    d.mark_opened();
    d
}

/// The close prompt for a workbook or a Project tab titled `title`: `id` is
/// the sheet's or the Project's catalogue entry, both `save-on-close`.
fn message_prompt(id: DialogId, title: &str, quit: bool) -> Dialog {
    Dialog::message(
        id,
        crate::brand::short(),
        format!("Save changes to {title} before closing?"),
        &[
            ("Save", ButtonRole::Accept),
            ("Don't Save", ButtonRole::Accept),
            ("Cancel", ButtonRole::Cancel),
        ],
        DialogOwner::SaveOnClose { quit },
    )
}

/// The close prompt for `tab`, offering `known` folders after its own.
fn close_prompt(tab: &DocTab, quit: bool, known: &[PathBuf]) -> Dialog {
    match &tab.surface {
        Surface::Doc(_) => doc_prompt(&prompt_name(tab, known), quit),
        Surface::Project(_) => message_prompt(catalog::PROJECT_SAVE_ON_CLOSE, &tab.title, quit),
        // A PDF's filled-in values are saved into it, in place (#2255).
        Surface::Pdf(_) => message_prompt(catalog::PDF_SAVE_ON_CLOSE, &tab.title, quit),
        _ => message_prompt(catalog::SHEET_SAVE_ON_CLOSE, &tab.title, quit),
    }
}

/// Where the open document close prompt `d` saves `tab`.
fn prompt_dialog_target(tab: &DocTab, d: &Dialog) -> Result<PromptSave, String> {
    let stem = crate::page_setup::text_of(d, "file-name");
    let ext = crate::page_setup::text_of(d, "extension");
    let location = crate::page_setup::text_of(d, "location");
    prompt_target(
        &stem,
        &ext,
        Path::new(&location),
        tab.path.as_deref(),
        saves_in_place(tab),
    )
}

/// The first tab whose kind `matches` with a dialog open over it, which
/// its close would refuse (#2328: turning its extension off asks it first).
pub(crate) fn first_under_dialog(tabs: &[DocTab], matches: &dyn Fn(Kind) -> bool) -> Option<usize> {
    tabs.iter()
        .position(|t| matches(t.kind) && t.dialogs.is_open())
}

pub(crate) fn remove_tab(tabs: &mut Vec<DocTab>, active: &mut usize, i: usize) -> DocTab {
    let removed = tabs.remove(i);
    if *active >= tabs.len() {
        *active = tabs.len().saturating_sub(1);
    } else if i < *active {
        *active -= 1;
    }
    removed
}

impl Docxy {
    /// File > Close: the active tab closes, File with it. An extension tab
    /// is asked first ([`ext::TabSurface::may_close`], #2260).
    pub(super) fn backstage_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.backstage_close_asking(true, window, cx);
    }

    fn backstage_close_asking(&mut self, ask: bool, window: &mut Window, cx: &mut Context<Self>) {
        // Leaving File applies a typed Info property first (#1364).
        self.info_edit_apply_now();
        // No tab to close: the Start screen stays (#806).
        if self.tabs.is_empty() {
            return;
        }
        self.backstage = false;
        self.close_tab_asking(self.active, None, ask, window, cx);
    }

    /// `ext::CloseTab` (#1923): the active tab closes as through its close
    /// button, File with it, when it is an extension's; on any other tab
    /// nothing happens. Only the active tab's view (or its File page) is
    /// drawn, so the dispatcher is the active tab. The extension has
    /// decided already, so it is not asked whether it may close (#2260).
    pub(super) fn close_ext_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(
            self.tabs.get(self.active).map(|t| &t.surface),
            Some(Surface::Ext(_))
        ) {
            return;
        }
        self.backstage_close_asking(false, window, cx);
    }

    /// Whether tab `i` may close: an extension tab's own answer
    /// ([`ext::TabSurface::may_close`], #2260); every other tab may.
    fn ext_may_close(&self, i: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match self.tabs.get(i).map(|t| &t.surface) {
            Some(Surface::Ext(e)) => e.may_close(window, cx),
            _ => true,
        }
    }

    /// Asks tab `i` whether it may close ([`Self::ext_may_close`]); on a
    /// refusal it comes to the front ([`Self::ext_close_refused`]). Whether
    /// it may.
    fn ext_ask(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let before = window.focused(cx);
        if self.ext_may_close(i, window, cx) {
            return true;
        }
        // A focus the extension moved while asked (to its question), and
        // only that: one held before may be another tab's.
        let moved = window.focused(cx).filter(|f| before.as_ref() != Some(f));
        self.ext_close_refused(i, moved, window, cx);
        false
    }

    /// Asks every extension tab in tab order whether it may close, before a
    /// window close or the app's Quit (#2260); at the first refusal, that
    /// tab comes to the front ([`Self::ext_close_refused`]) and the rest are
    /// not asked. Whether one refused.
    fn ext_refusal(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        (0..self.tabs.len()).any(|i| !self.ext_ask(i, window, cx))
    }

    /// Asks each tab whose kind `matches` whether it may close, in tab
    /// order, before an extension is switched off (#2328). A tab with a
    /// dialog open over it refuses, as its own close would: it comes to the
    /// front with its dialog ([`Self::refuse_close_under_dialog`], File left
    /// so it shows). At the first refusal that tab comes to the front
    /// ([`Self::ext_close_refused`]) and the rest are not asked. Whether
    /// every one agreed.
    pub(crate) fn ext_tabs_may_close(
        &mut self,
        matches: &dyn Fn(Kind) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(i) = first_under_dialog(&self.tabs, matches) {
            if self.backstage {
                self.info_edit_apply_now();
                self.backstage = false;
            }
            self.refuse_close_under_dialog(i, window, cx);
            cx.notify();
            return false;
        }
        (0..self.tabs.len())
            .filter(|&i| matches(self.tabs[i].kind))
            .collect::<Vec<_>>()
            .into_iter()
            .all(|i| self.ext_ask(i, window, cx))
    }

    /// Closes every tab whose kind `matches` (#2328), last first, as the
    /// single-tab close does, without asking them again: the extension is
    /// being switched off and each one agreed
    /// ([`Self::ext_tabs_may_close`]). Whether none is left: a close
    /// refused all the same keeps its tab, and the extension stays on.
    pub(crate) fn close_ext_tabs(
        &mut self,
        matches: &dyn Fn(Kind) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        for i in (0..self.tabs.len()).rev() {
            if matches(self.tabs[i].kind) {
                self.close_tab_asking(i, None, false, window, cx);
            }
        }
        cx.notify();
        !self.tabs.iter().any(|t| matches(t.kind))
    }

    /// A window close or Quit that would not ask (`asked` false) and a PDF
    /// tab with filled-in values not saved (#2255), which hot exit cannot
    /// keep: `true` (the window stays) when there is one, and its own close
    /// prompt opens; or, when a dialog is already up over it, the tab comes
    /// to the front to answer that first. `false` when the close asks
    /// anyway, or there is none ([`pdf_stops_close`]).
    pub(crate) fn pdf_refusal(
        &mut self,
        asked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(i) = pdf_stops_close(asked, &self.tabs) else {
            return false;
        };
        if self.tabs[i].dialogs.is_open() {
            self.refuse_close_under_dialog(i, window, cx);
            return true;
        }
        if self.active != i {
            self.select_tab(i, window, cx);
        }
        self.close_tab_asking(i, None, false, window, cx);
        true
    }

    /// Extension tab `i` refused its close (#2260): it stays, as the
    /// active tab, with nothing over its view so it can ask its question
    /// there. File goes (as File > Close leaves it: the Info edit applied),
    /// so do KeyTips and a ribbon menu, which would take the keys from the
    /// view (`focus_ext_surface`). Another tab is left as a leave does (a
    /// cell note or a sheet rename being typed is committed, not dropped)
    /// and switched from as a click on the chip does. The keys go to
    /// `moved`, the focus the extension moved to its question while asked:
    /// already in front, they are there and stay; from another tab, the
    /// switch focuses the suite, and they are given back right after it. No
    /// status line text: the extension asks.
    fn ext_close_refused(
        &mut self,
        i: usize,
        moved: Option<FocusHandle>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.backstage {
            self.info_edit_apply_now();
            self.backstage = false;
        }
        self.keytips = KeyTip::Off;
        self.close_menu();
        if i != self.active {
            self.sheet_comment_bar_leave();
            self.sheet_rename_commit(false, cx);
            self.select_tab(i, window, cx);
            // The switch focused the suite; the question gets the keys back
            // now, not on a later render: `focus_ext_surface` leaves a focus
            // that is not the suite's alone.
            if let Some(had) = moved {
                window.focus(&had, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn close_tab(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.close_tab_with(i, None, window, cx);
    }

    /// Fold the app's typed-but-uncommitted dialog buffers into the ACTIVE tab
    /// before a window close, a harness `quit` or the active tab's own close
    /// persists. The sheet cell editors, open header/footer and Project cells
    /// live on the tabs and are folded by [`commit_pending_for_exit`]; what
    /// remains lives on the app: the cell-comment bar, the sheet-rename bar
    /// and a Chart panel range field. All three commit, as their Enter would
    /// ([`ref_commit`] changes nothing on an invalid ref) — unless the buffer
    /// is the seed and untouched (a bar or field merely OPEN), in which case
    /// committing would dirty the tab, restamp a comment's author, or rebuild
    /// a chart for nothing; that skip is the rule `commit_changed_cell`
    /// already follows for the cell editor. The app's
    /// rule/format bars (conditional formatting, data validation, row height)
    /// and their range fields are NOT committed — a half-typed rule would
    /// apply formatting the user never confirmed — and drop as Esc would.
    ///
    /// The drops happen even when the close is later cancelled: at this point
    /// a window close cannot know whether its prompt will be answered or
    /// cancelled, and the user buffers above are committed rather than dropped
    /// for the same reason. A cancelled close therefore keeps the committed
    /// text (its bar gone), never a half-typed rule.
    pub(crate) fn commit_dialog_buffers_for_exit(&mut self, cx: &mut Context<Self>) {
        // The bar's exit commit is the same leave a cell click does.
        self.sheet_comment_bar_leave();
        // A typed Info property is not lost with the window (#1364).
        self.info_edit_apply(cx);
        if let Some(r) = self.sheet_rename.take() {
            if let Some(t) = self.tabs.get_mut(self.active) {
                commit_rename_buffer_for_exit(t, r.idx, &r.text);
            }
        }
        if let Some(f) = self.range_edit.take() {
            if !f.target.is_bar()
                && !self.active_locked()
                // Seeded and untouched, the rule the cell editor and the
                // comment bar follow: a merely focused field holds its seed
                // text, and committing that can rebuild a file-loaded chart's
                // cached data (`chart_apply_range` re-reads the cells),
                // marking it edited and regenerating — losing — its unmodeled
                // part on save.
                && self.ref_field_seed(f.target).is_none_or(|seed| seed != f.buf)
            {
                self.ref_commit(f.target, &f.buf, cx);
            }
            // What Esc does when the field goes: its last commit's message
            // must not stand under a field nobody is in — committed or
            // dropped, the field is gone either way.
            if matches!(&self.ref_msg, Some((t, _, _)) if *t == f.target) {
                self.ref_msg = None;
            }
        }
        // The rule/format bars and their buffers are deliberately dropped
        // (see above): everything `bar_close` clears, plus the row-height
        // bar's own buffer.
        self.bar_close();
        self.sheet_rowh_edit = None;
    }

    /// What the person has open on the window that a tab switch, open,
    /// close or save would commit, drop or hide, if anything: what
    /// [`Self::commit_dialog_buffers_for_exit`] folds, and the ribbon boxes
    /// `drop_grid_state` clears. The words a control verb that changes the
    /// tabs, or moves the cells and sheets they name, is refused with
    /// (#2327). Kept beside it so the two cannot drift: a buffer it learns
    /// to fold belongs here too.
    pub(crate) fn open_dialog_buffer(&self) -> Option<&'static str> {
        if self.sheet_comment_edit.is_some() {
            return Some(crate::control_doc::COMMENT_OPEN);
        }
        if self.info_edit.is_some() {
            return Some("a document property is being edited in File › Info: finish it first");
        }
        if self.sheet_rename.is_some() {
            return Some("a sheet is being renamed: finish or cancel it first");
        }
        if self.range_edit.is_some()
            || self.sheet_cf_edit.is_some()
            || self.bar_field.is_some()
            || self.bar_range.is_some()
            || self.sheet_rowh_edit.is_some()
        {
            return Some("a bar is open on the sheet: apply or cancel it first");
        }
        if self.name_box.is_some() || self.font_box.as_ref().is_some_and(|b| b.edited) {
            return Some("a box on the ribbon is being typed in: finish or cancel it first");
        }
        if self.native_dialogs > 0 {
            return Some(crate::native_dialog::NATIVE_DIALOG_OPEN);
        }
        None
    }

    /// Close tab `i`. A dirty tab with no `answer` (the harness's
    /// `close-tab` may give one) opens the close prompt on it, which answers
    /// later through [`Self::close_prompt_click`]. Returns why a Don't Save
    /// draft was not kept, if it was not (#613): the harness reports it,
    /// since with no tab left there is no status line to carry it. An
    /// extension tab is asked first, and a refusal keeps it (#2260).
    pub(super) fn close_tab_with(
        &mut self,
        i: usize,
        answer: Option<CloseAnswer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        self.close_tab_asking(i, answer, true, window, cx)
    }

    /// [`Self::close_tab_with`], asking an extension tab whether it may
    /// close only when `ask` (not for its own `ext::CloseTab`). Asked after
    /// the dialog check and before the close's commits, so a refusal drops
    /// nothing typed: it leaves File, KeyTips and a menu and brings the tab
    /// to the front ([`Self::ext_close_refused`]).
    fn close_tab_asking(
        &mut self,
        i: usize,
        answer: Option<CloseAnswer>,
        ask: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        if i >= self.tabs.len() {
            return None;
        }
        if self.tabs[i].dialogs.is_open() {
            self.refuse_close_under_dialog(i, window, cx);
            return None;
        }
        if ask && !self.ext_ask(i, window, cx) {
            return None;
        }
        self.flush_project_passes(cx);
        self.project_prompt_cancel();
        let previous_active = self.active;
        let harness = self.harness;
        if i == self.active {
            // The dialog buffers act on the active tab; committing them is
            // what the closed tab's own prompt must see as dirty.
            self.commit_dialog_buffers_for_exit(cx);
        }
        let step = close_step(&mut self.tabs[i], answer);
        if !step.removes() && self.active != i {
            self.active = i;
            self.drop_grid_state();
        }
        // Kept before removal: a later persist deletes the sidecar once
        // no session on disk names it (#1224).
        let mut draft_error = None;
        if let Some(kept) = keep_closed_draft(
            &config_root(),
            &self.tabs[i],
            step == CloseStep::Discard,
            self.autorecover_minutes,
            self.keep_drafts,
            std::time::SystemTime::now(),
        ) {
            match kept {
                Ok(_) => {
                    self.refresh_drafts(cx);
                }
                // Never blocks the close: the user chose to discard.
                Err(e) => draft_error = Some(e),
            }
        }
        let remove = match step {
            CloseStep::Remove | CloseStep::Discard => true,
            CloseStep::Keep => false,
            CloseStep::Ask => {
                let prompt = close_prompt(&self.tabs[i], false, &known_locations(harness));
                self.tabs[i].dialogs.push(prompt);
                false
            }
            CloseStep::Refuse(message) => {
                self.tabs[i].status = message.into();
                false
            }
            CloseStep::Save => {
                // Only a harness `close-tab save` reaches here with the tab
                // still dirty: the prompt's own Save saves first and closes
                // a clean tab (`close_prompt_save`). A harness never opens a
                // native dialog, so a document's save is over when this
                // returns (#2194); the prompt's Save is the one that waits
                // for it. A PDF's is not (#2255): its worker writes the file,
                // and the tab closes from the save's `after` once it is clean.
                debug_assert!(self.harness, "a close's Save outside a harness");
                let after: crate::AfterSave = if self.tabs[i].kind == Kind::Pdf {
                    Box::new(move |this, window, cx| {
                        if this
                            .tabs
                            .get(i)
                            .is_some_and(|t| t.kind == Kind::Pdf && !t.dirty)
                        {
                            this.close_tab_with(i, None, window, cx);
                        }
                    })
                } else {
                    crate::no_after()
                };
                self.save_active_then(after, window, cx);
                !self.tabs[i].dirty
            }
        };
        if remove {
            // Saving temporarily activates the target. A successful close must
            // preserve the same previous tab as a clean close or Don't Save.
            // Before the removal shifts the indexes, so the status reset hits
            // the tab the highlighting mode started on (#623).
            self.cancel_pointer_modes();
            self.active = previous_active;
            let removed = remove_tab(&mut self.tabs, &mut self.active, i);
            // The tab left in front: a pending one opens or tries again
            // (#633, #2245).
            if let Some(t) = self.tabs.get_mut(self.active) {
                crate::activate_pending(t);
            }
            // Its pictures leave gpui's asset cache (#1639).
            self.release_pictures(Some(&removed), window, cx);
            // The Info page's result is keyed by tab index (#627).
            self.bs_info_status = None;
            self.drop_grid_state();
        }
        if let Some(e) = &draft_error {
            match draft_error_to(!self.tabs.is_empty(), harness) {
                DraftErrorTo::Status => self.set_status(e.clone()),
                DraftErrorTo::Dialog => {
                    // The tab is gone: the message only informs.
                    let dialog = rfd::MessageDialog::new()
                        .set_title(crate::brand::short())
                        .set_level(rfd::MessageLevel::Warning)
                        .set_description(e)
                        .set_buttons(rfd::MessageButtons::Ok);
                    self.native_dialog(dialog, |d| d.show(), |_, _, _, _| {}, window, cx);
                }
                DraftErrorTo::Reply => {}
            }
        }
        self.persist(cx);
        self.refocus(window, cx);
        draft_error
    }

    /// A tab with a dialog open does not close: it comes to the front with
    /// its dialog, and says so.
    fn refuse_close_under_dialog(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.active != i {
            self.active = i;
            self.drop_grid_state();
        }
        self.tabs[i].status = CLOSE_DIALOG_FIRST.into();
        self.refocus(window, cx);
    }

    /// A press of `button` on the active tab's close prompt; `None` when
    /// the dialog on top is not one. Save saves (in place, or to the File
    /// name in the location) and then closes; a save that fails leaves the
    /// prompt open with the reason. Don't Save closes without saving,
    /// Cancel keeps the tab, and More options... asks for a file with Save
    /// As and saves there.
    pub(crate) fn close_prompt_click(
        &mut self,
        button: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Result<(), String>> {
        let i = self.active;
        let top = self.tabs.get(i)?.dialogs.top()?;
        let DialogOwner::SaveOnClose { quit } = top.owner else {
            return None;
        };
        let Some(pressed) = top
            .buttons
            .iter()
            .find(|b| b.label.eq_ignore_ascii_case(button) && b.enabled)
            .map(|b| b.label.clone())
        else {
            let labels: Vec<&str> = top.buttons.iter().map(|b| b.label.as_str()).collect();
            return Some(Err(format!(
                "no button '{button}'; buttons: {}",
                labels.join(", ")
            )));
        };
        let done = match pressed.as_str() {
            "Cancel" => {
                self.tabs[i].dialogs.pop();
                self.close_prompt_answered(i, CloseAnswer::Cancel, quit, window, cx);
                Ok(())
            }
            "Don't Save" => {
                self.tabs[i].dialogs.pop();
                self.close_prompt_answered(i, CloseAnswer::Discard, quit, window, cx);
                Ok(())
            }
            "Save" => {
                let target = match &self.tabs[i].surface {
                    Surface::Doc(_) => prompt_dialog_target(&self.tabs[i], top),
                    _ => Ok(PromptSave::InPlace),
                };
                target.and_then(|t| self.close_prompt_save(i, t, quit, window, cx))
            }
            _ if self.harness => Err(MORE_OPTIONS_HARNESS.into()),
            _ => {
                // Like the prompt's Save, the answer's save closes the tab;
                // on Windows that is after this returns (#2194).
                let result = Rc::new(Cell::new(None));
                let answer = result.clone();
                let id = self.active_tab_id();
                self.pick_doc_save_target(
                    None,
                    move |this, picked, window, cx| {
                        // Cancelled: back to the prompt.
                        if let Some(path) = picked
                            && this.active == i
                            && this.active_tab_is(&id)
                        {
                            let saved =
                                this.close_prompt_save(i, PromptSave::To(path), quit, window, cx);
                            answer.set(Some(saved));
                        }
                    },
                    window,
                    cx,
                );
                result.take().unwrap_or(Ok(()))
            }
        };
        cx.notify();
        Some(done)
    }

    /// The close prompt's Save on tab `i` (the active one): save to
    /// `target`, then close as answered. A save that does not leave the tab
    /// clean keeps the prompt open and says why.
    ///
    /// The close waits for the save to be over (#2194): it runs from the
    /// save's [`AfterSave`](crate::AfterSave), which on Windows comes after
    /// a Save As dialog is answered, after this returns. The result is the
    /// close's when it ran before this returns (always on Linux and macOS,
    /// and whenever no dialog asked), else `Ok(())`: still asking.
    fn close_prompt_save(
        &mut self,
        i: usize,
        target: PromptSave,
        quit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let result = Rc::new(Cell::new(None));
        let answer = result.clone();
        let after: crate::AfterSave = Box::new(move |this, window, cx| {
            answer.set(Some(this.close_prompt_saved(i, quit, window, cx)));
        });
        match target {
            PromptSave::InPlace => self.save_active_then(after, window, cx),
            PromptSave::To(path) => {
                let (_, after) = self.save_doc_then(Some(path), after, window, cx);
                self.run_after(after, window, cx);
            }
        }
        result.take().unwrap_or(Ok(()))
    }

    /// The close prompt's Save on tab `i` is over: close the tab as
    /// answered if it is clean, else keep the prompt open and say why.
    /// Nothing when the prompt is no longer on top of tab `i` (the window
    /// is disabled while a dialog is up, so this is defence).
    fn close_prompt_saved(
        &mut self,
        i: usize,
        quit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(tab) = self.tabs.get_mut(i) else {
            return Ok(());
        };
        if tab.dirty {
            return Err(tab.status.to_string());
        }
        let prompt = DialogOwner::SaveOnClose { quit };
        if tab.dialogs.top().is_none_or(|d| d.owner != prompt) {
            return Ok(());
        }
        tab.dialogs.pop();
        self.close_prompt_answered(i, CloseAnswer::Save, quit, window, cx);
        Ok(())
    }

    /// Tab `i`'s close prompt was answered (and closed). A tab's own close
    /// closes it as answered; a Save has already saved it, so it closes
    /// clean. While quitting (#630), Cancel stops the quit, and the other
    /// answers go on to the next unsaved tab.
    fn close_prompt_answered(
        &mut self,
        i: usize,
        answer: CloseAnswer,
        quit: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match (answer, quit) {
            (CloseAnswer::Cancel, false) => {}
            (CloseAnswer::Save | CloseAnswer::Discard, false) => {
                self.close_tab_with(i, Some(answer), window, cx);
            }
            (CloseAnswer::Cancel, true) => self.quit_cancelled(cx),
            (CloseAnswer::Save, true) => {
                // The quit's own Save may have named the tab anew.
                refresh_tab_id(&mut self.quit_tabs, &self.tabs, i);
                self.next_quit_prompt(window, cx);
            }
            (CloseAnswer::Discard, true) => {
                self.quit_discards.push(i);
                self.next_quit_prompt(window, cx);
            }
        }
    }

    /// The window's close (its X, Alt+F4, the harness `close-window`): fold
    /// every pending edit into the session and persist it. With `ask`
    /// resolving to ask and something unsaved, ask about each unsaved tab in
    /// turn instead (#630): `false` now, and the window goes when the last
    /// one is answered. Otherwise it is a clean exit (hot exit keeps the
    /// unsaved work), and `true`.
    pub(crate) fn window_should_close(
        &mut self,
        ask: CloseAsk,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // A cancelled close keeps the window: repaint the committed cell.
        cx.notify();
        if self.quitting {
            if quit_prompt_live(&self.tabs) {
                // Already asking: the X again changes nothing.
                return false;
            }
            // Its question went away some other way: start again.
            self.quit_cancelled(cx);
        }
        // An extension tab that would lose work keeps the window, whatever
        // "ask before closing" says: hot exit keeps a document's unsaved
        // work, but an extension tab's is gone (#2260). Before the commits,
        // which drop the half-typed rule bars: a refused close drops nothing
        // typed (`ext_close_refused`). A harness's own quit never asks.
        if ask != CloseAsk::HarnessQuit && self.ext_refusal(window, cx) {
            return false;
        }
        // Neither does hot exit keep a PDF's filled-in values (#2255): with
        // "ask before closing" off, the window stays and the PDF tab's own
        // close prompt asks.
        if ask != CloseAsk::HarnessQuit
            && self.pdf_refusal(asks(ask, self.ask_on_close), window, cx)
        {
            return false;
        }
        self.commit_dialog_buffers_for_exit(cx);
        commit_pending_for_exit(&mut self.tabs);
        self.persist(cx);
        let ask = asks(ask, self.ask_on_close);
        if !(ask && self.tabs.iter().any(|t| t.dirty)) {
            // The persist above is the final one, so only the marker is left —
            // for the LAST window, whose close is the app's quit. A secondary
            // window stays unmarked (the run goes on; its crash must still be
            // reported) and leaves the registry instead.
            if windows::is_alone(cx, self.win_id) {
                self.mark_clean_exit();
            } else {
                self.leave_registry(cx);
                self.release_all_pictures(cx);
            }
            return true;
        }
        self.quitting = true;
        self.quit_discards.clear();
        self.quit_tabs = tab_ids(&self.tabs);
        self.next_quit_prompt(window, cx);
        false
    }

    /// The app's Quit asks this window (#1071): agree, or start asking about
    /// its unsaved tabs. An agreement already recorded stands while
    /// [`QuitAgreed::holds`]. Asking has no effect but a persist, as hot
    /// exit always writes; the answers wait for [`Self::apply_quit`].
    pub(crate) fn quit_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        cx.notify();
        if self.quitting && quit_prompt_live(&self.tabs) {
            // Already asking, for its own close or the quit: its last answer
            // now goes on with the quit.
            self.app_quit = true;
            return false;
        }
        // An extension tab that would lose work stops the whole quit, as a
        // Cancel does (#2260). Asked on every walk, before an agreement is
        // judged to hold: the tab may have taken work while another window
        // asked its questions.
        if self.ext_refusal(window, cx)
            || self.pdf_refusal(quit_asks(self.ask_on_close, self.harness), window, cx)
        {
            self.quit_agreed = None;
            if self.quitting {
                self.quit_cancelled(cx);
            }
            App::defer(cx, crate::macos_menu::cancel_quit);
            return false;
        }
        // An open cell editor, comment, rename or the like is work too: in
        // the tabs before anything is judged unsaved.
        self.commit_dialog_buffers_for_exit(cx);
        commit_pending_for_exit(&mut self.tabs);
        let dirty: Vec<bool> = self.tabs.iter().map(|t| t.dirty).collect();
        if let Some(agreed) = &self.quit_agreed {
            if agreed.holds(&tab_ids(&self.tabs), &dirty, |i| {
                self.tabs.get(i).and_then(tab_stamp)
            }) {
                return true;
            }
            self.quit_agreed = None;
        }
        if self.quitting {
            // Its question went away some other way: start again.
            self.quit_cancelled(cx);
        }
        self.persist(cx);
        let asked = quit_asks(self.ask_on_close, self.harness);
        if !(asked && self.tabs.iter().any(|t| t.dirty)) {
            self.quit_agreed = Some(QuitAgreed::new(tab_ids(&self.tabs), Vec::new(), asked));
            return true;
        }
        self.quitting = true;
        self.app_quit = true;
        self.quit_discards.clear();
        self.quit_tabs = tab_ids(&self.tabs);
        self.next_quit_prompt(window, cx);
        false
    }

    /// Every window agreed to the app's Quit (#1071): apply this window's
    /// answers as its own close's last answer would (keep the drafts of
    /// workbooks answered Don't Save, drop never-saved tabs answered so,
    /// forget the others' unsaved work) and write the session, publishing
    /// what was written for the windows written after it.
    pub(crate) fn apply_quit(&mut self, cx: &mut Context<Self>) {
        self.commit_dialog_buffers_for_exit(cx);
        commit_pending_for_exit(&mut self.tabs);
        let discards = self
            .quit_agreed
            .take()
            .map_or_else(Vec::new, |a| a.discarded());
        let own = self.apply_quit_answers(discards, cx);
        windows::set_persisted(cx, self.win_id, own);
    }

    /// A quit's answers, applied: keep the drafts of workbooks answered
    /// Don't Save (#613), drop never-saved tabs answered so, and write the
    /// session forgetting the others' unsaved work. What this window wrote.
    fn apply_quit_answers(&mut self, discards: Vec<usize>, cx: &mut App) -> Vec<PersistTab> {
        let root = config_root();
        let now = std::time::SystemTime::now();
        for &i in &discards {
            // Nowhere left to report one that could not be kept: the user
            // chose to discard, as with a tab's own Don't Save.
            let _ = keep_closed_draft(
                &root,
                &self.tabs[i],
                true,
                self.autorecover_minutes,
                self.keep_drafts,
                now,
            );
        }
        // The window is going: its pictures leave gpui's asset cache before
        // Don't Save drops the tabs that have no file (#1639).
        self.release_all_pictures(cx);
        let forget = forget_on_quit(&mut self.tabs, &mut self.active, discards);
        let mode = SessionWrite::Forget(&forget);
        recover::harness_note(self.harness, &root, &format!("persist {}", mode.log_name()));
        let own = write_session_with(
            &root,
            &self.tabs,
            self.active,
            self.prefs(cx),
            mode,
            &windows::others_persisted(cx, self.win_id),
            windows::seq_of(cx, self.win_id),
        );
        self.last_persist.set(std::time::Instant::now());
        own
    }

    /// Ask about the next unsaved tab, in tab order, or go when none is left.
    fn next_quit_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if tab_ids(&self.tabs) != self.quit_tabs {
            // A tab came or went (or moved) under the questions: the answers
            // so far name tabs by index, so none of them is applied.
            let message = if self.app_quit {
                QUIT_APP_TABS_CHANGED
            } else {
                QUIT_TABS_CHANGED
            };
            self.quit_cancelled(cx);
            self.set_status(message);
            self.refocus(window, cx);
            return;
        }
        let next = next_to_ask(&self.tabs, &self.quit_discards);
        match next {
            None => self.finish_quit(window, cx),
            Some(i) if prompt_hidden(&self.tabs[i], &self.app_dialogs) => {
                self.quit_cancelled(cx);
                self.refuse_close_under_dialog(i, window, cx);
            }
            Some(i) => {
                if self.active != i {
                    self.active = i;
                    self.drop_grid_state();
                }
                let prompt = close_prompt(&self.tabs[i], true, &known_locations(self.harness));
                self.tabs[i].dialogs.push(prompt);
                self.refocus(window, cx);
            }
        }
    }

    /// Cancel while quitting: the window stays. Tabs already saved stay
    /// saved; those answered Don't Save keep their unsaved work. For the
    /// app's Quit (#1071) the whole quit stops: every window's recorded
    /// answers go too, and nothing was applied.
    fn quit_cancelled(&mut self, cx: &mut App) {
        if std::mem::take(&mut self.app_quit) {
            self.quit_agreed = None;
            App::defer(cx, crate::macos_menu::cancel_quit);
        }
        self.quitting = false;
        self.quit_discards.clear();
        self.quit_tabs.clear();
    }

    /// Every unsaved tab is answered: keep the drafts of workbooks answered
    /// Don't Save (#613), drop never-saved tabs answered so, persist the
    /// others as their files alone, and go as a clean exit.
    fn finish_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.app_quit) {
            // The app's Quit (#1071): record the answers, apply nothing, and
            // go on asking the other windows once this update is done.
            self.quitting = false;
            let discards = std::mem::take(&mut self.quit_discards)
                .into_iter()
                .map(|i| (i, self.tabs.get(i).and_then(tab_stamp)))
                .collect();
            self.quit_agreed = Some(QuitAgreed::new(
                std::mem::take(&mut self.quit_tabs),
                discards,
                true,
            ));
            App::defer(cx, crate::macos_menu::resume_quit);
            return;
        }
        let discards = std::mem::take(&mut self.quit_discards);
        self.apply_quit_answers(discards, cx);
        let alone = windows::is_alone(cx, self.win_id);
        if alone {
            // The last window's close is the app's quit: the marker can go.
            self.mark_clean_exit();
        }
        self.quitting = false;
        if alone {
            if self.harness {
                // The harness ends the process once its reply is out.
                self.quit_ready = true;
            } else {
                window.remove_window();
            }
        } else {
            // A secondary window: leave the registry, hand selection to the
            // most recent survivor and persist it, then remove only this
            // window. The app keeps running.
            self.leave_registry(cx);
            window.remove_window();
        }
    }

    /// A secondary window's accepted close: leave the registry; selection
    /// falls back to the most recent survivor, which is persisted at once so
    /// this window's tabs leave `session.json` — a closed secondary window
    /// is not restored, and a kill before the survivor's next write would
    /// otherwise bring its tabs back. Called from BOTH accepted-close paths
    /// (nothing to ask, and the last prompt answered); the last window never
    /// comes here — its close is the app's quit and keeps the single-window
    /// behaviour exactly.
    fn leave_registry(&mut self, cx: &mut Context<Self>) {
        windows::unregister(cx, self.win_id);
        if let Some(view) = windows::selected_view(cx) {
            let _ = view.update(cx, |this: &mut crate::Docxy, cx| this.persist(cx));
        }
    }
}

/// What a quit cancelled because its tabs changed says.
const QUIT_TABS_CHANGED: &str =
    "The open tabs changed: close the window again to be asked about each";

/// What the app's Quit (#1071) says when it stops because a window's tabs
/// changed under its questions.
const QUIT_APP_TABS_CHANGED: &str = "The open tabs changed: quit again to be asked about each";

/// A tab as the window's close knows it: its title and file.
pub(crate) type TabId = (SharedString, Option<PathBuf>);

/// The tabs, in order, as [`TabId`]s.
pub(crate) fn tab_ids(tabs: &[DocTab]) -> Vec<TabId> {
    tabs.iter()
        .map(|t| (t.title.clone(), t.path.clone()))
        .collect()
}

/// Tab `i` was saved by the quit's own question: a never-saved document,
/// or one saved under a new name, has a new title and file, and that is no
/// change of the tabs the quit is asking about.
fn refresh_tab_id(ids: &mut [TabId], tabs: &[DocTab], i: usize) {
    if let (Some(id), Some(t)) = (ids.get_mut(i), tabs.get(i)) {
        *id = (t.title.clone(), t.path.clone());
    }
}

/// Whether a window close's question is open on some tab: the quit is live
/// only while one is, whatever the app last recorded.
pub(crate) fn quit_prompt_live(tabs: &[DocTab]) -> bool {
    tabs.iter().any(|t| {
        t.dialogs
            .top()
            .is_some_and(|d| d.owner == DialogOwner::SaveOnClose { quit: true })
    })
}

/// A Project control verb that would drop a tab's dialogs (an edit, a save,
/// a reload) or move the focus (an open) is refused while a close prompt is
/// open: the prompt would vanish under the question it asks, or the tabs
/// change under a window close's questions (#630).
pub(crate) fn close_prompt_refusal(tabs: &[DocTab], verb: &str, args: &Json) -> Result<(), String> {
    // A bare `level.options` reads (#1594 r6) and drops nothing.
    let drops =
        matches!(verb, "proj.open" | "proj.save" | "proj.reload") || projctl::mutates(verb, args);
    let open = tabs.iter().find_map(|t| {
        t.dialogs
            .top()
            .filter(|d| matches!(d.owner, DialogOwner::SaveOnClose { .. }))
    });
    match open {
        Some(d) if drops => Err(format!("a dialog is open: {}", d.title)),
        _ => Ok(()),
    }
}

/// The next tab the window's close asks about: the first unsaved one not
/// already answered Don't Save (`discarded`).
fn next_to_ask(tabs: &[DocTab], discarded: &[usize]) -> Option<usize> {
    (0..tabs.len()).find(|&i| tabs[i].dirty && !discarded.contains(&i))
}

/// Apply the quit's Don't Save answers (`discarded`, by index) to `tabs`: a
/// never-saved tab goes, and the indexes of the file-backed ones, whose
/// unsaved work the session forgets, are returned as they are after that.
fn forget_on_quit(tabs: &mut Vec<DocTab>, active: &mut usize, discarded: Vec<usize>) -> Vec<usize> {
    let mut forget: Vec<bool> = (0..tabs.len()).map(|i| discarded.contains(&i)).collect();
    for i in (0..tabs.len()).rev() {
        if forget[i] && tabs[i].path.is_none() {
            remove_tab(tabs, active, i);
            forget.remove(i);
        }
    }
    forget
        .iter()
        .enumerate()
        .filter_map(|(i, f)| f.then_some(i))
        .collect()
}

#[cfg(test)]
mod tests;
