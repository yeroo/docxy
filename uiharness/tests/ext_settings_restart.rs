//! Desktop-only check of the extension settings across restarts (#2328):
//! the Enabled switches survive one, and a session's tab of an extension
//! that is off, or that the build does not register, is held (not restored,
//! not lost) and comes back once the extension is on again.
//! Run after building suite:
//! cargo test -p uiharness --test ext_settings_restart -- --ignored --nocapture
use ctlcore::json::Json;
use std::path::{Path, PathBuf};
use uiharness::{Driver, Run, launch};

fn call(driver: &Driver, verb: &str, args: &[(&str, Json)]) -> Json {
    driver.call(verb, Json::obj(args.to_vec())).unwrap()
}

/// The kinds of the tabs `tab-list` reports, in order.
fn kinds(driver: &Driver) -> Vec<String> {
    let list = call(driver, "tab-list", &[]);
    list.get("tabs")
        .and_then(Json::as_array)
        .unwrap()
        .iter()
        .map(|t| t.get_str("kind").unwrap_or_default().to_string())
        .collect()
}

/// Each section's id and whether it is on, from `ext-settings`.
fn switches(driver: &Driver) -> Vec<(String, bool)> {
    let reply = call(driver, "ext-settings", &[]);
    reply
        .get("sections")
        .and_then(Json::as_array)
        .unwrap()
        .iter()
        .map(|s| {
            (
                s.get_str("id").unwrap().to_string(),
                s.get("enabled").and_then(Json::as_bool).unwrap(),
            )
        })
        .collect()
}

fn held(driver: &Driver) -> Vec<String> {
    let reply = call(driver, "ext-settings", &[]);
    reply
        .get("held")
        .and_then(Json::as_array)
        .unwrap()
        .iter()
        .map(|h| h.as_str().unwrap().to_string())
        .collect()
}

/// Launch the suite on `sandbox`, with the test extension or without.
fn start(exe: &Path, sandbox: &Path, fixture: bool) -> (launch::Launched, Driver) {
    let marker = sandbox.join("docxy").join("ext-fixture");
    if fixture {
        launch::request_ext_fixture(sandbox, false).unwrap();
    } else {
        let _ = std::fs::remove_file(&marker);
    }
    let app = launch::launch(exe, sandbox).unwrap();
    let driver = Driver::connect(&app.ctl_dir(), None).unwrap();
    (app, driver)
}

#[test]
#[ignore = "requires a built suite and an interactive desktop"]
fn switches_survive_a_restart_and_held_tabs_come_back() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let run = Run::create(
        root.join("../target/ext-settings-restart-tests")
            .join(format!("{}-{stamp}", std::process::id())),
    )
    .unwrap();
    let sandbox = run.dir().join("sandbox");
    std::fs::create_dir_all(&sandbox).unwrap();
    let exe = launch::find_suite(None).unwrap();
    let session = sandbox.join("docxy").join("session.json");

    // 1. With the test extension: a Fixture tab beside the sample document.
    let (app, driver) = start(&exe, &sandbox, true);
    call(
        &driver,
        "backstage",
        &[("action", Json::Str("open".into()))],
    );
    call(
        &driver,
        "backstage-page",
        &[("page", Json::Str("new".into()))],
    );
    call(
        &driver,
        "new-card",
        &[("card", Json::Str("new-ext-card:fixture".into()))],
    );
    assert_eq!(kinds(&driver), ["docx", "fixture"]);
    app.shutdown(Some(&driver));
    drop(driver);

    // 2. A build that does not register it: the tab is held, not made, and
    //    no section is drawn; the session keeps the row.
    let (app, driver) = start(&exe, &sandbox, false);
    assert_eq!(kinds(&driver), ["docx"]);
    assert!(switches(&driver).is_empty());
    assert_eq!(held(&driver), ["fixture"]);
    app.shutdown(Some(&driver));
    drop(driver);
    let text = std::fs::read_to_string(&session).unwrap();
    assert!(text.contains("\"ext_kind\": \"fixture\""), "{text}");

    // 3. Registered again: the tab is back. Mail switched off (no Mail tab
    //    is open, so at once) is saved.
    let (app, driver) = start(&exe, &sandbox, true);
    assert_eq!(kinds(&driver), ["docx", "fixture"]);
    assert!(held(&driver).is_empty());
    call(
        &driver,
        "backstage",
        &[("action", Json::Str("open".into()))],
    );
    call(
        &driver,
        "ext-settings",
        &[
            ("action", Json::Str("toggle".into())),
            ("id", Json::Str("mail".into())),
        ],
    );
    assert_eq!(
        switches(&driver),
        [("mail".to_string(), false), ("fixture".to_string(), true)]
    );
    app.shutdown(Some(&driver));
    drop(driver);

    // 4. The Fixture switched off in the session while its tab was saved:
    //    the switches come back as saved, the tab is held, and no card.
    let text = std::fs::read_to_string(&session).unwrap();
    let Json::Obj(mut fields) = Json::parse(&text).unwrap() else {
        panic!("{text}");
    };
    let off = fields
        .iter_mut()
        .find(|(k, _)| k == "extensions_off")
        .unwrap();
    assert_eq!(off.1, Json::Arr(vec![Json::Str("mail".into())]), "{text}");
    off.1 = Json::Arr(vec![Json::Str("mail".into()), Json::Str("fixture".into())]);
    std::fs::write(&session, Json::Obj(fields).to_string()).unwrap();
    let (app, driver) = start(&exe, &sandbox, true);
    assert_eq!(
        switches(&driver),
        [("mail".to_string(), false), ("fixture".to_string(), false)]
    );
    assert_eq!(kinds(&driver), ["docx"]);
    assert_eq!(held(&driver), ["fixture"]);
    call(
        &driver,
        "backstage",
        &[("action", Json::Str("open".into()))],
    );
    call(
        &driver,
        "backstage-page",
        &[("page", Json::Str("new".into()))],
    );
    let cards = call(
        &driver,
        "backstage",
        &[("action", Json::Str("read".into()))],
    );
    let ids: Vec<&str> = cards
        .get("cards")
        .and_then(Json::as_array)
        .unwrap()
        .iter()
        .filter_map(|c| c.get_str("id"))
        .collect();
    assert_eq!(ids, ["new-doc-card", "new-xls-card", "new-project-card"]);
    // On again: its held tab is restored into this window.
    call(
        &driver,
        "backstage-page",
        &[("page", Json::Str("open".into()))],
    );
    call(
        &driver,
        "ext-settings",
        &[
            ("action", Json::Str("toggle".into())),
            ("id", Json::Str("fixture".into())),
        ],
    );
    assert_eq!(kinds(&driver), ["docx", "fixture"]);
    assert!(held(&driver).is_empty());
    app.shutdown(Some(&driver));
    drop(driver);

    // 5. As left: the Fixture tab and on, Mail off.
    let (app, driver) = start(&exe, &sandbox, true);
    assert_eq!(kinds(&driver), ["docx", "fixture"]);
    assert_eq!(
        switches(&driver),
        [("mail".to_string(), false), ("fixture".to_string(), true)]
    );
    app.shutdown(Some(&driver));
}
