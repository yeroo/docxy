//! The suite's extension-plugin loader (#2330) against the real fixture
//! plugin, the dylib this package builds. Here, not under `docxy/tests/`:
//! cargo builds a package's library before its integration tests, so the
//! fixture is always there when these run, beside the test exe in
//! `target/<profile>/deps/`.

use docxy_ext_fixture::{KIND_ID, NAMESPACE};
use docxy_suite::ext;
use docxy_suite::ext_plugins::{Loaded, load_dir};
use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
use std::path::{Path, PathBuf};

/// The fixture plugin cargo built for this test.
fn fixture() -> PathBuf {
    let exe = std::env::current_exe().expect("the test exe's path");
    let built = exe
        .parent()
        .expect("the test exe's folder")
        .join(format!("{DLL_PREFIX}docxy_ext_fixture{DLL_SUFFIX}"));
    assert!(
        built.is_file(),
        "the fixture plugin is not at {}: cargo builds it before this test",
        built.display()
    );
    built
}

/// An empty folder of this test's own, holding the fixture under each of
/// `names` (a plugin file name without the platform's extension).
fn folder(test: &str, names: &[&str]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("docxy-ext-plugins-{test}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let built = fixture();
    for name in names {
        std::fs::copy(&built, dir.join(format!("{name}{DLL_SUFFIX}"))).unwrap();
    }
    dir
}

fn load(dir: &Path, expected: &str) -> Loaded {
    let got = load_dir(dir, expected);
    let _ = std::fs::remove_dir_all(dir);
    got
}

#[test]
fn the_fixture_registers_its_kind_its_settings_section_and_its_namespace() {
    let dir = folder("load", &["docxy_ext_fixture"]);
    let got = load(&dir, &ext::build_id());
    assert!(got.errors.is_empty(), "{:?}", got.errors);
    assert_eq!(got.files.len(), 1);
    let file = &got.files[0];
    assert_eq!(file.file, format!("docxy_ext_fixture{DLL_SUFFIX}"));
    assert_eq!(file.kinds, [KIND_ID]);
    assert_eq!(file.namespaces, [NAMESPACE]);
    assert!(!file.mail);
    assert_eq!(file.sections, [KIND_ID]);
    assert!(file.reason.is_none());
    assert_eq!(got.registered.len(), 1);
    assert_eq!(got.registered[0].0, file.file);
    assert_eq!(got.loaded.len(), 1);
    assert!(
        got.loaded[0].contains("kinds: plugin-fixture"),
        "{}",
        got.loaded[0]
    );
}

#[test]
fn a_plugin_built_for_another_suite_build_is_skipped_with_both_ids() {
    let dir = folder("mismatch", &["docxy_ext_fixture"]);
    let got = load(
        &dir,
        "docxy-suite 0.0.0; rustc 0.0.0; another commit; clean",
    );
    assert!(got.registered.is_empty());
    assert_eq!(got.errors.len(), 1, "{:?}", got.errors);
    let e = &got.errors[0];
    assert!(e.contains("docxy_ext_fixture"), "{e}");
    assert!(e.contains("built for another suite build"), "{e}");
    assert!(e.contains(&ext::build_id()), "{e}");
    assert!(e.contains("another commit"), "{e}");
    assert!(got.files[0].reason.is_some());
}

#[test]
fn two_copies_load_twice_each_named_with_the_kind_it_registers() {
    // Two files, two inodes: the fixture runs no initialisers of its own and
    // the shared ones live in the one suite library, so loading it twice is
    // harmless; the second kind is the suite's to leave out (`ext_kinds`).
    let dir = folder("twice", &["docxy_ext_a", "docxy_ext_b"]);
    let got = load(&dir, &ext::build_id());
    assert!(got.errors.is_empty(), "{:?}", got.errors);
    let origins: Vec<&str> = got.registered.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(
        origins,
        [
            format!("docxy_ext_a{DLL_SUFFIX}"),
            format!("docxy_ext_b{DLL_SUFFIX}")
        ]
    );
}

#[test]
fn a_plugin_name_that_is_no_file_is_skipped_with_its_name() {
    // A dangling link: listed as a plugin, refused when opened.
    #[cfg(unix)]
    {
        let dir = folder("missing", &[]);
        std::os::unix::fs::symlink(
            dir.join("gone"),
            dir.join(format!("docxy_ext_gone{DLL_SUFFIX}")),
        )
        .unwrap();
        let got = load(&dir, &ext::build_id());
        assert!(got.registered.is_empty());
        assert_eq!(got.errors.len(), 1, "{:?}", got.errors);
        assert!(
            got.errors[0].contains("docxy_ext_gone"),
            "{}",
            got.errors[0]
        );
        assert_eq!(got.files.len(), 1);
        assert!(got.files[0].reason.is_some());
    }
}
