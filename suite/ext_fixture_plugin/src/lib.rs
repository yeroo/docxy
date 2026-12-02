//! A test extension plugin (#2330): one tab kind, `plugin-fixture`, with a
//! settings section, and a control namespace, `pluginfixture`, through the
//! public `docxy_suite::ext` API only. Copied into the suite's `plugins/`
//! folder, it adds the kind's File > New card, its section in File >
//! Settings and its verb; removed, none of them is there.
//!
//! `pluginfixture.read` on its tab answers the line the tab draws and how
//! many times it drew it, so a harness case sees the plugin's own code draw.

use docxy_suite::ext::{
    ControlAnswer, ControlNamespace, ControlTool, ExtKind, Json, Registrar, SettingsSection,
    TabSurface,
};
use gpui::{
    AnyView, App, AppContext as _, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Styled as _, Window, div,
};
use std::rc::Rc;

/// The kind's id.
pub const KIND_ID: &str = "plugin-fixture";

/// Its control namespace.
pub const NAMESPACE: &str = "pluginfixture";

/// The line its tab draws.
pub const TEXT: &str = "Drawn by the plugin-fixture extension plugin.";

/// The tab's body: one line of text, and how many times it was drawn.
struct Body {
    focus: FocusHandle,
    renders: u64,
}

impl Render for Body {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        self.renders += 1;
        div().track_focus(&self.focus).size_full().p_4().child(TEXT)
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
    fn control(
        &self,
        verb: &str,
        _args: &Json,
        _window: &mut Window,
        cx: &mut App,
    ) -> Option<ControlAnswer> {
        (verb == "read").then(|| {
            let renders = self.body.read(cx).renders;
            ControlAnswer::Ready(Ok(Json::obj(vec![
                ("text", Json::Str(TEXT.into())),
                ("renders", Json::Num(renders as f64)),
            ])))
        })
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
            renders: 0,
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
    let empty = Json::obj(vec![
        ("type", Json::Str("object".into())),
        ("properties", Json::obj(vec![])),
    ]);
    registrar.control(
        ControlNamespace::new(
            NAMESPACE,
            vec![
                ControlTool::new(
                    "read",
                    "The plugin fixture tab's line and how many times it drew it.",
                    empty,
                )
                .read_only(),
            ],
        )
        .kinds([KIND_ID]),
    );
}

docxy_suite::export_plugin!(register);
