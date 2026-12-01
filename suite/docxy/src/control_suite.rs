//! The suite-level control verbs (#2327): tabs, files and the window, and
//! the one dispatch every control verb goes through
//! ([`Docxy::dispatch_control`]): the suite's, a mounted namespace's
//! ([`crate::ext::ControlNamespace`]), Word's, Sheet's, then Project's.
//!
//! Each verb's decision is GPUI-free ([`tab_row`], [`close_check`],
//! [`save_check`], [`save_as_check`]); the `Docxy` methods only take the
//! same paths the UI's commands take (`select_tab`, `add_tab`, the save
//! functions the Save As dialog's answer feeds, `close_tab_with`).
use crate::close::CloseAnswer;
use crate::control::{Effect, Reply, Want, match_tab_of, resolve_tab};
use crate::control_doc::{DocPolicy, doc_verb};
use crate::control_sheet::sheet_verb;
use crate::ext::ControlAnswer;
use crate::*;
use ctlcore::json::Json;
use std::path::{Path, PathBuf};

/// What `close` says on a tab with unsaved changes and no `discard`.
pub(crate) const CLOSE_DIRTY: &str = "tab has unsaved changes: save it, or pass discard: true";

/// What `save` says on a tab Save would ask a name for.
pub(crate) const SAVE_NEEDS_NAME: &str = "this tab needs a name: use save-as with a \"path\"";

/// What a save says on a tab that writes no file.
const NOTHING_TO_SAVE: &str = "this tab cannot be saved as a file";

/// The kind a tab is listed as: `word`, `sheet`, `project`, `mail`,
/// `help`, `pdf`, or an extension's kind id.
pub(crate) fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Docx => "word",
        Kind::Xlsx => "sheet",
        Kind::Project => "project",
        Kind::Look => "mail",
        Kind::Help => "help",
        Kind::Pdf => "pdf",
        Kind::Ext(id) => id.as_str(),
    }
}

/// Tab `i`'s row: `{index, kind, title, path, dirty, active, read_only}`
/// (`read_only`: the tab was opened read-only), and
/// `placeholder` when its body is not drawn (a kind this build has no
/// surface for, or a file that could not be read).
pub(crate) fn tab_row(tabs: &[DocTab], i: usize, active: usize) -> Json {
    let t = &tabs[i];
    let mut fields = vec![
        ("index", Json::Num(i as f64)),
        ("kind", Json::Str(kind_name(t.kind).into())),
        ("title", Json::Str(t.title.to_string())),
        (
            "path",
            t.path
                .as_ref()
                .map_or(Json::Null, |p| Json::Str(p.display().to_string())),
        ),
        ("dirty", Json::Bool(t.dirty)),
        ("active", Json::Bool(i == active)),
        ("read_only", Json::Bool(t.access.read_only)),
    ];
    if matches!(t.surface, Surface::Placeholder) || t.load_failed {
        fields.push(("placeholder", Json::Bool(true)));
    }
    Json::obj(fields)
}

/// `tabs.list`'s answer.
pub(crate) fn tabs_list(tabs: &[DocTab], active: usize) -> Json {
    Json::obj(vec![
        (
            "tabs",
            Json::Arr((0..tabs.len()).map(|i| tab_row(tabs, i, active)).collect()),
        ),
        (
            "active",
            if tabs.is_empty() {
                Json::Null
            } else {
                Json::Num(active as f64)
            },
        ),
    ])
}

/// The tab a suite verb's optional `tab` names, else the active one.
fn any_tab(tabs: &[DocTab], active: usize, arg: Option<&Json>) -> Result<usize, String> {
    match arg {
        Some(arg) => match_tab_of(tabs, arg, None),
        None if active < tabs.len() => Ok(active),
        None => Err("no tab is open".into()),
    }
}

/// What a verb that switches, opens, creates, closes or saves a tab says
/// while the Project prompt is open on the tab in front.
pub(crate) const PROJECT_PROMPT_OPEN: &str = "a Project prompt is open: finish or cancel it first";

/// Why the window waits for the person (#2327): anything they have open on
/// it, which switching, opening, creating, closing or saving a tab would
/// commit, drop or hide — a window buffer (`buffer`, from
/// [`Docxy::open_dialog_buffer`]), or the Project prompt of the tab in
/// front (`active`), which a tab switch cancels.
pub(crate) fn window_busy_of(
    buffer: Option<&'static str>,
    active: Option<&DocTab>,
) -> Result<(), String> {
    if let Some(why) = buffer {
        return Err(why.into());
    }
    if let Some(Surface::Project(v)) = active.map(|t| &t.surface)
        && v.prompt.is_some()
    {
        return Err(PROJECT_PROMPT_OPEN.into());
    }
    Ok(())
}

/// The suite verbs that switch, open, create, close or save a tab: they
/// wait while the window is busy ([`window_busy_of`]).
fn verb_waits_for_window(verb: &str) -> bool {
    matches!(
        verb,
        "tab.activate" | "open" | "new" | "close" | "save" | "save-as"
    )
}

/// What a `close` without `discard` says on a PDF whose form field is
/// being typed in.
pub(crate) const PDF_FIELD_OPEN: &str = "a PDF form field is being filled in: finish it first";

/// What a save or a `close` without `discard` says on a Project whose
/// cell the person is editing.
pub(crate) const PROJECT_CELL_OPEN: &str =
    "a Project cell is being edited: finish or cancel it first";

/// Why a save or a `close` without `discard` waits for the person: the
/// UI's save and close commit what they are typing (a workbook's cell
/// entry, a Project cell, the header or footer, a PDF form field), which an
/// agent must not do for them. The write verbs refuse in the same words.
pub(crate) fn typing_check(tab: &DocTab) -> Result<(), String> {
    match &tab.surface {
        Surface::Sheet(_) => crate::control_sheet::refuse_open_entry(tab),
        Surface::Project(v) if v.cell.is_some() => Err(PROJECT_CELL_OPEN.into()),
        Surface::Doc(_) if tab.hf_edit.is_some() => Err(crate::control_doc::HF_OPEN.into()),
        Surface::Pdf(v) if v.typing_in_field() => Err(PDF_FIELD_OPEN.into()),
        _ => Ok(()),
    }
}

/// The `drop_macros` argument of a save: drop what a macro-free type cannot
/// keep, as Yes on the UI's question does.
fn drop_macros(args: &Json) -> bool {
    args.get("drop_macros")
        .and_then(Json::as_bool)
        .unwrap_or(false)
}

/// Tab `i`'s row with its status line, which says what a save left out.
fn row_with_status(tabs: &[DocTab], i: usize, active: usize) -> Json {
    with_status(tab_row(tabs, i, active), &tabs[i])
}

fn with_status(mut json: Json, tab: &DocTab) -> Json {
    if let Json::Obj(fields) = &mut json {
        fields.push(("status".into(), Json::Str(tab.status.to_string())));
    }
    json
}

/// Whether saving workbook `tab` to `target` may go ahead: a macro-free
/// type (`.xlsx`, `.xltx`) drops its macros (`sheet_macro_losses`), which
/// the UI asks about first (`macro_free_question`); without `drop_macros`
/// the save is refused in that question's words. Any other tab passes.
pub(crate) fn macro_check(tab: &DocTab, target: &Path, drop_macros: bool) -> Result<(), String> {
    let Surface::Sheet(v) = &tab.surface else {
        return Ok(());
    };
    // A name a workbook cannot take is the save's own refusal.
    let Ok(path) = sheet_save_target(target) else {
        return Ok(());
    };
    let losses = sheet_macro_losses(v, &path);
    if losses.is_empty() || drop_macros {
        return Ok(());
    }
    Err(format!(
        "{} Pass drop_macros: true to save without them.",
        macro_free_question(&losses)
    ))
}

/// Write workbook `tab` to `target`, as the Save As dialog's answer does
/// (`save_sheet_to`); with `drop_macros`, then drop its VB project as Yes
/// on the macro-free question does (`sheet_save_confirmed`), so a later
/// save cannot write the macros back.
pub(crate) fn write_workbook(
    tab: &mut DocTab,
    target: &Path,
    drop_macros: bool,
) -> Result<(), String> {
    if !save_sheet_to(tab, target) {
        return Err(tab.status.to_string());
    }
    if drop_macros && let Surface::Sheet(v) = &mut tab.surface {
        v.pkg.remove_vba_project();
    }
    Ok(())
}

/// What `open` says when `read_only` is asked of a file that does not open
/// read-only.
pub(crate) const READ_ONLY_WORKBOOKS: &str =
    "read_only opens only workbooks; open it normally and use save-as to keep the original";

/// The mode `open` opens `path` in: `read_only` only for a workbook, the
/// one kind File › Open opens read-only (`effective_mode` opens any other
/// normally, which a save would then write over).
pub(crate) fn open_mode_for(path: &Path, read_only: bool) -> Result<OpenMode, String> {
    if !read_only {
        return Ok(OpenMode::Normal);
    }
    if effective_mode(path, OpenMode::ReadOnly) != OpenMode::ReadOnly {
        return Err(READ_ONLY_WORKBOOKS.into());
    }
    Ok(OpenMode::ReadOnly)
}

/// Whether `close` may close `tab`: never under its own dialog, and a tab
/// with unsaved changes only with `discard`.
pub(crate) fn close_check(tab: &DocTab, discard: bool) -> Result<(), String> {
    if tab.dialogs.is_open() {
        return Err(crate::close::CLOSE_DIALOG_FIRST.into());
    }
    if tab.dirty && !discard {
        return Err(CLOSE_DIRTY.into());
    }
    // A comment being written is the document's own (#1329): a close that
    // keeps work waits for it; saves leave it alone.
    if !discard && tab.comment_draft.is_some() {
        return Err(crate::control_doc::COMMENT_OPEN.into());
    }
    // Don't Save drops what is being typed with the rest: only a close
    // that keeps work waits for it.
    if !discard {
        typing_check(tab)?;
    }
    Ok(())
}

/// The file `save` writes `tab` to: its own, unless Save would ask for a
/// name (never saved; read-only, repaired or converted; an imported Word
/// 97-2003 file) or the tab writes no file.
pub(crate) fn save_check(tab: &DocTab) -> Result<PathBuf, String> {
    if !matches!(tab.kind, Kind::Docx | Kind::Xlsx | Kind::Project) {
        return Err(NOTHING_TO_SAVE.into());
    }
    if tab.access.locked() {
        return Err(tab.access.locked_status().into());
    }
    let path = tab.path.clone().ok_or(SAVE_NEEDS_NAME)?;
    if tab.access.save_needs_dialog() || tab.load_failed || tab.import.binary_source {
        return Err(SAVE_NEEDS_NAME.into());
    }
    Ok(path)
}

/// The file `save-as` writes `tab` to, from `raw` (absolute, or relative to
/// the tab's folder) and its extension, as the harness's Save As reads it;
/// an existing file other than the tab's own is refused unless `replace`.
pub(crate) fn save_as_check(tab: &DocTab, raw: &str, replace: bool) -> Result<PathBuf, String> {
    if !matches!(tab.kind, Kind::Docx | Kind::Xlsx | Kind::Project) {
        return Err(NOTHING_TO_SAVE.into());
    }
    let base = tab.path.as_deref().and_then(Path::parent);
    let (target, _) = crate::harness::save_as_target(
        tab.kind,
        base,
        tab.path.as_deref(),
        raw,
        None,
        crate::doc_html_save_allowed(tab),
    )?;
    let own = tab
        .path
        .as_deref()
        .is_some_and(|p| canonical(p) == canonical(&target));
    if target.exists() && !own && !replace {
        return Err(format!(
            "{} exists: pass \"replace\": true to replace it",
            target.display()
        ));
    }
    Ok(target)
}

/// The tab kind `new` makes: `word`, `sheet`, `project`, or a kind id
/// this build registers.
fn new_kind(name: &str, cx: &App) -> Result<Kind, String> {
    Ok(match name {
        "word" => Kind::Docx,
        "sheet" => Kind::Xlsx,
        "project" => Kind::Project,
        other => match crate::ext_kinds::registered(cx)
            .iter()
            .find(|r| r.id.as_str() == other)
        {
            Some(r) => Kind::Ext(r.id),
            None => {
                return Err(format!(
                    "'kind' must be word, sheet, project or an extension's tab kind, not '{other}'"
                ));
            }
        },
    })
}

/// Whether the verbs that change tabs wait for a dialog: every suite verb
/// but the reads and the window's activation.
fn suite_verb_waits_for_dialogs(verb: &str) -> bool {
    !matches!(verb, "tabs.list" | "app-info" | "window.activate")
}

impl Docxy {
    /// Every control verb, in one order: the suite's own, a mounted
    /// namespace's, Word's, Sheet's, then Project's. `None` for a verb none
    /// of them has. The normal control server and the harness's fallthrough
    /// both come here.
    pub(crate) fn dispatch_control(
        &mut self,
        verb: &str,
        args: &Json,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Result<Reply, String>> {
        if crate::control_tools::SUITE_VERBS
            .iter()
            .any(|&(v, _)| v == verb)
            && verb != "app-info"
        {
            if suite_verb_waits_for_dialogs(verb)
                && let Err(e) = self.refuse_under_dialog()
            {
                return Some(Err(e));
            }
            // A close of the tab in front with `discard` throws its bars
            // away with it, as Don't Save does; anything else waits.
            let discards_front = verb == "close"
                && args.get("discard").and_then(Json::as_bool) == Some(true)
                && any_tab(&self.tabs, self.active, args.get("tab")) == Ok(self.active);
            if verb_waits_for_window(verb)
                && !discards_front
                && let Err(e) = self.window_busy()
            {
                return Some(Err(e));
            }
            return Some(self.suite_verb(verb, args, window, cx).map(Reply::Now));
        }
        if let Some(answer) = self.mounted_verb(verb, args, window, cx) {
            return Some(answer);
        }
        if matches!(verb, "doc.save" | "wb.save") {
            let want = if verb == "doc.save" {
                Want::Word
            } else {
                Want::Sheet
            };
            return Some(
                self.refuse_under_dialog()
                    .and_then(|()| self.window_busy())
                    .and_then(|()| self.kind_save(want, args, window, cx))
                    .map(Reply::Now),
            );
        }
        let policy = DocPolicy {
            view_only: !self.markup.is_editable(),
        };
        let writes =
            crate::control_doc::doc_writes(verb) || crate::control_sheet::sheet_writes(verb);
        if writes && let Err(e) = self.refuse_under_dialog() {
            return Some(Err(e));
        }
        // The comment bar, the rename bar and the sheet's other bars name
        // cells and sheets by position: while one is open on the tab in
        // front, a verb that moves rows, columns or sheets under it waits,
        // and nothing commits for the person.
        if crate::control_sheet::moves_cells(verb)
            && let Ok(i) = resolve_tab(&self.tabs, self.active, args.get("tab"), Want::Sheet)
            && let Err(e) = self.window_typing_check(i)
        {
            return Some(Err(e));
        }
        let outcome = doc_verb(&mut self.tabs, self.active, verb, args, policy)
            .or_else(|| sheet_verb(&mut self.tabs, self.active, verb, args));
        if let Some(outcome) = outcome {
            return Some(outcome.map(|(json, effect)| {
                self.apply_effect(&effect, window, cx);
                Reply::Now(json)
            }));
        }
        // Project's tab verbs open and make tabs: the window waits as for
        // the suite's.
        if matches!(verb, "proj.new" | "proj.open")
            && let Err(e) = self.refuse_under_dialog().and_then(|()| self.window_busy())
        {
            return Some(Err(e));
        }
        self.dispatch_project(verb, args, window, cx)
            .map(|r| r.map(Reply::Now))
    }

    /// [`window_busy_of`] for this window.
    fn window_busy(&self) -> Result<(), String> {
        window_busy_of(self.open_dialog_buffer(), self.tabs.get(self.active))
    }

    /// Why a verb that moves rows, columns or sheets of tab `i` waits:
    /// anything open on the window ([`Docxy::open_dialog_buffer`]) when `i`
    /// is the tab in front; other tabs have none.
    fn window_typing_check(&self, i: usize) -> Result<(), String> {
        match self.open_dialog_buffer() {
            Some(why) if i == self.active => Err(why.into()),
            _ => Ok(()),
        }
    }

    /// What a verb's [`Effect`] asks of the window: Word's, Sheet's and
    /// Project's alike.
    pub(crate) fn apply_effect(
        &mut self,
        effect: &Effect,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if effect.repaint || effect.focus.is_some() {
            self.close_menu();
        }
        if effect.drops_grid_state(self.active) {
            self.drop_grid_state();
        }
        if let Some(i) = effect.focus {
            self.select_tab(i, window, cx);
        }
        if effect.repaint {
            cx.notify();
        }
        if effect.signals_activity(self.harness) {
            ctlcore::signal_activity();
        }
    }

    fn suite_verb(
        &mut self,
        verb: &str,
        args: &Json,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Json, String> {
        match verb {
            "tabs.list" => Ok(tabs_list(&self.tabs, self.active)),
            "tab.activate" => {
                let arg = args.get("tab").ok_or("tab.activate needs a 'tab'")?;
                let i = match_tab_of(&self.tabs, arg, None)?;
                // The tab in front stays as it is: a switch would drop what
                // the grid keeps for it.
                if i != self.active {
                    self.select_tab(i, window, cx);
                    cx.notify();
                }
                Ok(tab_row(&self.tabs, self.active, self.active))
            }
            "open" => self.control_open(args, window, cx),
            "new" => {
                let name = args.get_str("kind").ok_or("new needs a 'kind'")?;
                let kind = new_kind(name, cx)?;
                let before = self.tabs.len();
                self.add_tab(kind, window, cx);
                if self.tabs.len() == before {
                    return Err(format!("no new {name} tab could be made"));
                }
                cx.notify();
                Ok(tab_row(&self.tabs, self.active, self.active))
            }
            "save" => {
                let i = any_tab(&self.tabs, self.active, args.get("tab"))?;
                typing_check(&self.tabs[i])?;
                let target = save_check(&self.tabs[i])?;
                self.save_tab_to(i, &target, drop_macros(args), window, cx)?;
                Ok(row_with_status(&self.tabs, i, self.active))
            }
            "save-as" => {
                let i = any_tab(&self.tabs, self.active, args.get("tab"))?;
                let raw = args.get_str("path").ok_or("save-as needs a 'path'")?;
                let replace = args.get("replace").and_then(Json::as_bool).unwrap_or(false);
                typing_check(&self.tabs[i])?;
                let target = save_as_check(&self.tabs[i], raw, replace)?;
                self.save_tab_to(i, &target, drop_macros(args), window, cx)?;
                Ok(row_with_status(&self.tabs, i, self.active))
            }
            "close" => {
                let i = any_tab(&self.tabs, self.active, args.get("tab"))?;
                let discard = args.get("discard").and_then(Json::as_bool).unwrap_or(false);
                close_check(&self.tabs[i], discard)?;
                let row = tab_row(&self.tabs, i, self.active);
                let before = self.tabs.len();
                // A tab that turns dirty as its close commits a pending entry
                // keeps its place (Cancel): only `discard` loses work.
                let answer = if discard {
                    CloseAnswer::Discard
                } else {
                    CloseAnswer::Cancel
                };
                self.close_tab_with(i, Some(answer), window, cx);
                cx.notify();
                if self.tabs.len() == before {
                    let why = self
                        .tabs
                        .get(i)
                        .map(|t| t.status.to_string())
                        .filter(|s| !s.is_empty() && self.tabs[i].dirty)
                        .unwrap_or_else(|| "the tab refused to close".into());
                    return Err(why);
                }
                Ok(Json::obj(vec![("closed", row)]))
            }
            "window.activate" => {
                if let Some(token) = args.get_str("token") {
                    #[cfg(target_os = "linux")]
                    gpui_linux::set_activation_token(token.to_string());
                    #[cfg(not(target_os = "linux"))]
                    let _ = token;
                }
                window.activate_window();
                Ok(Json::obj(vec![("activated", Json::Bool(true))]))
            }
            other => Err(format!("unknown verb '{other}'")),
        }
    }

    /// `open`: a file already open comes to the front as it is; another
    /// opens as File > Open opens it, recorded as a recent file.
    fn control_open(
        &mut self,
        args: &Json,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Json, String> {
        let raw = args.get_str("path").ok_or("open needs a 'path'")?;
        let path = PathBuf::from(raw);
        if !path.is_absolute() {
            return Err("open needs an absolute 'path'".into());
        }
        if !path.is_file() {
            return Err(format!("{} is not a file", path.display()));
        }
        let read_only = args
            .get("read_only")
            .and_then(Json::as_bool)
            .unwrap_or(false);
        let mode = open_mode_for(&path, read_only)?;
        if let Some(i) = open_tab_index(&self.tabs, &path) {
            self.select_tab(i, window, cx);
        } else {
            self.open_path(&path, mode, Reopen::Ask)?;
            self.backstage = false;
            let active = self.active;
            self.select_tab(active, window, cx);
            self.persist(cx);
        }
        cx.notify();
        let mut row = tab_row(&self.tabs, self.active, self.active);
        if let (Json::Obj(fields), Some(t)) = (&mut row, self.tabs.get(self.active)) {
            fields.push(("status".into(), Json::Str(t.status.to_string())));
        }
        Ok(row)
    }

    /// Save tab `i` to `target` through the functions the Save As dialog's
    /// answer feeds, which never ask: the tab in front for the save, the
    /// one that was in front again after it.
    fn save_tab_to(
        &mut self,
        i: usize,
        target: &Path,
        drop_macros: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        // A macro-free type would drop the workbook's macros: the UI asks
        // first, an agent says so up front (`drop_macros`).
        macro_check(&self.tabs[i], target, drop_macros)?;
        if let Some(d) = self.tabs[i]
            .dialogs
            .top()
            .filter(|_| self.tabs[i].dialogs.modal_open())
        {
            return Err(format!("a dialog is open: {}", d.title));
        }
        let previous = self.active;
        // The save functions close File, as a save from it does; an agent's
        // save leaves the person's File page as it was.
        let backstage = (
            self.backstage,
            self.bs_new,
            self.bs_export,
            self.bs_info,
            self.bs_info_status.clone(),
        );
        self.active = i;
        let saved = match self.tabs[i].kind {
            Kind::Xlsx => {
                let prev = self.tabs[i].path.clone();
                let written = write_workbook(&mut self.tabs[i], target, drop_macros);
                self.note_recent_if_moved(prev);
                self.persist(cx);
                written
            }
            Kind::Project => self.save_project_to(target, window, cx).map(|_| ()),
            _ => {
                if self.save_doc_to(Some(target.to_path_buf()), window, cx) {
                    Ok(())
                } else {
                    Err(self.tabs[i].status.to_string())
                }
            }
        };
        if previous < self.tabs.len() {
            self.active = previous;
        }
        (
            self.backstage,
            self.bs_new,
            self.bs_export,
            self.bs_info,
            self.bs_info_status,
        ) = backstage;
        self.refocus(window, cx);
        cx.notify();
        saved
    }

    /// `doc.save` / `wb.save`: `save`, or `save-as` with a `path`, on the
    /// Word or Sheet tab the verb names; the tab's `doc.path` or `wb.path`.
    fn kind_save(
        &mut self,
        want: Want,
        args: &Json,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Json, String> {
        let i = resolve_tab(&self.tabs, self.active, args.get("tab"), want)?;
        typing_check(&self.tabs[i])?;
        let target = match args.get("path") {
            Some(Json::Str(raw)) => {
                let replace = args.get("replace").and_then(Json::as_bool).unwrap_or(false);
                save_as_check(&self.tabs[i], raw, replace)?
            }
            Some(_) => return Err("'path' must be a string".into()),
            None => save_check(&self.tabs[i])?,
        };
        self.save_tab_to(i, &target, drop_macros(args), window, cx)?;
        let info = match want {
            Want::Word => "doc.path",
            _ => "wb.path",
        };
        let tab = Json::Num(i as f64);
        let args = Json::obj(vec![("tab", tab)]);
        let policy = DocPolicy::default();
        doc_verb(&mut self.tabs, self.active, info, &args, policy)
            .or_else(|| sheet_verb(&mut self.tabs, self.active, info, &args))
            .expect("a path verb")
            .map(|(json, _)| with_status(json, &self.tabs[i]))
    }

    /// A mounted namespace's verb: `None` when `verb` names no namespace
    /// this App installed.
    fn mounted_verb(
        &mut self,
        verb: &str,
        args: &Json,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Result<Reply, String>> {
        let (namespace, rest) = verb.split_once('.')?;
        let ns = crate::ext::control_namespaces(cx)
            .iter()
            .find(|n| n.namespace == namespace)?
            .clone();
        if !ns.tools.iter().any(|t| t.verb == rest) {
            return Some(Err(format!("unknown verb '{verb}'")));
        }
        let inner = match args {
            Json::Obj(pairs) => Json::Obj(
                pairs
                    .iter()
                    .filter(|(k, _)| k != "tab" && k != "target")
                    .cloned()
                    .collect(),
            ),
            _ => Json::obj(vec![]),
        };
        let answers = |t: &DocTab| ns.kinds.iter().any(|k| k == kind_name(t.kind));
        let index = match args.get("tab") {
            Some(arg) => match match_tab_of(&self.tabs, arg, None) {
                Ok(i) if answers(&self.tabs[i]) => Some(i),
                Ok(i) => {
                    return Some(Err(format!(
                        "tab {i} is not a {} tab",
                        ns.kinds.join(" or ")
                    )));
                }
                Err(e) => return Some(Err(e)),
            },
            None => self
                .tabs
                .get(self.active)
                .filter(|t| answers(t))
                .map(|_| self.active),
        };
        let answer = match index {
            Some(i) => {
                let Surface::Ext(surface) = &self.tabs[i].surface else {
                    return Some(Err("that tab could not be loaded".into()));
                };
                surface.control(rest, &inner, window, cx)
            }
            None => match &ns.app {
                Some(app) => Some(app(rest, &inner, window, cx)),
                None => return Some(Err(format!("no {namespace} tab is open"))),
            },
        };
        Some(match answer {
            None => Err(format!("unknown verb '{verb}'")),
            Some(ControlAnswer::Ready(result)) => {
                cx.notify();
                result.map(Reply::Now)
            }
            Some(ControlAnswer::Pending(task)) => Ok(Reply::Later(task)),
        })
    }
}

#[cfg(test)]
#[path = "control_suite_tests.rs"]
mod tests;
