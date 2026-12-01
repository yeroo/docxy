//! Extension settings (#2328): one section per registered extension in File's
//! Settings, after the suite's own rows, in registration order (Mail, then
//! each further tab kind, then each format plugin), each with an Enabled
//! switch the suite draws and saves on top, then the extension's contents: a
//! Rust extension's own view ([`ext::SettingsSection`]), a format plugin's
//! schema drawn by the suite (`yppx_settings_schema`).
//!
//! The ids: `mail`, a kind's id, `plugin:<key>` for a format plugin
//! ([`projcore::formats::plugin::plugin_key`]). A kind's id never holds `:`
//! (`ext_kinds::validate`), so the three never meet.
//!
//! What `session.json` keeps ([`Saved`]): the ids switched off (one this
//! build does not register stays, for the build that does) and the plugins'
//! values by key. The App's [`State`] holds them, read before the first
//! window, and the session rows of every extension that is off or that this
//! build does not register, held at restore before any tab is made
//! ([`split_held`]) and written back by every session write from any window
//! (`write_session_with`), so turning the extension on restores them. A held
//! row of an id this build does not register stays in the session for good.
//!
//! A Rust extension switched off has no File > New card, no new or restored
//! tab, and its factory is never called; turning one off with tabs of it
//! open asks first, then asks each tab ([`ext::TabSurface::may_close`]) and
//! closes them all, or none. A format plugin's switch takes effect when the
//! suite next starts (its formats are the process's, `project_formats`);
//! its values apply at once.

use crate::dialog::{ButtonRole, Control as Field, ControlKind, Dialog, DialogOwner, Value};
use crate::ext::{self, SettingsFactory};
use crate::{Docxy, Kind, PersistTab};
use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, Global, Hsla, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
    rgb,
};
use gpui_component::v_flex;
use projcore::json::Json as PJson;
use projcore::uiplugin::{SettingsField, SettingsKind, SettingsSchema};

/// Mail's id.
pub(crate) const MAIL_ID: &str = "mail";
/// The prefix of a format plugin's id: `plugin:<key>`.
pub(crate) const PLUGIN_PREFIX: &str = "plugin:";

/// The id of format plugin `key`.
pub(crate) fn plugin_id(key: &str) -> String {
    format!("{PLUGIN_PREFIX}{key}")
}

/// [`ext::SettingsSection`] as the suite keeps it: its icon registered as an
/// asset (`ext_ribbon::register_icon`).
#[derive(Clone)]
pub(crate) struct Section {
    pub(crate) label: String,
    pub(crate) icon: Option<&'static str>,
    pub(crate) factory: SettingsFactory,
}

impl Section {
    pub(crate) fn from_ext(s: ext::SettingsSection) -> Section {
        Section {
            label: s.label,
            icon: s.icon.as_ref().map(crate::ext_ribbon::register_icon),
            factory: s.factory,
        }
    }
}

/// What `session.json` keeps of the extension settings.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Saved {
    /// The ids switched off, in the order they were.
    pub(crate) off: Vec<String>,
    /// A format plugin's values by its key, then by field id.
    pub(crate) plugin_values: serde_json::Map<String, serde_json::Value>,
}

impl Saved {
    pub(crate) fn is_off(&self, id: &str) -> bool {
        self.off.iter().any(|o| o == id)
    }

    /// Switch `id` on or off; an id already so is left where it is.
    pub(crate) fn set_on(&mut self, id: &str, on: bool) {
        if on {
            self.off.retain(|o| o != id);
        } else if !self.is_off(id) {
            self.off.push(id.to_string());
        }
    }

    /// Plugin `key`'s saved values, as an object (empty without any).
    pub(crate) fn plugin_json(&self, key: &str) -> PJson {
        self.plugin_values
            .get(key)
            .map_or(PJson::Obj(Vec::new()), to_pjson)
    }
}

/// The extension settings `session.json` under `root` holds: none without a
/// file or one that does not parse. Read before the first window (the
/// format plugins' load needs it before the App exists).
pub(crate) fn saved_in(root: &std::path::Path) -> Saved {
    std::fs::read(crate::session_path_in(root))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<crate::Session>(&bytes).ok())
        .map_or_else(Saved::default, |s| Saved {
            off: s.extensions_off,
            plugin_values: s.plugin_settings,
        })
}

/// The App's extension settings: what is saved, and the session rows held.
#[derive(Default)]
pub(crate) struct State {
    pub(crate) saved: Saved,
    /// Session rows of extensions that are off or not registered, kept as
    /// they were read.
    pub(crate) held: Vec<PersistTab>,
}

impl Global for State {}

/// Sets the App's saved extension settings (`run`, before the first window).
pub(crate) fn install(cx: &mut App, saved: Saved) {
    cx.default_global::<State>().saved = saved;
}

fn state(cx: &App) -> Option<&State> {
    cx.try_global::<State>()
}

/// The saved extension settings now (none before [`install`]).
pub(crate) fn saved(cx: &App) -> Saved {
    state(cx).map(|s| s.saved.clone()).unwrap_or_default()
}

/// The session rows held now.
pub(crate) fn held(cx: &App) -> Vec<PersistTab> {
    state(cx).map(|s| s.held.clone()).unwrap_or_default()
}

/// Replaces the held rows (the first window's restore).
pub(crate) fn set_held(cx: &mut App, held: Vec<PersistTab>) {
    cx.default_global::<State>().held = held;
}

/// Takes the held rows of extension `id` out, in order.
fn take_held(cx: &mut App, id: &str) -> Vec<PersistTab> {
    let state = cx.default_global::<State>();
    let (taken, kept) = std::mem::take(&mut state.held)
        .into_iter()
        .partition(|t| row_ext_id(t) == Some(id));
    state.held = kept;
    taken
}

/// Whether `id` names an extension this App registers: Mail with a Mail
/// factory, a further kind, or a format plugin this process loaded.
pub(crate) fn registered(id: &str, cx: &App) -> bool {
    if id == MAIL_ID {
        return ext::mail_registered(cx);
    }
    if let Some(key) = id.strip_prefix(PLUGIN_PREFIX) {
        return crate::project_formats::global()
            .plugins
            .iter()
            .any(|p| p.key == key);
    }
    crate::ext_kinds::registered(cx)
        .iter()
        .any(|r| r.id.as_str() == id)
}

/// [`ext::enabled`]: registered, and not switched off.
pub(crate) fn enabled(id: &str, cx: &App) -> bool {
    let off = state(cx).is_some_and(|s| s.saved.is_off(id));
    enabled_in(registered(id, cx), off)
}

/// [`enabled`]'s rule: an extension is on only when this build registers it
/// and it is not switched off.
pub(crate) fn enabled_in(registered: bool, off: bool) -> bool {
    registered && !off
}

/// The extension a tab of kind `kind` belongs to: Mail's, a further
/// kind's; `None` for the suite's own.
pub(crate) fn tab_ext_id(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::Look => Some(MAIL_ID),
        Kind::Ext(id) => Some(id.as_str()),
        _ => None,
    }
}

/// The extension a session row belongs to: a further kind's id first (its
/// row is `kind: look` with `ext_kind`), then Mail's for any other `look`
/// row; `None` for the suite's own.
pub(crate) fn row_ext_id(t: &PersistTab) -> Option<&str> {
    match t.kind {
        Kind::Look => Some(t.ext_kind.as_deref().unwrap_or(MAIL_ID)),
        _ => None,
    }
}

/// Splits a session's rows into those restored as tabs and those held: a
/// row of an extension `on` does not name (off, or not registered). The
/// active index is remapped onto the kept rows: a held active row gives the
/// kept row before it, as a Help tab's place does (`session_active`).
pub(crate) fn split_held(
    tabs: Vec<PersistTab>,
    active: usize,
    on: impl Fn(&str) -> bool,
) -> (Vec<PersistTab>, usize, Vec<PersistTab>) {
    let mut kept = Vec::new();
    let mut held = Vec::new();
    let mut kept_active = None;
    for (i, t) in tabs.into_iter().enumerate() {
        let hold = row_ext_id(&t).is_some_and(|id| !on(id));
        if i == active {
            kept_active = Some(if hold {
                kept.len().saturating_sub(1)
            } else {
                kept.len()
            });
        }
        if hold {
            held.push(t);
        } else {
            kept.push(t);
        }
    }
    let active = kept_active
        .unwrap_or(active)
        .min(kept.len().saturating_sub(1));
    (kept, active, held)
}

/// What a section draws below its switch.
#[derive(Clone)]
pub(crate) enum Body {
    /// A Rust extension's own view, when it gives a section.
    View(Option<Section>),
    /// A format plugin: its key, its schema (none without the symbols or
    /// when they could not be read), and whether it loaded on, which its
    /// switch changes only at the next start.
    Plugin {
        key: String,
        schema: Option<SettingsSchema>,
        loaded_on: bool,
    },
}

/// One section of File's Settings.
#[derive(Clone)]
pub(crate) struct Row {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) icon: Option<&'static str>,
    pub(crate) body: Body,
}

/// The sections, in order: Mail (`mail` is `Some` with a Mail factory,
/// holding its section if it gives one), each kind, each plugin. Pure, so
/// the order and the empty default are unit tests.
pub(crate) fn rows_of(
    mail: Option<Option<&Section>>,
    kinds: &[crate::ext_kinds::Registered],
    plugins: &[projcore::formats::plugin::PluginInfo],
) -> Vec<Row> {
    let mut rows = Vec::new();
    if let Some(section) = mail {
        rows.push(Row {
            id: MAIL_ID.into(),
            label: section.map_or_else(|| "Mail".into(), |s| s.label.clone()),
            icon: section.and_then(|s| s.icon),
            body: Body::View(section.cloned()),
        });
    }
    for k in kinds {
        rows.push(Row {
            id: k.id.as_str().into(),
            label: k
                .settings
                .as_ref()
                .map_or_else(|| k.name.clone(), |s| s.label.clone()),
            icon: k.settings.as_ref().and_then(|s| s.icon).or(k.icon),
            body: Body::View(k.settings.clone()),
        });
    }
    for p in plugins {
        let label = p
            .settings
            .as_ref()
            .map(|s| s.label.trim())
            .filter(|l| !l.is_empty())
            .map_or_else(|| p.key.clone(), str::to_string);
        rows.push(Row {
            id: plugin_id(&p.key),
            label,
            icon: None,
            body: Body::Plugin {
                key: p.key.clone(),
                schema: p.settings.clone(),
                loaded_on: p.enabled,
            },
        });
    }
    rows
}

/// This App's sections ([`rows_of`]).
pub(crate) fn rows(cx: &App) -> Vec<Row> {
    let installed = cx.try_global::<ext::Installed>();
    let mail = installed
        .filter(|i| i.mail.is_some())
        .map(|i| i.mail_settings.as_ref());
    rows_of(
        mail,
        crate::ext_kinds::registered(cx),
        &crate::project_formats::global().plugins,
    )
}

/// A format plugin's switch differs from how it loaded: the change waits for
/// the next start.
pub(crate) fn restart_needed(row: &Row, saved: &Saved) -> bool {
    match &row.body {
        Body::Plugin { loaded_on, .. } => *loaded_on == saved.is_off(&row.id),
        Body::View(_) => false,
    }
}

/// The note under a format plugin's switch while [`restart_needed`].
pub(crate) const RESTART_NOTE: &str = "Takes effect when the suite next starts.";

fn to_pjson(v: &serde_json::Value) -> PJson {
    PJson::parse(&v.to_string()).unwrap_or_default()
}

fn from_pjson(v: &PJson) -> serde_json::Value {
    serde_json::from_str(&v.to_string()).unwrap_or(serde_json::Value::Null)
}

/// Field `field`'s value now: the saved one when valid, else its default.
pub(crate) fn field_value(saved: &Saved, key: &str, field: &SettingsField) -> PJson {
    field.value(saved.plugin_json(key).get(&field.id))
}

/// The values `yppx_settings_apply` gets for plugin `key` now.
pub(crate) fn plugin_values(saved: &Saved, key: &str, schema: &SettingsSchema) -> PJson {
    schema.values(&saved.plugin_json(key))
}

/// Saves `value` as plugin `key`'s field `field`.
fn store_value(saved: &mut Saved, key: &str, field: &str, value: &PJson) {
    let entry = saved
        .plugin_values
        .entry(key.to_string())
        .or_insert_with(|| serde_json::Value::Object(Default::default()));
    if !entry.is_object() {
        *entry = serde_json::Value::Object(Default::default());
    }
    if let serde_json::Value::Object(map) = entry {
        map.insert(field.to_string(), from_pjson(value));
    }
}

/// The value a click on field `f` gives after `now`: a checkbox flips, a
/// choice goes to the next (the first after the last), a number moves `by`
/// steps on its step grid (from `min`, or 0) within its range. `None` for text, which its dialog edits.
pub(crate) fn next_value(f: &SettingsField, now: &PJson, by: i32) -> Option<PJson> {
    match &f.kind {
        SettingsKind::Checkbox { .. } => Some(PJson::Bool(!now.as_bool().unwrap_or(false))),
        SettingsKind::Choice { choices, .. } => {
            let at = choices
                .iter()
                .position(|(id, _)| Some(id.as_str()) == now.as_str())
                .map_or(0, |i| (i + 1) % choices.len());
            Some(PJson::Str(choices[at].0.clone()))
        }
        SettingsKind::Number { min, max, step, .. } => {
            // On the step grid from `min` (or 0), so 0.1 steps give 0.3, not
            // 0.30000000000000004; past the last step it stops at the limit.
            let base = min.unwrap_or(0.0);
            // An off-grid value goes to the next grid point the way pressed.
            let at = (now.as_f64().unwrap_or(base) - base) / step;
            let k = if by >= 0 {
                (at + 1e-9).floor()
            } else {
                (at - 1e-9).ceil()
            } + f64::from(by);
            let mut n = round_to(base + k * step, decimals(*step).max(decimals(base)));
            if let Some(lo) = min {
                n = n.max(*lo);
            }
            if let Some(hi) = max {
                n = n.min(*hi);
            }
            Some(PJson::Num(n))
        }
        SettingsKind::Text { .. } => None,
    }
}

/// How many decimals `x` is written with (its shortest form), at most 15.
fn decimals(x: f64) -> i32 {
    let text = format!("{x}");
    text.split_once('.')
        .map_or(0, |(_, frac)| frac.len().min(15) as i32)
}

/// `x` rounded to `places` decimals, so a sum of steps carries no float
/// noise past the step's own precision.
fn round_to(x: f64, places: i32) -> f64 {
    let scale = 10f64.powi(places);
    (x * scale).round() / scale
}

/// A field's value as its row shows it: a choice's label, a number without
/// a needless `.0`, text as typed (`(none)` when empty).
pub(crate) fn shown(f: &SettingsField, v: &PJson) -> String {
    match (&f.kind, v) {
        (SettingsKind::Choice { choices, .. }, PJson::Str(s)) => choices
            .iter()
            .find(|(id, _)| id == s)
            .map_or_else(|| s.clone(), |(_, label)| label.clone()),
        (SettingsKind::Text { .. }, PJson::Str(s)) if s.is_empty() => "(none)".into(),
        (_, PJson::Str(s)) => s.clone(),
        (_, other) => other.to_string(),
    }
}

/// The probe and region name of the switch of extension `id`.
pub(crate) fn enabled_probe(id: &str) -> String {
    format!("bs-ext-enabled:{id}")
}

/// The probe and region name of plugin `key`'s field `field` (a number's
/// buttons add `:down` and `:up`).
pub(crate) fn field_probe(key: &str, field: &str) -> String {
    format!("bs-plugset:{key}:{field}")
}

/// Turning an extension off with `n` tabs of it open asks this first.
fn off_dialog(id: &'static str, label: &str, n: usize) -> Dialog {
    let tabs = if n == 1 {
        "Its open tab will close.".to_string()
    } else {
        format!("Its {n} open tabs will close.")
    };
    let mut d = Dialog::message(
        crate::dialog::catalog::EXT_OFF,
        "Turn off",
        format!("Turn off {label}? {tabs}"),
        &[("OK", ButtonRole::Accept), ("Cancel", ButtonRole::Cancel)],
        DialogOwner::ExtOff { id },
    );
    d.mark_opened();
    d
}

/// A format plugin's text field, edited in its own dialog.
fn text_dialog(key: &'static str, field: &'static str, label: &str, value: &str) -> Dialog {
    let mut d = Dialog::message(
        crate::dialog::catalog::PLUGIN_SETTING,
        label,
        String::new(),
        &[],
        DialogOwner::PluginSetting { key, field },
    );
    d.text = None;
    d.controls = vec![Field::new(
        "value",
        "Value:",
        ControlKind::Text,
        Value::Text(value.to_string()),
    )];
    d.buttons = crate::page_setup::ok_cancel();
    d.mark_opened();
    d
}

impl Docxy {
    /// This window's tabs of extension `id`, in tab order.
    fn tabs_of(&self, id: &str) -> Vec<usize> {
        self.tabs
            .iter()
            .enumerate()
            .filter(|(_, t)| tab_ext_id(t.kind) == Some(id))
            .map(|(i, _)| i)
            .collect()
    }

    /// How many tabs of extension `id` are open in every window.
    fn open_tabs_of(&self, id: &str, cx: &App) -> usize {
        let others: usize = crate::windows::entries_snapshot(cx)
            .into_iter()
            .filter(|(wid, _, _)| *wid != self.win_id)
            .filter_map(|(_, view, _)| view.upgrade())
            .map(|v| v.read(cx).tabs_of(id).len())
            .sum();
        self.tabs_of(id).len() + others
    }

    /// The Enabled switch of extension `id` was pressed: on applies at once
    /// (its card back, its held rows restored into this window); off with
    /// no tab of it open applies at once, with tabs it asks first
    /// ([`Self::ext_off_click`]). A format plugin's switch saves, and takes
    /// effect at the next start.
    pub(crate) fn toggle_extension(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let Some(row) = rows(cx).into_iter().find(|r| r.id == id) else {
            return Err(format!("no extension '{id}' is registered"));
        };
        let on = saved(cx).is_off(id);
        if on || matches!(row.body, Body::Plugin { .. }) {
            self.set_extension_on(id, on, cx);
            return Ok(());
        }
        match self.open_tabs_of(id, cx) {
            0 => self.set_extension_on(id, false, cx),
            n => {
                let id = crate::plugin_ui::intern(id);
                self.active_dialogs_mut()
                    .push(off_dialog(id, &row.label, n));
            }
        }
        cx.notify();
        Ok(())
    }

    /// Switch extension `id` on or off now, saved for the next start too.
    /// On restores its held rows into this window, as tabs at the end.
    fn set_extension_on(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        cx.default_global::<State>().saved.set_on(id, on);
        if on {
            let rows = take_held(cx, id);
            if !rows.is_empty() {
                let trusted = crate::trusted::TrustStore::load(&crate::config_root());
                for row in &rows {
                    let (tab, _) = crate::restore_tab_content(row, &trusted);
                    self.tabs.push(tab);
                }
            }
        }
        self.persist(cx);
        // Every window's New page and Settings follow.
        cx.refresh_windows();
    }

    /// A press on the turn-off question (#2328): `None` for any other
    /// dialog. OK asks every open tab of the extension, in every window,
    /// whether it may close (`TabSurface::may_close`); all agreeing, it
    /// closes them and switches the extension off; at the first refusal
    /// that tab comes to the front and nothing changes. Cancel changes
    /// nothing.
    pub(crate) fn ext_off_click(
        &mut self,
        button: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Result<(), String>> {
        let DialogOwner::ExtOff { id } = self.active_dialogs().and_then(|d| d.top())?.owner else {
            return None;
        };
        let mut accepted = false;
        let done = self.active_dialogs_mut().click(button, |_| {
            accepted = true;
            Ok(())
        });
        if done.is_err() || !accepted {
            return Some(done);
        }
        let others: Vec<_> = crate::windows::entries_snapshot(cx)
            .into_iter()
            .filter(|(wid, _, _)| *wid != self.win_id)
            .collect();
        let matches = move |k: Kind| tab_ext_id(k) == Some(id);
        // Ask every tab before closing any: this window's, then each
        // other's.
        if !self.ext_tabs_may_close(&matches, window, cx) {
            return Some(Ok(()));
        }
        for (_, view, handle) in &others {
            let agreed = handle
                .update(cx, |_, window, cx| {
                    view.update(cx, |this, cx| {
                        let agreed = this.ext_tabs_may_close(&matches, window, cx);
                        if !agreed {
                            window.activate_window();
                        }
                        agreed
                    })
                    .unwrap_or(true)
                })
                .unwrap_or(true);
            if !agreed {
                return Some(Ok(()));
            }
        }
        // Every window closes its tabs of it; one that keeps a tab all the
        // same leaves the extension on, a live surface of it being there.
        let mut all = self.close_ext_tabs(&matches, window, cx);
        for (_, view, handle) in &others {
            all &= handle
                .update(cx, |_, window, cx| {
                    view.update(cx, |this, cx| this.close_ext_tabs(&matches, window, cx))
                        .unwrap_or(true)
                })
                .unwrap_or(true);
        }
        if all {
            self.set_extension_on(id, false, cx);
        } else {
            self.set_status("Not turned off: a tab of it is still open");
            cx.notify();
        }
        Some(Ok(()))
    }

    /// A press on a format plugin's text field dialog: `None` for any other
    /// dialog. OK saves the typed value and applies it.
    pub(crate) fn plugin_setting_click(
        &mut self,
        button: &str,
        cx: &mut Context<Self>,
    ) -> Option<Result<(), String>> {
        let DialogOwner::PluginSetting { key, field } =
            self.active_dialogs().and_then(|d| d.top())?.owner
        else {
            return None;
        };
        let mut typed = None;
        let done = self.active_dialogs_mut().click(button, |d| {
            typed = Some(crate::page_setup::text_of(d, "value"));
            Ok(())
        });
        if let Some(text) = typed {
            if let Err(e) = self.set_plugin_value(key, field, PJson::Str(text), cx) {
                return Some(Err(e));
            }
        }
        Some(done)
    }

    /// Opens the dialog that edits format plugin `key`'s text field `field`.
    pub(crate) fn open_plugin_text(
        &mut self,
        key: &str,
        field: &str,
        cx: &App,
    ) -> Result<(), String> {
        let (f, saved) = plugin_field(key, field, cx)?;
        if !matches!(f.kind, SettingsKind::Text { .. }) {
            return Err(format!("{field} is not a text field"));
        }
        let now = field_value(&saved, key, &f);
        let now = now.as_str().unwrap_or_default();
        let d = text_dialog(
            crate::plugin_ui::intern(key),
            crate::plugin_ui::intern(field),
            &f.label,
            now,
        );
        self.active_dialogs_mut().push(d);
        Ok(())
    }

    /// A click on format plugin `key`'s field `field` (a number's `by`
    /// steps; 0 elsewhere): its next value, saved and applied. A text field
    /// opens its dialog.
    pub(crate) fn plugin_field_click(
        &mut self,
        key: &str,
        field: &str,
        by: i32,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (f, saved) = plugin_field(key, field, cx)?;
        let now = field_value(&saved, key, &f);
        match next_value(&f, &now, by) {
            Some(v) => self.set_plugin_value(key, field, v, cx),
            None => self.open_plugin_text(key, field, cx),
        }
    }

    /// Saves `value` as plugin `key`'s field `field` and, when the plugin
    /// loaded on, hands it every value now (`yppx_settings_apply`); a
    /// refusal is said on the status line, and the value stays saved.
    pub(crate) fn set_plugin_value(
        &mut self,
        key: &str,
        field: &str,
        value: PJson,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (f, _) = plugin_field(key, field, cx)?;
        if !f.accepts(&value) {
            return Err(format!("{value} is not a value {field} takes"));
        }
        let state = cx.default_global::<State>();
        store_value(&mut state.saved, key, field, &value);
        let saved = state.saved.clone();
        let formats = crate::project_formats::global();
        let loaded_on = formats.plugins.iter().any(|p| p.key == key && p.enabled);
        if loaded_on
            && let Some(settings) = formats.settings.iter().find(|s| s.key() == key)
            && let Err(why) = settings.apply(&plugin_values(&saved, key, settings.schema()))
        {
            // The plugin's message, named by its section's label.
            let label = rows(cx)
                .into_iter()
                .find(|r| r.id == plugin_id(key))
                .map_or_else(|| key.to_string(), |r| r.label);
            self.set_status(format!("{label}: settings not applied: {why}"));
        }
        self.persist(cx);
        cx.refresh_windows();
        Ok(())
    }

    /// Makes each Rust extension's settings view this window has not made
    /// yet, before File draws its Settings (the factory needs the window).
    pub(crate) fn ensure_ext_setting_views(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for row in rows(cx) {
            if let Body::View(Some(section)) = row.body
                && !self.ext_setting_views.contains_key(&row.id)
            {
                let view = (section.factory)(window, cx);
                self.ext_setting_views.insert(row.id, view);
            }
        }
    }

    /// The suite's theme changed: every settings view this window made is
    /// drawn again, reading [`ext::suite_theme`].
    pub(crate) fn notify_ext_setting_views(&self, cx: &mut App) {
        for v in self.ext_setting_views.values() {
            cx.notify(v.entity_id());
        }
    }

    /// File's Settings' extension sections, after the suite's rows: `None`
    /// without any registered extension, so `Extensions::default()` draws
    /// nothing.
    pub(crate) fn ext_settings_view(
        &self,
        fg: Hsla,
        dim: Hsla,
        sidebar: Hsla,
        check: &dyn Fn(bool) -> Div,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let rows = rows(cx);
        if rows.is_empty() {
            return None;
        }
        let saved = saved(cx);
        let mut col = v_flex().child(
            div()
                .text_size(px(13.))
                .text_color(rgb(crate::accent::text()))
                .mt_4()
                .child("Extensions"),
        );
        for row in rows {
            let on = !saved.is_off(&row.id);
            let restart = restart_needed(&row, &saved);
            let title = div()
                .flex()
                .items_center()
                .gap_2()
                .mt_3()
                .when_some(row.icon, |d, icon| d.child(crate::icon_svg(icon, 16., fg)))
                .child(
                    div()
                        .text_color(fg)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(row.label.clone()),
                );
            let id = row.id.clone();
            let switch = div()
                .id(SharedString::from(enabled_probe(&row.id)))
                .relative()
                .flex()
                .items_center()
                .gap_2()
                .py_1()
                .cursor_pointer()
                .rounded_sm()
                .hover(|d| d.bg(sidebar))
                .child(crate::probe(&self.probes, enabled_probe(&row.id)))
                .child(check(on))
                .child(div().text_color(fg).child("Enabled"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Err(e) = this.toggle_extension(&id, window, cx) {
                        this.set_status(e);
                    }
                }));
            let body = match &row.body {
                Body::View(_) => self
                    .ext_setting_views
                    .get(&row.id)
                    .map(|v| div().child(v.clone()).into_any_element()),
                Body::Plugin { key, schema, .. } => schema
                    .as_ref()
                    .map(|s| self.plugin_fields(key, s, &saved, fg, dim, sidebar, check, cx)),
            };
            col = col
                .child(title)
                .child(switch)
                .when(restart, |d| {
                    d.child(div().text_size(px(11.)).text_color(dim).child(RESTART_NOTE))
                })
                .when_some(body, |d, body| {
                    d.child(div().pl_6().when(!on, |d| d.opacity(0.5)).child(body))
                });
        }
        Some(col.into_any_element())
    }

    /// A format plugin's schema drawn: each group's title, then each field
    /// as a row (a checkbox; a choice that cycles on a click; a number with
    /// − and +; a text field with Edit...).
    #[allow(clippy::too_many_arguments)]
    fn plugin_fields(
        &self,
        key: &str,
        schema: &SettingsSchema,
        saved: &Saved,
        fg: Hsla,
        dim: Hsla,
        sidebar: Hsla,
        check: &dyn Fn(bool) -> Div,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let boxed = |text: String| {
            div()
                .px_2()
                .rounded(px(3.))
                .border_1()
                .border_color(crate::hsla_u(crate::accent::mark()))
                .text_color(fg)
                .child(text)
        };
        let row = |name: String| {
            div()
                .id(SharedString::from(name.clone()))
                .relative()
                .flex()
                .items_center()
                .gap_2()
                .py_1()
                .rounded_sm()
                .child(crate::probe(&self.probes, name))
        };
        let mut col = v_flex();
        // The saved values read once, not once per field each frame.
        let values = saved.plugin_json(key);
        for group in &schema.sections {
            if !group.title.is_empty() {
                col = col.child(div().text_color(dim).mt_1().child(group.title.clone()));
            }
            for f in &group.fields {
                let v = f.value(values.get(&f.id));
                let name = field_probe(key, &f.id);
                let (k, fid) = (key.to_string(), f.id.clone());
                let click = move |by: i32| {
                    let (k, fid) = (k.clone(), fid.clone());
                    move |this: &mut Docxy,
                          _: &ClickEvent,
                          _: &mut Window,
                          cx: &mut Context<Docxy>| {
                        if let Err(e) = this.plugin_field_click(&k, &fid, by, cx) {
                            this.set_status(e);
                        }
                        cx.notify();
                    }
                };
                let el = match &f.kind {
                    SettingsKind::Checkbox { .. } => row(name)
                        .cursor_pointer()
                        .hover(|d| d.bg(sidebar))
                        .child(check(v.as_bool().unwrap_or(false)))
                        .child(div().text_color(fg).child(f.label.clone()))
                        .on_click(cx.listener(click(0))),
                    SettingsKind::Choice { .. } | SettingsKind::Text { .. } => {
                        let text = matches!(f.kind, SettingsKind::Text { .. });
                        row(name)
                            .cursor_pointer()
                            .hover(|d| d.bg(sidebar))
                            .child(div().text_color(fg).child(format!("{}:", f.label)))
                            .child(boxed(shown(f, &v)))
                            .when(text, |d| d.child(div().text_color(fg).child("Edit...")))
                            .on_click(cx.listener(click(0)))
                    }
                    SettingsKind::Number { .. } => {
                        let base = name.clone();
                        let step = |dir: &str, glyph: &'static str, by: i32| {
                            let n = format!("{base}:{dir}");
                            div()
                                .id(SharedString::from(n.clone()))
                                .relative()
                                .px_2()
                                .rounded(px(3.))
                                .border_1()
                                .border_color(crate::hsla_u(crate::accent::chrome().mark))
                                .cursor_pointer()
                                .hover(|d| d.bg(sidebar))
                                .text_color(fg)
                                .child(crate::probe(&self.probes, n))
                                .child(glyph)
                                .on_click(cx.listener(click(by)))
                        };
                        row(name)
                            .child(div().text_color(fg).child(format!("{}:", f.label)))
                            .child(step("down", "\u{2212}", -1))
                            .child(boxed(shown(f, &v)))
                            .child(step("up", "+", 1))
                    }
                };
                col = col.child(el);
            }
        }
        col.into_any_element()
    }
}

/// Plugin `key`'s field `field` and the saved settings now.
fn plugin_field(key: &str, field: &str, cx: &App) -> Result<(SettingsField, Saved), String> {
    let schema = crate::project_formats::global()
        .plugins
        .iter()
        .find(|p| p.key == key)
        .ok_or_else(|| format!("no format plugin '{key}' is loaded"))?
        .settings
        .as_ref()
        .ok_or_else(|| format!("the format plugin '{key}' has no settings"))?;
    let f = schema
        .field(field)
        .ok_or_else(|| format!("the format plugin '{key}' has no setting '{field}'"))?
        .clone();
    Ok((f, saved(cx)))
}

#[cfg(test)]
mod tests;
