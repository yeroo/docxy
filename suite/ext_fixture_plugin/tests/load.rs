//! The suite's extension-plugin loader (#2330) against the real fixture
//! plugin, the dylib this package builds. Here, not under `docxy/tests/`:
//! cargo builds a package's library before its integration tests, so the
//! fixture is always there when these run, beside the test exe in
//! `target/<profile>/deps/`.
//!
//! Every library these tests open stays open for the life of the test
//! process, as in the suite; on Linux they check `/proc/self/maps` to tell
//! a file that was never opened from one that was.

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
        std::fs::copy(&built, plugin(&dir, name)).unwrap();
    }
    dir.canonicalize().unwrap()
}

fn plugin(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}{DLL_SUFFIX}"))
}

fn load(dir: &Path, expected: &str) -> Loaded {
    let got = load_dir(dir, expected);
    let _ = std::fs::remove_dir_all(dir);
    got
}

/// The fixture's bytes with one byte of its build id changed, in every run
/// of it (debuginfo keeps a copy of the static's): the plugin as a build
/// of another suite tree would be.
fn stale_fixture() -> (Vec<u8>, String) {
    let mut bytes = std::fs::read(fixture()).unwrap();
    let mut run = ext::BUILD_ID_MARKER.to_vec();
    run.extend_from_slice(ext::build_id().as_bytes());
    run.push(0);
    let runs: Vec<usize> = bytes
        .windows(run.len())
        .enumerate()
        .filter(|(_, w)| *w == run.as_slice())
        .map(|(at, _)| at)
        .collect();
    assert!(
        !runs.is_empty(),
        "the fixture's file holds its build id behind the marker"
    );
    // The id's last byte ("clean" / "dirty"): another tree.
    let last = run.len() - 2;
    let other = if run[last] == b'X' { b'Y' } else { b'X' };
    for at in &runs {
        bytes[at + last] = other;
    }
    let mut id = ext::build_id().as_bytes().to_vec();
    *id.last_mut().unwrap() = other;
    (bytes, String::from_utf8(id).unwrap())
}

/// Whether this process has `file` mapped (Linux only; `None` elsewhere).
fn mapped(file: &Path) -> Option<bool> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
    Some(maps.contains(file.to_str().unwrap()))
}

#[test]
fn the_fixture_registers_its_kind_its_settings_section_and_its_namespace() {
    let dir = folder("load", &["docxy_ext_fixture"]);
    let got = load(&dir, ext::build_id());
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
fn a_plugin_built_for_another_suite_build_is_refused_before_it_is_opened() {
    let dir = folder("stale", &[]);
    let (bytes, stale_id) = stale_fixture();
    let file = plugin(&dir, "docxy_ext_stale");
    std::fs::write(&file, bytes).unwrap();
    let got = load(&dir, ext::build_id());
    assert!(got.registered.is_empty());
    assert_eq!(got.errors.len(), 1, "{:?}", got.errors);
    let e = &got.errors[0];
    assert!(e.contains("docxy_ext_stale"), "{e}");
    assert!(
        e.contains(&format!(
            "built for another suite build (plugin: {stale_id}; suite: {})",
            ext::build_id()
        )),
        "{e}"
    );
    assert!(got.files[0].reason.is_some());
    // Never opened, so its initialisers never ran.
    assert_ne!(mapped(&file), Some(true));
}

#[test]
fn a_library_refused_after_it_is_opened_stays_open() {
    // A stale build whose file also holds the suite's id after its end: it
    // passes the check on its bytes, and its exported id, the stale one, is
    // refused once it is open. It is never closed: its initialisers ran.
    let dir = folder("opened", &[]);
    let (mut bytes, stale_id) = stale_fixture();
    bytes.extend_from_slice(&ext::BUILD_ID_BYTES);
    let file = plugin(&dir, "docxy_ext_opened");
    std::fs::write(&file, bytes).unwrap();
    let got = load(&dir, ext::build_id());
    assert!(got.registered.is_empty());
    assert_eq!(got.errors.len(), 1, "{:?}", got.errors);
    let e = &got.errors[0];
    assert!(
        e.contains(&format!(
            "built for another suite build (plugin: {stale_id}; suite: {})",
            ext::build_id()
        )),
        "{e}"
    );
    assert_ne!(mapped(&file), Some(false));
}

#[test]
fn an_identical_copy_is_skipped_as_the_same_library() {
    // `libdocxy_ext_x` beside `docxy_ext_x`, or a renamed copy: opened once.
    let dir = folder("same", &["docxy_ext_a", "docxy_ext_b"]);
    let second = plugin(&dir, "docxy_ext_b");
    let got = load(&dir, ext::build_id());
    let origins: Vec<&str> = got.registered.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(origins, [format!("docxy_ext_a{DLL_SUFFIX}")]);
    assert_eq!(got.errors.len(), 1, "{:?}", got.errors);
    assert!(
        got.errors[0].contains(&format!(
            "docxy_ext_b{DLL_SUFFIX}: the same library as docxy_ext_a{DLL_SUFFIX}"
        )),
        "{}",
        got.errors[0]
    );
    assert_eq!(
        got.files[1].reason.as_deref(),
        Some(format!("the same library as docxy_ext_a{DLL_SUFFIX}").as_str())
    );
    assert_ne!(mapped(&second), Some(true));
}

#[test]
fn two_different_files_with_one_kind_load_twice_each_named() {
    // Two builds of one plugin (here the fixture and a copy one byte longer):
    // both are opened; the fixture runs no initialisers of its own, and the
    // second kind is the suite's to leave out (`ext_kinds`).
    let dir = folder("twice", &["docxy_ext_a"]);
    let mut bytes = std::fs::read(fixture()).unwrap();
    bytes.push(0);
    std::fs::write(plugin(&dir, "docxy_ext_b"), bytes).unwrap();
    let got = load(&dir, ext::build_id());
    assert!(got.errors.is_empty(), "{:?}", got.errors);
    let origins: Vec<&str> = got.registered.iter().map(|(f, _)| f.as_str()).collect();
    assert_eq!(
        origins,
        [
            format!("docxy_ext_a{DLL_SUFFIX}"),
            format!("docxy_ext_b{DLL_SUFFIX}")
        ]
    );
    assert!(
        got.files.iter().all(|f| f.kinds == [KIND_ID]),
        "{:?}",
        got.files
    );
}

#[test]
fn a_plugin_name_that_is_no_file_is_skipped_with_its_name() {
    // A dangling link: listed as a plugin, refused when read.
    #[cfg(unix)]
    {
        let dir = folder("missing", &[]);
        std::os::unix::fs::symlink(dir.join("gone"), plugin(&dir, "docxy_ext_gone")).unwrap();
        let got = load(&dir, ext::build_id());
        assert!(got.registered.is_empty());
        assert_eq!(got.errors.len(), 1, "{:?}", got.errors);
        assert!(
            got.errors[0].contains("docxy_ext_gone") && got.errors[0].contains("cannot be read"),
            "{}",
            got.errors[0]
        );
        assert_eq!(got.files.len(), 1);
        assert!(got.files[0].reason.is_some());
    }
}
