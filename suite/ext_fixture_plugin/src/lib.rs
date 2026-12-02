//! A test extension plugin (#2330): one tab kind, `plugin-fixture`, with a
//! settings section, through the public `docxy_suite::ext` API only. Copied
//! into the suite's `plugins/` folder, it adds the kind's File > New card and
//! its section in File > Settings; removed, neither is there.

use docxy_suite::ext::{ExtKind, Registrar, SettingsSection, TabSurface};
use gpui::{
    AnyView, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Styled as _, Window, div,
};
use std::rc::Rc;

/// The kind's id.
pub const KIND_ID: &str = "plugin-fixture";

/// The tab's body: one line of text.
struct Body {
    focus: FocusHandle,
}

impl Render for Body {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .track_focus(&self.focus)
            .size_full()
            .p_4()
            .child("Drawn by the plugin-fixture extension plugin.")
    }
}

struct Surface {
    body: Entity<Body>,
}

impl TabSurface for Surface {
    fn view(&self) -> AnyView {
        self.body.clone().into()
    }
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.body.read(cx).focus.clone()
    }
}

/// The settings section's view.
struct Options;

impl Render for Options {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div().child("Plugin Fixture Options: set by the extension plugin.")
    }
}

fn register(registrar: &mut Registrar) {
    let factory = Rc::new(|cx: &mut App| {
        let body = cx.new(|cx| Body {
            focus: cx.focus_handle(),
        });
        Ok(Box::new(Surface { body }) as Box<dyn TabSurface>)
    });
    let settings = SettingsSection::new("Plugin Fixture Options", |_window, cx| {
        cx.new(|_| Options).into()
    });
    registrar.kind(
        ExtKind::new(
            KIND_ID,
            "Plugin Fixture",
            "Loaded from plugins/",
            "Plugin Fixture",
            factory,
        )
        .settings(settings),
    );
}

docxy_suite::export_plugin!(register);
