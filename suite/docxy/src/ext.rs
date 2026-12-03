//! Extension surfaces: a build of the suite may link a crate that draws a
//! tab kind the public suite leaves as a placeholder (Mail), and register
//! further tab kinds of its own ([`ExtKind`], #2253), each with a File > New
//! card, an icon and an accent. The public `suite` binary passes
//! [`Extensions::default`], so nothing here changes it; the seam names no
//! particular extension.
//!
//! An extension's surface is a gpui view the tab hosts as its body
//! (`Surface::Ext`). The tab owns it like any other surface, so View >
//! Window > New Window and tearing the tab off the strip carry the same view,
//! state and all, into the new window. The suite still draws the title bar,
//! the tab strip and the status line; the view draws everything below the
//! tab strip and takes the keys while its tab is the active one.
//!
//! A surface may describe its ribbon as data ([`TabSurface::ribbon`],
//! #1870): the suite then draws it under its own tab strip with the same
//! code, theme, fit, collapse, flyouts, menus and KeyTips as a document's,
//! and calls [`TabSurface::ribbon_action`] with a command's id. Without one
//! the view draws its own ribbon, as before. [`suite_theme`] reads the
//! suite's colours; [`TabSurface::theme_changed`] says when they change.
//!
//! A surface may add pages to the suite's File backstage while its tab is
//! active ([`TabSurface::backstage_pages`], #1923), and its view may close
//! its own tab by dispatching [`CloseTab`] or open File straight on one of
//! those pages by dispatching [`ShowBackstagePage`] (#2204).
//!
//! A surface holding work it would lose may refuse a close the user started
//! ([`TabSurface::may_close`], #2260): its tab's close button, File > Close,
//! closing its window or quitting then keep the tab, and it asks in its view.
//!
//! An extension may add a section to the suite's settings
//! ([`SettingsSection`], #2328), under the Enabled switch the suite draws
//! for every registered extension: one that is off has no File > New card,
//! no tab and no factory call. [`enabled`] tells a host which are on.
//!
//! An extension may serve its own control verbs and MCP tools on the
//! suite's one control server ([`ControlNamespace`], #2327): `suite --mcp`
//! lists them beside the suite's own, and a call reaches the tab it names
//! through [`TabSurface::control`]. `docs/suite-control.md` documents the
//! API.

use gpui::{AnyView, App, FocusHandle, Global, Hsla, Task, Window, actions};

/// The control protocol's JSON value (#2327): a verb's arguments and its
/// answer. Re-exported so an extension needs no other crate for it.
pub use ctlcore::json::Json;
/// The PDF engine a host exe passes as [`Extensions::pdf`] (#2337), and
/// what it answers: `docxy_pdf_engine::engine()` is the one there is.
pub use docxy_pdf_wire::{PdfEngine, PdfText};
use std::rc::Rc;
use std::sync::Arc;

/// A view of a document an extension's view may embed (#1873): the suite's
/// own document renderer in web layout or Print Layout
/// ([`DocView::set_layout`], #1888), with selection, copy, zoom, scrolling,
/// Find (#1887) and hyperlinks handed to the extension; read-only unless made
/// editable ([`DocView::set_editable`], #1947), when it types and edits and
/// takes the host ribbon's [`DocFormat`] commands. See [`DocView::new`].
pub use crate::doc_view::{
    CaretFormat, DocFormat, DocLayout, DocLink, DocView, LinkClick, LinkHover,
};

actions!(
    docxy_ext,
    [
        /// Opens the suite's File backstage (New, Open, Recent, Settings).
        /// An extension's own File command dispatches it from its view.
        ShowBackstage,
        /// Closes the extension tab that is active (#1923), as the tab
        /// strip's close button does; File closes too when it is up. Dispatch
        /// it with `window.dispatch_action(Box::new(ext::CloseTab), cx)` from
        /// the view, from a [`BackstagePage`]'s view or from
        /// [`TabSurface::ribbon_action`], in response to the user's own input:
        /// it closes whichever extension tab is active when it runs, so a late
        /// dispatch (from a spawned task, after the user moved to another tab)
        /// closes that one. On a tab that is not an extension's it does
        /// nothing. It never asks [`TabSurface::may_close`]: the extension
        /// dispatching it has already decided (#2260).
        CloseTab
    ]
);

/// Opens the suite's File backstage on one of the active extension tab's
/// own pages ([`TabSurface::backstage_pages`]) by its [`BackstagePage`] id
/// (#2204), as a click on the page's rail entry does: an account flyout's
/// "Office Account" or "Options", say. File already up switches to that
/// page. An id the active tab does not list right now (an empty one among
/// them), or a tab that is not an extension's, opens File on its default
/// page, as [`ShowBackstage`] does. Dispatch it with
/// `window.dispatch_action(Box::new(ext::ShowBackstagePage { id }), cx)`
/// from the view, from a [`BackstagePage`]'s view or from
/// [`TabSurface::ribbon_action`], in response to the user's own input: it
/// acts on whichever tab is active when it runs, so a late dispatch (from a
/// spawned task, after the user moved to another tab) acts on that one.
/// It is never bound from a keymap, so it is not built from JSON.
#[derive(Clone, Debug, PartialEq, Eq, gpui::Action)]
#[action(namespace = docxy_ext, no_json)]
pub struct ShowBackstagePage {
    /// The page's [`BackstagePage`] id.
    pub id: String,
}

/// A tab body an extension draws.
pub trait TabSurface: 'static {
    /// The view drawn as the tab's body.
    fn view(&self) -> AnyView;
    /// What the suite focuses when the tab becomes active, so the view's
    /// own key handling sees the keys first. While the suite's ribbon
    /// (#1870) takes the keys (its KeyTips, a menu, a flyout), it takes them
    /// from whatever in the view had them and gives them back to that, not
    /// to this, when they close.
    fn focus_handle(&self, cx: &App) -> FocusHandle;
    /// The tab's title (the folder shown, say). `None` keeps the suite's.
    fn title(&self, _cx: &App) -> Option<String> {
        None
    }
    /// The suite's theme turned light or dark (View > Theme, Auto following
    /// the OS). The view may follow it.
    fn set_dark(&self, _dark: bool, _cx: &mut App) {}
    /// The ribbon the suite draws for this tab (#1870), or `None` (the
    /// default) for a view that draws its own. Read when the surface is
    /// attached, after each [`TabSurface::ribbon_action`] and after
    /// [`ribbon_changed`], never per frame: call [`ribbon_changed`] when
    /// what it returns would change (a toggle's state, a command enabled).
    ///
    /// Every distinct string in it (ids, labels, tips, KeyTips) is kept for
    /// the life of the process, as the suite's ribbon model holds
    /// `&'static str`: use stable ids, and keep counters out of them. The
    /// ids `qat-undo` and `qat-redo`, and the gallery id `tablestyles`, are
    /// the suite's: a control using one is left out. File's KeyTip is `F`,
    /// so a tab's KeyTip starting with `F` (any case) is dropped: the tab
    /// stays, with no KeyTip. While the KeyTips, a ribbon menu or a flyout are up the suite
    /// takes the keyboard from the view; let Alt and F10 bubble from the
    /// view's own key handling so the KeyTips can come up. A ribbon with no
    /// control left to draw is taken as `None`.
    fn ribbon(&self, _cx: &App) -> Option<Ribbon> {
        None
    }
    /// A command of [`TabSurface::ribbon`] ran: a click, its KeyTip, a menu
    /// or gallery item. `id` is the [`RibbonCommand`]'s. Never called for a
    /// disabled command. The suite reads the ribbon again afterwards.
    fn ribbon_action(&self, _id: &str, _window: &mut Window, _cx: &mut App) {}
    /// The suite's theme changed (and once when the surface is attached):
    /// its colours, as [`suite_theme`] reads them. [`TabSurface::set_dark`]
    /// is still called too.
    fn theme_changed(&self, _theme: &SuiteTheme, _cx: &mut App) {}
    /// The pages this tab adds to the suite's File backstage (#1923), in
    /// order; none by default. Read any number of times while the tab is
    /// active (each time File is drawn, more than once a frame, and on each
    /// key while File is up), so what it returns may change at any time with
    /// no call to the suite. Keep it cheap and free of side effects, and
    /// return the same views each time (cheap [`AnyView`] clones of entities
    /// the surface keeps), not new entities, or a page loses its state on
    /// every frame.
    ///
    /// [`BackstageGroup::Top`] entries go right after the rail's Back, ahead
    /// of the suite's own items, in this order; [`BackstageGroup::Bottom`]
    /// entries go after the suite's Account and before Close. A page with an
    /// empty id, or an id an earlier page already uses, is left out. Its view
    /// fills File's content column and is not scrolled by the suite: it
    /// scrolls itself, as a tab body does. Keys it does not stop bubble to
    /// File as on the suite's own pages.
    fn backstage_pages(&self, _cx: &App) -> Vec<BackstagePage> {
        Vec::new()
    }
    /// Whether the tab may close now (#2260). The suite asks before it
    /// closes this tab for a reason the user started: the tab's close
    /// button, File > Close (Ctrl+W), closing the window it is in, the app's
    /// Quit. `false` keeps it open: the suite leaves File, makes the tab the
    /// active one and stops that close. A window close stops whole, as a
    /// document's Cancel does, before its documents are asked about; a Quit
    /// with several windows may already have asked about another window's
    /// (the quit then applies none of their answers; a save stays saved).
    /// The extension asks its question in its own view, and the user closes
    /// again once it is answered.
    ///
    /// It may be asked more than once for one close (the app's Quit asks
    /// every window again after each window's questions), so return `true`
    /// cheaply when nothing would be lost, and show the question only when
    /// returning `false`. Never asked for [`CloseTab`] (the extension's own
    /// close), for moving the tab to another window, or for the harness's
    /// own quit. Called while the suite's view is being updated: do not
    /// update the suite or dispatch [`CloseTab`] from here. It may update the
    /// extension's own entities and move the focus to its question: refusing,
    /// that focus keeps the keys once the tab is in front. Default: `true`, a
    /// close as before.
    fn may_close(&self, _window: &mut Window, _cx: &mut App) -> bool {
        true
    }

    /// Answer control verb `verb` of this surface's namespace
    /// ([`ControlNamespace`], #2327), aimed at this tab: `verb` without the
    /// namespace (`messages.list` for wire verb `mail.messages.list`), and
    /// its arguments without the suite's own `tab` and `target`. `None`
    /// when the surface has no such verb, which answers "unknown verb".
    ///
    /// A verb that edits goes through the same path the surface's own UI
    /// takes (its undo stack, its outbox), so the edit shows at once and is
    /// undone as a keypress's would be. Called while the suite's view is
    /// being updated: do not update the suite from here. A verb whose answer
    /// takes time (a server round trip) answers [`ControlAnswer::Pending`]
    /// with a task the suite awaits, outside that update, for up to
    /// [`CONTROL_PENDING_MAX`]. Control requests are served one at a time,
    /// so keep that short. Default: `None`.
    fn control(
        &self,
        _verb: &str,
        _args: &Json,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<ControlAnswer> {
        None
    }
}

/// How long the suite waits for a [`ControlAnswer::Pending`] task before it
/// answers the verb with a timeout (#2327): less than a control client's
/// own read timeout (60 s), so the client reads the suite's answer.
pub const CONTROL_PENDING_MAX: std::time::Duration = std::time::Duration::from_secs(50);

/// A control verb's answer (#2327): now, or from a task the suite awaits.
#[non_exhaustive]
pub enum ControlAnswer {
    /// The answer: the reply's JSON, or the error the client sees.
    Ready(Result<Json, String>),
    /// A task that answers later, run on the suite's foreground executor
    /// (`cx.spawn`): the suite awaits it outside its own update.
    Pending(Task<Result<Json, String>>),
}

impl From<Result<Json, String>> for ControlAnswer {
    fn from(result: Result<Json, String>) -> Self {
        ControlAnswer::Ready(result)
    }
}

/// One control verb of a [`ControlNamespace`] and the MCP tool `suite --mcp`
/// lists for it (#2327).
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct ControlTool {
    /// The verb within its namespace: lowercase letters, digits, `.` and
    /// `-`, starting with a letter or digit (`messages.list`). The wire verb
    /// is `<namespace>.<verb>`, the tool `<namespace>_<verb>` with `.` and
    /// `-` as `_` (`mail_messages_list`), at most 64 characters.
    pub verb: String,
    /// What the tool does, as the MCP client shows it to the model.
    pub description: String,
    /// The arguments' JSON Schema: an object schema (`{"type":"object",
    /// "properties":{…},"required":[…]}`). The suite adds its own `tab`
    /// and `target`.
    pub input_schema: Json,
    /// The tool changes nothing: MCP's `readOnlyHint`.
    pub read_only: bool,
    /// The tool deletes, sends, posts, accepts or declines something, so a
    /// client asks before it runs it: MCP's `destructiveHint`.
    pub destructive: bool,
}

impl ControlTool {
    /// A tool that writes and destroys nothing; see [`Self::read_only`] and
    /// [`Self::destructive`].
    pub fn new(
        verb: impl Into<String>,
        description: impl Into<String>,
        input_schema: Json,
    ) -> Self {
        ControlTool {
            verb: verb.into(),
            description: description.into(),
            input_schema,
            read_only: false,
            destructive: false,
        }
    }
    /// Marks the tool as one that only reads.
    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self.destructive = false;
        self
    }
    /// Marks the tool as one that deletes, sends, posts, accepts or
    /// declines.
    pub fn destructive(mut self) -> Self {
        self.destructive = true;
        self.read_only = false;
        self
    }
}

/// A tab-less control verb's handler: the verb within the namespace, its
/// arguments, and the window the request was routed to.
pub type ControlHandler = Arc<dyn Fn(&str, &Json, &mut Window, &mut App) -> ControlAnswer>;

/// An extension's control verbs, served on the suite's own control server
/// as `<namespace>.<verb>` and listed by `suite --mcp` as
/// `<namespace>_<verb>` tools (#2327).
///
/// A call names a tab with `tab` (an index, or a title or path substring)
/// of one of [`Self::kinds`], and the surface's [`TabSurface::control`]
/// answers. Without `tab`, the active tab answers when it is of one of
/// those kinds; otherwise [`Self::app`] does, when the namespace has one,
/// and else the call fails with "no `<namespace>` tab is open".
#[non_exhaustive]
#[derive(Clone)]
pub struct ControlNamespace {
    /// Lowercase ASCII letters and digits, starting with a letter, and
    /// none of the suite's own namespaces or verb prefixes (`suite`, `word`,
    /// `sheet`, `project`, `doc`, `cell`, ...): a namespace that is not, or
    /// repeats an earlier one, is left out, said on stderr and in the crash
    /// log as a tab kind that does not load is.
    pub namespace: String,
    /// The tab kinds whose surfaces answer it: `"mail"` for the Mail tab,
    /// or an [`ExtKind`] id. May be empty for a namespace of tab-less verbs.
    pub kinds: Vec<String>,
    /// Its verbs and their tools.
    pub tools: Vec<ControlTool>,
    /// The verbs that need no tab, or answer without one.
    pub app: Option<ControlHandler>,
}

impl ControlNamespace {
    /// A namespace of `tools`, answered by no tab kind and no app handler
    /// until [`Self::kinds`] or [`Self::app`] gives one.
    pub fn new(namespace: impl Into<String>, tools: Vec<ControlTool>) -> Self {
        ControlNamespace {
            namespace: namespace.into(),
            kinds: Vec::new(),
            tools,
            app: None,
        }
    }
    /// The tab kinds whose surfaces answer it.
    pub fn kinds<S: Into<String>>(mut self, kinds: impl IntoIterator<Item = S>) -> Self {
        self.kinds = kinds.into_iter().map(Into::into).collect();
        self
    }
    /// The handler of its tab-less verbs.
    pub fn app(
        mut self,
        handler: impl Fn(&str, &Json, &mut Window, &mut App) -> ControlAnswer + 'static,
    ) -> Self {
        self.app = Some(Arc::new(handler));
        self
    }
}

/// Where a [`BackstagePage`]'s rail entry goes (#1923).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackstageGroup {
    /// Right after Back, ahead of the suite's items (Outlook's Info).
    #[default]
    Top,
    /// After the suite's Account, before Close (Outlook's Options).
    Bottom,
}

/// A page an extension tab adds to the suite's File backstage (#1923): its
/// rail entry (`label`, an optional `icon` drawn as a mask in the rail's
/// ink, as ribbon icons are, and its `group`) and the `view` drawn as the
/// page's body while the entry is selected. `id` names it: stable, unique
/// among the tab's pages.
#[non_exhaustive]
#[derive(Clone)]
pub struct BackstagePage {
    pub id: String,
    pub label: String,
    pub icon: Option<RibbonIcon>,
    pub group: BackstageGroup,
    pub view: AnyView,
}

impl BackstagePage {
    /// A [`BackstageGroup::Top`] page with no icon.
    pub fn new(id: impl Into<String>, label: impl Into<String>, view: impl Into<AnyView>) -> Self {
        BackstagePage {
            id: id.into(),
            label: label.into(),
            icon: None,
            group: BackstageGroup::Top,
            view: view.into(),
        }
    }
    pub fn icon(mut self, icon: RibbonIcon) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn group(mut self, group: BackstageGroup) -> Self {
        self.group = group;
        self
    }
}

/// An extension's ribbon (#1870): its tabs after the suite's File, left to
/// right.
#[non_exhaustive]
#[derive(Clone, Debug, Default)]
pub struct Ribbon {
    pub tabs: Vec<RibbonTab>,
}

impl Ribbon {
    pub fn new(tabs: Vec<RibbonTab>) -> Self {
        Ribbon { tabs }
    }
}

/// One ribbon tab: its name, its KeyTip (Alt, then this; empty for none;
/// one starting with `F` is dropped, as File's `F` would take it first) and
/// its groups. A tab with no control is not drawn.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct RibbonTab {
    pub name: String,
    pub key_tip: String,
    pub groups: Vec<RibbonGroup>,
}

impl RibbonTab {
    pub fn new(
        name: impl Into<String>,
        key_tip: impl Into<String>,
        groups: Vec<RibbonGroup>,
    ) -> Self {
        RibbonTab {
            name: name.into(),
            key_tip: key_tip.into(),
            groups,
        }
    }
}

/// A titled group of controls. As the window narrows, groups of the lowest
/// `priority` drop their labels and then collapse into a button whose
/// flyout holds the group, as the suite's own do (default 50; the suite's
/// own run 0 to 200).
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct RibbonGroup {
    pub title: String,
    pub priority: u8,
    pub controls: Vec<RibbonControl>,
}

impl RibbonGroup {
    pub fn new(title: impl Into<String>, controls: Vec<RibbonControl>) -> Self {
        RibbonGroup {
            title: title.into(),
            priority: 50,
            controls,
        }
    }
    pub fn priority(mut self, priority: u8) -> Self {
        self.priority = priority;
        self
    }
}

/// A control in a group.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub enum RibbonControl {
    /// A large button: the icon over the label.
    Large(RibbonCommand),
    /// Small buttons (icon and label) stacked three to a column; more go
    /// on to the next column.
    Small(Vec<RibbonCommand>),
    /// A small button drawn pressed while its command is `checked`.
    Toggle(RibbonCommand),
    /// A large button whose lower half opens a menu.
    Split(RibbonSplit),
    /// A large button that opens a menu.
    Dropdown(RibbonDropdown),
    /// A row of tiles, each a command; the `checked` one is drawn selected.
    Gallery(RibbonGallery),
}

/// [`RibbonControl::Split`]: `primary` runs on the upper half, `menu` lists
/// the commands the lower half opens.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct RibbonSplit {
    pub primary: RibbonCommand,
    pub menu: Vec<RibbonCommand>,
}

impl RibbonSplit {
    pub fn new(primary: RibbonCommand, menu: Vec<RibbonCommand>) -> Self {
        RibbonSplit { primary, menu }
    }
}

/// [`RibbonControl::Dropdown`]: `command` names the button (its id is never
/// run), `items` the menu it opens.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct RibbonDropdown {
    pub command: RibbonCommand,
    pub items: Vec<RibbonCommand>,
}

impl RibbonDropdown {
    pub fn new(command: RibbonCommand, items: Vec<RibbonCommand>) -> Self {
        RibbonDropdown { command, items }
    }
}

/// [`RibbonControl::Gallery`]: tiles showing each item's label. `key_tip`
/// opens it whole in a flyout.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct RibbonGallery {
    pub id: String,
    pub tip: String,
    pub key_tip: String,
    pub items: Vec<RibbonCommand>,
}

impl RibbonGallery {
    pub fn new(id: impl Into<String>, items: Vec<RibbonCommand>) -> Self {
        RibbonGallery {
            id: id.into(),
            tip: String::new(),
            key_tip: String::new(),
            items,
        }
    }
    pub fn tip(mut self, tip: impl Into<String>) -> Self {
        self.tip = tip.into();
        self
    }
    pub fn key_tip(mut self, key_tip: impl Into<String>) -> Self {
        self.key_tip = key_tip.into();
        self
    }
}

/// A command: what [`TabSurface::ribbon_action`] receives (`id`) and how it
/// is drawn. Enabled and not checked unless set. A small button's label
/// over 24 characters is cut with an ellipsis, its full text the tooltip.
#[non_exhaustive]
#[derive(Clone, Debug)]
pub struct RibbonCommand {
    pub id: String,
    pub label: String,
    pub icon: Option<RibbonIcon>,
    /// The tooltip; empty shows the label.
    pub tip: String,
    /// Alt, the tab's KeyTip, then this; empty for none.
    pub key_tip: String,
    pub enabled: bool,
    pub checked: bool,
}

impl RibbonCommand {
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        RibbonCommand {
            id: id.into(),
            label: label.into(),
            icon: None,
            tip: String::new(),
            key_tip: String::new(),
            enabled: true,
            checked: false,
        }
    }
    pub fn icon(mut self, icon: RibbonIcon) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn tip(mut self, tip: impl Into<String>) -> Self {
        self.tip = tip.into();
        self
    }
    pub fn key_tip(mut self, key_tip: impl Into<String>) -> Self {
        self.key_tip = key_tip.into();
        self
    }
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }
}

/// A command's icon: SVG source, drawn as a mask in the ribbon's ink (its
/// shapes' colours are not used), as the suite's own Fluent icons are. Each
/// distinct icon is kept for the life of the process.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RibbonIcon(Arc<[u8]>);

impl RibbonIcon {
    pub fn svg(source: impl Into<Arc<[u8]>>) -> Self {
        RibbonIcon(source.into())
    }
    pub fn source(&self) -> &[u8] {
        &self.0
    }
}

/// The suite's theme now (#1870): light or dark and its colour tokens, so an
/// extension's body can match the suite around it.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SuiteTheme {
    pub dark: bool,
    /// The window and document background.
    pub background: Hsla,
    /// The ribbon's and the tab strip's panel.
    pub panel: Hsla,
    pub border: Hsla,
    /// The tab's accent: the Mail tabs' from [`suite_theme`], a further
    /// kind's own ([`ExtKind::accent`]) as its tabs are told it (#2253).
    pub accent: Hsla,
    pub text: Hsla,
    pub muted_text: Hsla,
    pub selection: Hsla,
}

/// The suite's theme now (see [`SuiteTheme`]).
pub fn suite_theme(cx: &App) -> SuiteTheme {
    crate::ext_ribbon::suite_theme(cx)
}

/// Tells the suite the ribbon a surface describes changed: every window
/// reads [`TabSurface::ribbon`] again before it next draws. Needs no window,
/// so a model or a background task may call it; it never calls back into
/// the surface before it returns.
pub fn ribbon_changed(cx: &mut App) {
    cx.default_global::<RibbonGeneration>().0 += 1;
    cx.refresh_windows();
}

/// How many times [`ribbon_changed`] was called: a cached ribbon read at an
/// older one is read again.
#[derive(Default)]
struct RibbonGeneration(u64);

impl Global for RibbonGeneration {}

pub(crate) fn ribbon_generation(cx: &App) -> u64 {
    cx.try_global::<RibbonGeneration>().map_or(0, |g| g.0)
}

/// Makes the surface of a new tab of one kind. An error is said on the tab's
/// status line and the tab keeps the placeholder.
pub type Factory = Rc<dyn Fn(&mut App) -> Result<Box<dyn TabSurface>, String>>;

/// A further extension tab kind (#2253), besides Mail: a File > New card
/// that opens a tab drawn by `factory`'s surface, exactly as a Mail tab is
/// (its ribbon, File pages, [`CloseTab`], [`ShowBackstagePage`], tearing off
/// and View > Window > New Window). Its tabs are saved in the session by
/// `id` and restored with it. A build that does not register `id`, or one
/// where the user switched it off in Settings (#2328), holds such a tab's
/// session row instead (no tab is made) and writes it back, so a build that
/// has it on restores it.
///
/// `id` is stable (the session holds it): lowercase ASCII letters, digits,
/// `.`, `_` and `-`, and none of the suite's own kinds (`docx`, `xlsx`,
/// `project`, `mail`, `look`, `help`, `pdf`). A kind whose id is not, or
/// repeats an earlier kind's, is left out, said on stderr and in the crash
/// log as a plugin that does not load is.
#[non_exhaustive]
#[derive(Clone)]
pub struct ExtKind {
    /// Stable, saved in the session.
    pub id: String,
    /// The File > New card's name.
    pub name: String,
    /// The File > New card's subtitle.
    pub sub: String,
    /// A new tab's title; the surface's [`TabSurface::title`] wins.
    pub title: String,
    /// The tab chip's and the card's icon, drawn as a mask in their ink,
    /// as a ribbon icon is. `None` draws a generic glyph.
    pub icon: Option<RibbonIcon>,
    /// The accent of its tabs' chrome (the File button, the title label's
    /// tab) and the [`SuiteTheme::accent`] its surfaces are told, as
    /// `0xRRGGBB` on the light and on the dark theme. `None` keeps the
    /// suite's brand, as Mail's tabs do.
    pub accent: Option<(u32, u32)>,
    /// Makes the surface of a new tab of this kind.
    pub factory: Factory,
    /// Its section in the suite's settings (#2328), below its Enabled
    /// switch. `None` draws the switch alone, titled with [`Self::name`].
    pub settings: Option<SettingsSection>,
}

impl ExtKind {
    /// A kind with no icon and the suite's brand accent.
    pub fn new(
        id: impl Into<String>,
        name: impl Into<String>,
        sub: impl Into<String>,
        title: impl Into<String>,
        factory: Factory,
    ) -> Self {
        ExtKind {
            id: id.into(),
            name: name.into(),
            sub: sub.into(),
            title: title.into(),
            icon: None,
            accent: None,
            factory,
            settings: None,
        }
    }
    pub fn icon(mut self, icon: RibbonIcon) -> Self {
        self.icon = Some(icon);
        self
    }
    /// `light` and `dark` as `0xRRGGBB`. Pick shades that hold white text at
    /// 4.5:1 (the File button's) and read on the theme's background at 3:1.
    pub fn accent(mut self, light: u32, dark: u32) -> Self {
        self.accent = Some((light, dark));
        self
    }
    /// Its section in the suite's settings (#2328).
    pub fn settings(mut self, section: SettingsSection) -> Self {
        self.settings = Some(section);
        self
    }
}

/// Makes the view of an extension's settings section (#2328).
pub type SettingsFactory = Rc<dyn Fn(&mut Window, &mut App) -> AnyView>;

/// An extension's section in the suite's settings (#2328): File's Settings,
/// after the suite's own, one per registered extension in registration
/// order (Mail, then each [`ExtKind`], then the format plugins). The suite
/// draws the title row (`label`, and `icon` as a mask in the text's ink)
/// and the Enabled switch, then the view `factory` makes, at its natural
/// height in the page's scrolling column.
///
/// The view is made once per window, the first time File's Settings is
/// drawn there (File's default page, which Info and Export fall back to
/// without a tab of theirs; never for the Start screen, New, Account or an
/// extension's own File page), whether or not the extension is on (off, the
/// suite dims it):
/// keep it light, and start no engine, sign-in or network for it. It is
/// there whether or not a tab of the extension is open, unlike a
/// [`TabSurface::backstage_pages`] page. The extension owns what it shows
/// and saves; [`suite_theme`] gives the suite's colours, and the suite
/// redraws the view when they change. Its id is the extension's: `mail` for
/// [`Extensions::mail_settings`], the kind's id for [`ExtKind::settings`].
#[non_exhaustive]
#[derive(Clone)]
pub struct SettingsSection {
    pub label: String,
    pub icon: Option<RibbonIcon>,
    pub factory: SettingsFactory,
}

impl SettingsSection {
    /// A section titled `label`, no icon, its view made by `factory`.
    pub fn new(
        label: impl Into<String>,
        factory: impl Fn(&mut Window, &mut App) -> AnyView + 'static,
    ) -> Self {
        SettingsSection {
            label: label.into(),
            icon: None,
            factory: Rc::new(factory),
        }
    }
    pub fn icon(mut self, icon: RibbonIcon) -> Self {
        self.icon = Some(icon);
        self
    }
}

/// Whether extension `id` is registered in this build and switched on in
/// the suite's settings (#2328): `mail` for Mail, an [`ExtKind`]'s id, or
/// `plugin:<key>` for a format plugin (its file name lower-cased, without
/// the library extension). False for an id this build does not register.
/// A host asks it to leave an off extension's own pieces out (its
/// [`ControlNamespace`], a tray, a background task). A format plugin's
/// switch takes effect when the suite next starts; this says the switch.
pub fn enabled(id: &str, cx: &App) -> bool {
    crate::ext_settings::enabled(id, cx)
}

/// What a build links in. Every field is optional.
#[derive(Default)]
pub struct Extensions {
    /// Draws Mail tabs (File > New > Mail, a restored Mail tab).
    pub mail: Option<Factory>,
    /// Mail's section in the suite's settings (#2328), below its Enabled
    /// switch; read only with [`Self::mail`]. `None` draws the switch alone.
    pub mail_settings: Option<SettingsSection>,
    /// Further tab kinds (#2253), their File > New cards after the suite's
    /// own, in this order.
    pub kinds: Vec<ExtKind>,
    /// Control verbs and MCP tools served on the suite's control server
    /// (#2327). Build `Extensions` with `..Default::default()`, so a field
    /// added later does not break the build.
    pub control: Vec<ControlNamespace>,
    /// The PDF engine (#2337): `docxy_pdf_engine::engine()`, from the
    /// `docxy-pdf-engine` crate at the same rev as this one. The suite's
    /// library never links PdfCraft (a Windows DLL exports at most 65,535
    /// symbols), so the host exe does and passes it here. `None`: no PDF
    /// view (a PDF tab says "this build has no PDF engine"), and Convert to
    /// editable document reads a PDF by its text alone.
    pub pdf: Option<&'static dyn PdfEngine>,
}

/// What an extension plugin (#2330) registers: a Rust library in the suite's
/// `plugins/` folder, opened at start, that calls [`export_plugin!`] with a
/// `fn(&mut Registrar)`. It takes what [`Extensions`] takes but the PDF engine
/// (the host exe's, [`Extensions::pdf`]), and the suite
/// adds it after what `main` passed: a Mail (only when neither `main` nor an
/// earlier plugin gave one: a second is left out, said on stderr and in the
/// crash log), further tab kinds and control namespaces (a repeated id or
/// name is left out, the line naming the plugin's file).
///
/// [`export_plugin!`]: crate::export_plugin
#[derive(Default)]
pub struct Registrar {
    pub(crate) mail: Option<Factory>,
    pub(crate) mail_settings: Option<SettingsSection>,
    pub(crate) kinds: Vec<ExtKind>,
    pub(crate) control: Vec<ControlNamespace>,
}

impl Registrar {
    /// Draws Mail tabs, as [`Extensions::mail`]; a second call replaces the
    /// first.
    pub fn mail(&mut self, factory: Factory) {
        self.mail = Some(factory);
    }
    /// Mail's settings section, as [`Extensions::mail_settings`]; read only
    /// with [`Self::mail`].
    pub fn mail_settings(&mut self, section: SettingsSection) {
        self.mail_settings = Some(section);
    }
    /// A further tab kind, as [`Extensions::kinds`] takes it; its
    /// [`ExtKind::settings`] is its settings section.
    pub fn kind(&mut self, kind: ExtKind) {
        self.kinds.push(kind);
    }
    /// Control verbs and MCP tools, as [`Extensions::control`] takes them.
    pub fn control(&mut self, namespace: ControlNamespace) {
        self.control.push(namespace);
    }
}

/// What a plugin's build id is made of (#2330): the suite package's version
/// and the rustc that built it, the docxy commit, and whether its tree had
/// changes. Two builds whose crates hash alike (same features, dependencies
/// and toolchain) but whose source differs have different commits; a
/// difference in the crate hashes already fails when the library is opened,
/// as every symbol name carries them. A tree with changes keeps its commit,
/// so two such development builds compare equal.
///
/// A `const`, evaluated where it is named: [`export_plugin!`] names
/// [`BUILD_ID_BYTES`], made of these, in the plugin, so the plugin holds the
/// id as it was when it was compiled, and the suite compares it with its own.
///
/// [`export_plugin!`]: crate::export_plugin
pub const BUILD_ID_PARTS: [&str; 3] = [
    env!("DOCXY_EXT_BUILD_BASE"),
    buildinfo::COMMIT,
    if buildinfo::DIRTY { "dirty" } else { "clean" },
];

/// What comes before the build id in a plugin's file (#2330). The loader
/// looks for it, the id and a NUL in the file's bytes before it opens the
/// file, so a plugin built for another suite never runs its initialisers.
pub const BUILD_ID_MARKER: &[u8] = b"docxy-ext-build-id:";

const BUILD_ID_SEP: &str = "; ";

/// The length of [`BUILD_ID_BYTES`]: the marker, the parts joined with
/// `"; "`, a NUL.
pub const BUILD_ID_BYTES_LEN: usize = BUILD_ID_MARKER.len()
    + BUILD_ID_PARTS[0].len()
    + BUILD_ID_PARTS[1].len()
    + BUILD_ID_PARTS[2].len()
    + 2 * BUILD_ID_SEP.len()
    + 1;

/// The build id as one run of bytes (#2330): [`BUILD_ID_MARKER`], the
/// [`BUILD_ID_PARTS`] joined with `"; "`, a NUL. [`export_plugin!`] keeps it
/// in the plugin as a `#[used]` static, where the loader finds it in the
/// file.
///
/// [`export_plugin!`]: crate::export_plugin
pub const BUILD_ID_BYTES: [u8; BUILD_ID_BYTES_LEN] = build_id_bytes();

const fn build_id_bytes() -> [u8; BUILD_ID_BYTES_LEN] {
    const fn put(out: &mut [u8; BUILD_ID_BYTES_LEN], at: usize, bytes: &[u8]) -> usize {
        let mut i = 0;
        while i < bytes.len() {
            out[at + i] = bytes[i];
            i += 1;
        }
        at + bytes.len()
    }
    let mut out = [0u8; BUILD_ID_BYTES_LEN];
    let mut at = put(&mut out, 0, BUILD_ID_MARKER);
    let mut i = 0;
    while i < BUILD_ID_PARTS.len() {
        if i > 0 {
            at = put(&mut out, at, BUILD_ID_SEP.as_bytes());
        }
        at = put(&mut out, at, BUILD_ID_PARTS[i].as_bytes());
        i += 1;
    }
    // The last byte stays 0: the NUL.
    assert!(at == BUILD_ID_BYTES_LEN - 1);
    out
}

/// A plugin's run (#2330): [`BUILD_ID_BYTES`] (marker, id, NUL), then the
/// plugin's package name and a NUL, `N` being [`BUILD_ID_BYTES_LEN`] +
/// `package.len()` + 1. [`export_plugin!`] keeps it as a `#[used]` static
/// with the plugin's own `CARGO_PKG_NAME`: the loader refuses a second file
/// of one package before it opens it.
///
/// [`export_plugin!`]: crate::export_plugin
pub const fn plugin_run<const N: usize>(package: &str) -> [u8; N] {
    let name = package.as_bytes();
    assert!(N == BUILD_ID_BYTES_LEN + name.len() + 1);
    let mut out = [0u8; N];
    let mut i = 0;
    while i < BUILD_ID_BYTES_LEN {
        out[i] = BUILD_ID_BYTES[i];
        i += 1;
    }
    let mut j = 0;
    while j < name.len() {
        out[BUILD_ID_BYTES_LEN + j] = name[j];
        j += 1;
    }
    // The last byte stays 0: the NUL.
    out
}

/// The id inside a [`BUILD_ID_BYTES`] or [`plugin_run`] run: past the
/// marker, before its NUL.
pub fn build_id_in(run: &[u8]) -> &[u8] {
    &run[BUILD_ID_MARKER.len()..BUILD_ID_BYTES_LEN - 1]
}

/// This suite's build id (#2330), which a plugin's must equal.
pub fn build_id() -> &'static str {
    static OWN: [u8; BUILD_ID_BYTES_LEN] = BUILD_ID_BYTES;
    std::str::from_utf8(build_id_in(&OWN)).expect("the build id's parts are str")
}

/// Exports an extension plugin's entry points (#2330): the build id it was
/// made against and its register function, `fn(&mut ext::Registrar)`. A
/// plugin crate is a Rust `dylib` that depends on `docxy-suite` (and gpui,
/// with no features of its own) and says `docxy_suite::export_plugin!(register);`
/// once.
#[macro_export]
macro_rules! export_plugin {
    ($register:path) => {
        /// The build this plugin was made against: a pointer to its bytes,
        /// their length through `len`. The `BUILD_ID_BYTES` this crate was
        /// compiled with, followed by its package name, kept as one run in
        /// the library's file, where the loader looks for both before it
        /// opens the file.
        ///
        /// # Safety
        /// `len` points to a writable `usize`.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn docxy_ext_build_id_v1(len: *mut usize) -> *const u8 {
            const PACKAGE: &str = ::core::env!("CARGO_PKG_NAME");
            #[used]
            static RUN: [u8; $crate::ext::BUILD_ID_BYTES_LEN + PACKAGE.len() + 1] =
                $crate::ext::plugin_run(PACKAGE);
            let id = $crate::ext::build_id_in(&RUN);
            // SAFETY: the caller passes a writable `usize`.
            unsafe { *len = id.len() };
            id.as_ptr()
        }

        /// Registers this plugin's extensions.
        #[unsafe(no_mangle)]
        pub fn docxy_ext_register_v1(registrar: &mut $crate::ext::Registrar) {
            $register(registrar)
        }
    };
}

/// The suite's theme as a tab of the registered kind `kind_id` is told it
/// (#2253): [`suite_theme`] with that kind's accent. An id no kind of this
/// build has gives [`suite_theme`].
pub fn suite_theme_for(kind_id: &str, cx: &App) -> SuiteTheme {
    crate::ext_ribbon::suite_theme_with(crate::ext_kinds::accent_of(kind_id, cx), cx)
}

pub(crate) struct Installed {
    pub(crate) mail: Option<Factory>,
    /// Mail's settings section (#2328), its icon registered; only with a
    /// Mail factory.
    pub(crate) mail_settings: Option<crate::ext_settings::Section>,
    pub(crate) kinds: Vec<crate::ext_kinds::Registered>,
    pub(crate) control: Vec<ControlNamespace>,
    /// What [`install`] left out of the extension plugins' registrations
    /// (#2330): the plugin's file name and the line said for it.
    pub(crate) plugin_left_out: Vec<(String, String)>,
}

impl Global for Installed {}

/// Installs `extensions` in this App (a gpui global, so each App, a test's
/// among them, has its own); what it left out (a tab
/// kind with a bad or repeated id, a control namespace that is not
/// valid, #2327) comes back, one line each, for `run` to say. `origins`
/// names the extension plugin (#2330) each kind and namespace came from, by
/// position; past its end, or `None`, is `main`'s.
pub(crate) fn install(
    cx: &mut App,
    extensions: Extensions,
    origins: &crate::ext_plugins::Origins,
) -> Vec<String> {
    let from = |list: &[Option<String>], i: usize| list.get(i).cloned().flatten();
    let kinds = extensions
        .kinds
        .into_iter()
        .enumerate()
        .map(|(i, k)| (from(&origins.kinds, i), k))
        .collect();
    let (kinds, mut errors) = crate::ext_kinds::validate_from(kinds);
    let control = extensions
        .control
        .into_iter()
        .enumerate()
        .map(|(i, n)| (from(&origins.control, i), n))
        .collect();
    let (control, control_errors) = crate::control_tools::validate_namespaces_from(control);
    errors.extend(control_errors);
    // A plugin's left out, kept for app-info's `extensions` too (#2330).
    let plugin_left_out = errors
        .iter()
        .filter_map(|(origin, e)| origin.clone().map(|f| (f, e.clone())))
        .collect();
    let errors = errors.into_iter().map(|(_, e)| e).collect();
    let mail_settings = extensions
        .mail
        .as_ref()
        .and(extensions.mail_settings)
        .map(crate::ext_settings::Section::from_ext);
    cx.set_global(Installed {
        mail: extensions.mail,
        mail_settings,
        kinds,
        control,
        plugin_left_out,
    });
    errors
}

/// What this App left out of the extension plugins' registrations (#2330):
/// each line with the plugin's file name.
pub(crate) fn plugin_left_out(cx: &App) -> &[(String, String)] {
    cx.try_global::<Installed>()
        .map_or(&[], |i| i.plugin_left_out.as_slice())
}

/// The control namespaces this App installed (#2327).
pub(crate) fn control_namespaces(cx: &App) -> &[ControlNamespace] {
    cx.try_global::<Installed>()
        .map_or(&[], |i| i.control.as_slice())
}

/// Whether this App has a Mail extension, switched on or not (#2328).
pub(crate) fn mail_registered(cx: &App) -> bool {
    cx.try_global::<Installed>()
        .is_some_and(|i| i.mail.is_some())
}

/// A new Mail surface, when an extension draws Mail and it is on (#2328):
/// `None` without one, or while it is off.
pub(crate) fn new_mail(cx: &mut App) -> Option<Result<Box<dyn TabSurface>, String>> {
    if !crate::ext_settings::enabled(crate::ext_settings::MAIL_ID, cx) {
        return None;
    }
    let factory = cx.try_global::<Installed>()?.mail.clone()?;
    Some(factory(cx))
}
