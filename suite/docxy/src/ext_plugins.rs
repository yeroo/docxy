//! Extension plugins (#2330): Rust libraries in `<suite exe dir>/plugins/`,
//! opened at start, before the gpui App, that register further tab kinds
//! (and their settings sections) through [`ext::Registrar`].
//!
//! A plugin is a Rust `dylib` built in the suite's workspace, with the
//! suite's toolchain and features: it links this library (`docxy_suite`)
//! dynamically, so it shares gpui, the App and every global and `TypeId`
//! with the suite. It says `docxy_suite::export_plugin!(register)`, which
//! exports `docxy_ext_build_id_v1` and `docxy_ext_register_v1`.
//!
//! Feasibility stage (Stage A of #2330): enough to show the path works.
//! Every refusal is one line naming the file and why; nothing aborts.
//! Libraries are never unloaded: their code backs the views they made.

use crate::ext;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The variable a harness instance reads in place of the exe's own
/// `plugins/` folder, so a run can point the suite at a folder of its own.
pub(crate) const PLUGIN_DIR_ENV: &str = "DOCXY_EXT_PLUGIN_DIR";

/// What [`load_dir`] found.
#[derive(Default)]
pub(crate) struct Loaded {
    /// The kinds the plugins registered, in file-name order.
    pub(crate) kinds: Vec<ext::ExtKind>,
    /// One line per library loaded: its file, its kinds, how long it took.
    pub(crate) loaded: Vec<String>,
    /// One line per library refused.
    pub(crate) errors: Vec<String>,
    /// The whole folder: listing, opening, checking and registering.
    pub(crate) elapsed: Duration,
}

/// The folder plugins are read from: `<exe dir>/plugins`, or, in a harness
/// instance, [`PLUGIN_DIR_ENV`] when it is set.
pub(crate) fn folder(harness: bool) -> Option<PathBuf> {
    if harness {
        if let Some(dir) = std::env::var_os(PLUGIN_DIR_ENV).filter(|d| !d.is_empty()) {
            return Some(PathBuf::from(dir));
        }
    }
    let exe = std::env::current_exe().ok()?;
    Some(exe.parent()?.join("plugins"))
}

/// Whether `name` is an extension plugin's file name on this platform:
/// `docxy_ext_*` (`libdocxy_ext_*` too off Windows, cargo's own name) with
/// the platform's library extension.
pub(crate) fn is_plugin_file(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(std::env::consts::DLL_SUFFIX) else {
        return false;
    };
    stem.starts_with("docxy_ext_") || (!cfg!(windows) && stem.starts_with("libdocxy_ext_"))
}

/// Opens every plugin in `dir`, in file-name order, checks its build id
/// against `expected` and calls its register function. A missing folder is
/// no plugin, not an error.
pub(crate) fn load_dir(dir: &Path, expected: &str) -> Loaded {
    let start = Instant::now();
    let mut out = Loaded::default();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(is_plugin_file)
        })
        .collect();
    files.sort();
    for path in files {
        let one = Instant::now();
        match load_one(&path, expected) {
            Ok(kinds) => {
                let ids: Vec<&str> = kinds.iter().map(|k| k.id.as_str()).collect();
                out.loaded.push(format!(
                    "extension plugin loaded: {} (kinds: {}) in {:.2} ms",
                    path.display(),
                    ids.join(", "),
                    one.elapsed().as_secs_f64() * 1000.0
                ));
                out.kinds.extend(kinds);
            }
            Err(why) => out.errors.push(format!(
                "extension plugin not loaded: {}: {why}",
                path.display()
            )),
        }
    }
    out.elapsed = start.elapsed();
    out
}

type BuildIdFn = unsafe extern "C" fn(*mut usize) -> *const u8;
type RegisterFn = fn(&mut ext::Registrar);

/// One library: opened, its build id compared, its register function run
/// inside `catch_unwind`. Kept loaded for the life of the process.
fn load_one(path: &Path, expected: &str) -> Result<Vec<ext::ExtKind>, String> {
    let lib = open(path)?;
    // SAFETY: the symbol is `export_plugin!`'s, of this exact type; a
    // library without it is refused before anything else is called.
    let build_id = unsafe { lib.get::<BuildIdFn>(b"docxy_ext_build_id_v1") }
        .map_err(|e| format!("not an extension plugin (no build id): {e}"))?;
    let mut len = 0usize;
    // SAFETY: `len` is a writable usize; the answer is `len` bytes of the
    // plugin's static data, which stays loaded.
    let id = unsafe {
        let ptr = build_id(&mut len);
        std::slice::from_raw_parts(ptr, len)
    };
    let id = String::from_utf8_lossy(id);
    if id != expected {
        return Err(format!(
            "built for another suite build (plugin: {id}; suite: {expected})"
        ));
    }
    // SAFETY: the build ids match, so the plugin was built against this
    // suite and `Registrar` is the same type on both sides.
    let register = unsafe { lib.get::<RegisterFn>(b"docxy_ext_register_v1") }
        .map_err(|e| format!("no register function: {e}"))?;
    let register: RegisterFn = *register;
    let mut registrar = ext::Registrar::default();
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| register(&mut registrar)));
    // Leaked whatever happened: a panic may have left its code referenced.
    std::mem::forget(lib);
    ran.map_err(|p| {
        let why = p
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| p.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "a panic".to_string());
        format!("its register function panicked: {why}")
    })?;
    Ok(registrar.kinds)
}

/// Opens `path`: on Unix with every symbol resolved now and kept local, so a
/// plugin built against another suite fails here instead of on first call.
fn open(path: &Path) -> Result<libloading::Library, String> {
    #[cfg(unix)]
    let lib = {
        use libloading::os::unix::{Library, RTLD_LOCAL, RTLD_NOW};
        // SAFETY: loading runs the library's initialisers; a plugin is
        // trusted code the installer put beside the suite.
        unsafe { Library::open(Some(path), RTLD_NOW | RTLD_LOCAL) }.map(libloading::Library::from)
    };
    #[cfg(not(unix))]
    // SAFETY: as above.
    let lib = unsafe { libloading::Library::new(path) };
    lib.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_file_names_need_the_prefix_and_the_platform_extension() {
        let ext = std::env::consts::DLL_SUFFIX;
        assert!(is_plugin_file(&format!("docxy_ext_mail{ext}")));
        assert_eq!(
            is_plugin_file(&format!("libdocxy_ext_mail{ext}")),
            !cfg!(windows)
        );
        assert!(!is_plugin_file(&format!("docxy_mail{ext}")));
        assert!(!is_plugin_file("docxy_ext_mail.txt"));
        assert!(!is_plugin_file("docxy_ext_mail"));
    }

    #[test]
    fn a_missing_folder_loads_nothing_and_says_nothing() {
        let got = load_dir(Path::new("/nonexistent/docxy-ext-plugins"), "x");
        assert!(got.kinds.is_empty() && got.loaded.is_empty() && got.errors.is_empty());
    }

    #[test]
    fn a_file_that_is_no_library_is_refused_with_its_name() {
        let dir = std::env::temp_dir().join(format!("docxy-ext-garbage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("docxy_ext_garbage{}", std::env::consts::DLL_SUFFIX));
        std::fs::write(&file, b"not a library").unwrap();
        let got = load_dir(&dir, ext::PLUGIN_BUILD_ID);
        std::fs::remove_dir_all(&dir).ok();
        assert!(got.kinds.is_empty());
        assert_eq!(got.errors.len(), 1, "{:?}", got.errors);
        assert!(
            got.errors[0].contains("docxy_ext_garbage"),
            "{}",
            got.errors[0]
        );
    }
}
