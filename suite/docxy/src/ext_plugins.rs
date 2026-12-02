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
//! A library is opened only when its build id ([`ext::build_id`]) is the
//! suite's. Every refusal is one line naming the file and why; nothing
//! aborts. Libraries are never unloaded: their code backs the views they
//! made. On Unix a library's initialisers (gpui's `actions!`, any `#[ctor]`)
//! run when it is opened, before its id can be read.
//!
//! Public, but not part of the extension API: the fixture plugin's tests
//! load it through [`load_dir`].

use crate::ext;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// The variable a harness instance reads in place of the exe's own
/// `plugins/` folder, so a run can point the suite at a folder of its own.
pub(crate) const PLUGIN_DIR_ENV: &str = "DOCXY_EXT_PLUGIN_DIR";

/// What [`load_dir`] found.
#[derive(Default)]
pub struct Loaded {
    /// What each plugin registered, with its file name, in file-name order.
    pub registered: Vec<(String, ext::Registrar)>,
    /// Each plugin file, loaded or not, in file-name order: what app-info's
    /// `extensions` lists.
    pub files: Vec<PluginFile>,
    /// One line per library loaded: its file, its kinds, how long it took.
    pub loaded: Vec<String>,
    /// One line per library refused.
    pub errors: Vec<String>,
    /// The whole folder: listing, opening, checking and registering.
    pub elapsed: Duration,
}

/// One plugin file as app-info lists it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PluginFile {
    /// Its file name.
    pub file: String,
    /// The ids of the tab kinds it registered.
    pub kinds: Vec<String>,
    /// Those of them with a settings section.
    pub sections: Vec<String>,
    /// Whether it registered a Mail.
    pub mail: bool,
    /// The control namespaces it registered.
    pub namespaces: Vec<String>,
    /// Why it was not loaded; `None` when it was.
    pub reason: Option<String>,
}

impl PluginFile {
    fn of(file: String, registrar: &ext::Registrar) -> PluginFile {
        PluginFile {
            file,
            kinds: registrar.kinds.iter().map(|k| k.id.clone()).collect(),
            sections: registrar
                .kinds
                .iter()
                .filter(|k| k.settings.is_some())
                .map(|k| k.id.clone())
                .collect(),
            mail: registrar.mail.is_some(),
            namespaces: registrar
                .control
                .iter()
                .map(|n| n.namespace.clone())
                .collect(),
            reason: None,
        }
    }
}

static FILES: OnceLock<Vec<PluginFile>> = OnceLock::new();

/// Keeps what this process loaded, once, for app-info (`run` calls it before
/// the App starts).
pub(crate) fn set_files(files: Vec<PluginFile>) {
    let _ = FILES.set(files);
}

/// What this process loaded: none before [`set_files`].
pub(crate) fn files() -> &'static [PluginFile] {
    FILES.get().map_or(&[], Vec::as_slice)
}

/// Where each kind and control namespace of an [`ext::Extensions`] came
/// from, by position: `None` for `main`'s, a plugin's file name for its own.
/// Past the end of a list is `main`'s too (the harness's test extension is
/// added after the plugins').
#[derive(Default)]
pub(crate) struct Origins {
    pub(crate) kinds: Vec<Option<String>>,
    pub(crate) control: Vec<Option<String>>,
}

/// Adds what the plugins `registered` to `extensions`, after what `main`
/// passed, in file-name order. A plugin's Mail is taken only when there is
/// none yet; a second is left out, with a line saying so. Returns where each
/// kind and namespace came from, and those lines.
pub(crate) fn merge(
    extensions: &mut ext::Extensions,
    registered: Vec<(String, ext::Registrar)>,
) -> (Origins, Vec<String>) {
    let mut origins = Origins {
        kinds: vec![None; extensions.kinds.len()],
        control: vec![None; extensions.control.len()],
    };
    let mut errors = Vec::new();
    for (file, r) in registered {
        if let Some(mail) = r.mail {
            if extensions.mail.is_some() {
                errors.push(format!(
                    "extension plugin {file}: its Mail not loaded: the suite already has a Mail"
                ));
            } else {
                extensions.mail = Some(mail);
                extensions.mail_settings = r.mail_settings;
            }
        }
        for kind in r.kinds {
            extensions.kinds.push(kind);
            origins.kinds.push(Some(file.clone()));
        }
        for namespace in r.control {
            extensions.control.push(namespace);
            origins.control.push(Some(file.clone()));
        }
    }
    (origins, errors)
}

/// app-info's `extensions` (#2330): each plugin file of this process,
/// loaded (`{file, kinds, sections, mail, namespaces, left_out}`: `left_out`
/// the lines for what the suite did not take of it, a repeated kind id or
/// namespace) or not (`{file, reason}`).
pub(crate) fn app_info_json(cx: &gpui::App) -> ext::Json {
    use ext::Json;
    let strs = |v: &[String]| Json::Arr(v.iter().cloned().map(Json::Str).collect());
    let left_out = ext::plugin_left_out(cx);
    let entry = |f: &PluginFile| match &f.reason {
        Some(reason) => Json::obj(vec![
            ("file", Json::Str(f.file.clone())),
            ("reason", Json::Str(reason.clone())),
        ]),
        None => Json::obj(vec![
            ("file", Json::Str(f.file.clone())),
            ("kinds", strs(&f.kinds)),
            ("sections", strs(&f.sections)),
            ("mail", Json::Bool(f.mail)),
            ("namespaces", strs(&f.namespaces)),
            (
                "left_out",
                Json::Arr(
                    left_out
                        .iter()
                        .filter(|(file, _)| file == &f.file)
                        .map(|(_, line)| Json::Str(line.clone()))
                        .collect(),
                ),
            ),
        ]),
    };
    Json::Arr(files().iter().map(entry).collect())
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
pub fn is_plugin_file(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(std::env::consts::DLL_SUFFIX) else {
        return false;
    };
    stem.starts_with("docxy_ext_") || (!cfg!(windows) && stem.starts_with("libdocxy_ext_"))
}

/// Opens every plugin in `dir`, in file-name order, checks its build id
/// against `expected` (the suite's is [`ext::build_id`]) and calls its
/// register function. A missing folder is no plugin, not an error; a plugin
/// name that is no file (a dangling link) is one, said as any other.
pub fn load_dir(dir: &Path, expected: &str) -> Loaded {
    let start = Instant::now();
    let mut out = Loaded::default();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            !p.is_dir()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(is_plugin_file)
        })
        .collect();
    files.sort();
    for path in files {
        let one = Instant::now();
        let file = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        match load_one(&path, expected) {
            Ok(registrar) => {
                let listed = PluginFile::of(file.clone(), &registrar);
                let mut what = vec![format!("kinds: {}", listed.kinds.join(", "))];
                if listed.mail {
                    what.push("mail".into());
                }
                if !listed.namespaces.is_empty() {
                    what.push(format!("control: {}", listed.namespaces.join(", ")));
                }
                out.loaded.push(format!(
                    "extension plugin loaded: {} ({}) in {:.2} ms",
                    path.display(),
                    what.join("; "),
                    one.elapsed().as_secs_f64() * 1000.0
                ));
                out.files.push(listed);
                out.registered.push((file, registrar));
            }
            Err(why) => {
                out.errors.push(format!(
                    "extension plugin not loaded: {}: {why}",
                    path.display()
                ));
                out.files.push(PluginFile {
                    file,
                    reason: Some(why),
                    ..PluginFile::default()
                });
            }
        }
    }
    out.elapsed = start.elapsed();
    out
}

type BuildIdFn = unsafe extern "C" fn(*mut usize) -> *const u8;
type RegisterFn = fn(&mut ext::Registrar);

/// One library: opened, its build id compared, its register function run
/// inside `catch_unwind`. Kept loaded for the life of the process.
fn load_one(path: &Path, expected: &str) -> Result<ext::Registrar, String> {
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
    Ok(registrar)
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

    fn registrar(mail: bool, kind: &str, namespace: &str) -> ext::Registrar {
        let factory: ext::Factory = std::rc::Rc::new(|_| Err("no".into()));
        let mut r = ext::Registrar::default();
        if mail {
            r.mail(factory.clone());
        }
        r.kind(ext::ExtKind::new(kind, "Name", "Sub", "Title", factory));
        r.control(ext::ControlNamespace::new(namespace, vec![]));
        r
    }

    /// What plugins register goes after `main`'s, each kind and namespace
    /// with its file; a second Mail is left out, said.
    #[test]
    fn plugins_merge_after_main_and_a_second_mail_is_left_out() {
        let factory: ext::Factory = std::rc::Rc::new(|_| Err("no".into()));
        let mut extensions = ext::Extensions {
            kinds: vec![ext::ExtKind::new("own", "Own", "Sub", "Own", factory)],
            ..Default::default()
        };
        let (origins, errors) = merge(
            &mut extensions,
            vec![
                ("a.so".into(), registrar(true, "first", "one")),
                ("b.so".into(), registrar(true, "second", "two")),
            ],
        );
        let ids: Vec<&str> = extensions.kinds.iter().map(|k| k.id.as_str()).collect();
        assert_eq!(ids, ["own", "first", "second"]);
        assert_eq!(
            origins.kinds,
            [None, Some("a.so".to_string()), Some("b.so".to_string())]
        );
        assert_eq!(
            origins.control,
            [Some("a.so".to_string()), Some("b.so".to_string())]
        );
        assert!(extensions.mail.is_some());
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].contains("b.so") && errors[0].contains("Mail"),
            "{}",
            errors[0]
        );
    }

    #[test]
    fn a_missing_folder_loads_nothing_and_says_nothing() {
        let got = load_dir(Path::new("/nonexistent/docxy-ext-plugins"), "x");
        assert!(got.registered.is_empty() && got.loaded.is_empty() && got.errors.is_empty());
        assert!(got.files.is_empty());
    }

    #[test]
    fn a_file_that_is_no_library_is_refused_with_its_name() {
        let dir = std::env::temp_dir().join(format!("docxy-ext-garbage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("docxy_ext_garbage{}", std::env::consts::DLL_SUFFIX));
        std::fs::write(&file, b"not a library").unwrap();
        let got = load_dir(&dir, &ext::build_id());
        std::fs::remove_dir_all(&dir).ok();
        assert!(got.registered.is_empty());
        assert_eq!(got.files.len(), 1);
        assert!(got.files[0].reason.is_some());
        assert_eq!(got.errors.len(), 1, "{:?}", got.errors);
        assert!(
            got.errors[0].contains("docxy_ext_garbage"),
            "{}",
            got.errors[0]
        );
    }
}
