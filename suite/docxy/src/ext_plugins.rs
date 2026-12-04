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
//! Each file is read before it is opened: one with the same bytes as an
//! earlier file is skipped, one whose bytes do not hold the suite's build
//! id ([`ext::plugin_run`]) is refused, and so is one whose package name
//! (kept after the id) an earlier file already had. So a stale or foreign
//! build never runs its initialisers (gpui's `actions!`, any `#[ctor]`; on
//! Unix they run when a library is opened), and no plugin is opened twice,
//! whichever builds of it lie in the folder. A file that passes is opened, its exported id compared
//! again, its register function called. Every refusal is one line naming
//! the file and why; nothing aborts. A library once opened is never
//! closed: its initialisers may have registered its code with the suite,
//! and its code backs the views it made.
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
    /// Whether the suite took its Mail: true when it registered one, until
    /// [`merge`] clears it because the suite already had one.
    pub mail: bool,
    /// The control namespaces it registered.
    pub namespaces: Vec<String>,
    /// What [`merge`] did not take of it (a second Mail), one line each.
    pub left_out: Vec<String>,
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
            left_out: Vec::new(),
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
/// none yet; a second is left out, with a line saying so, which also goes
/// into its entry of `files`, whose `mail` turns false. Returns where each
/// kind and namespace came from, and those lines.
pub(crate) fn merge(
    extensions: &mut ext::Extensions,
    registered: Vec<(String, ext::Registrar)>,
    files: &mut [PluginFile],
) -> (Origins, Vec<String>) {
    let mut origins = Origins {
        kinds: vec![None; extensions.kinds.len()],
        control: vec![None; extensions.control.len()],
    };
    let mut errors = Vec::new();
    for (file, r) in registered {
        if let Some(mail) = r.mail {
            if extensions.mail.is_some() {
                let line = format!(
                    "extension plugin {file}: its Mail not loaded: the suite already has a Mail"
                );
                if let Some(entry) = files.iter_mut().find(|f| f.file == file) {
                    entry.mail = false;
                    entry.left_out.push(line.clone());
                }
                errors.push(line);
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

/// The lines for the kinds of `registered` the suite leaves out, as
/// `ext::install` finds them after [`merge`] (here with no kinds of
/// `main`'s): for the fixture package's tests, which see a repeated kind id
/// from two plugins said with its file.
pub fn kinds_left_out(registered: Vec<(String, ext::Registrar)>) -> Vec<String> {
    let mut extensions = ext::Extensions::default();
    let (origins, _) = merge(&mut extensions, registered, &mut []);
    let kinds = origins.kinds.into_iter().zip(extensions.kinds).collect();
    crate::ext_kinds::validate_from(kinds)
        .1
        .into_iter()
        .map(|(_, line)| line)
        .collect()
}

/// app-info's `extensions` (#2330): each plugin file of this process,
/// loaded (`{file, kinds, sections, mail, namespaces, left_out}`: `left_out`
/// the lines for what the suite did not take of it, a second Mail, a
/// repeated kind id or namespace) or not (`{file, reason}`).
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
                    f.left_out
                        .iter()
                        .chain(
                            left_out
                                .iter()
                                .filter(|(file, _)| file == &f.file)
                                .map(|(_, line)| line),
                        )
                        .map(|line| Json::Str(line.clone()))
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

/// Loads every plugin in `dir`, in file-name order: reads it, skips it when
/// an earlier file has the same bytes, refuses it unless its bytes hold the
/// build id `expected` (the suite's is [`ext::build_id`]) and when an
/// earlier file of its package was opened, then opens it, compares its
/// exported id and calls its register function. A missing
/// folder is no plugin, not an error; a plugin name that is no file (a
/// dangling link) is one, said as any other.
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
    let mut seen = Seen::default();
    for path in files {
        let one = Instant::now();
        let file = path
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        match check_then_load(&path, &file, &mut seen, expected) {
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

/// What [`load_dir`] has seen of the folder so far.
#[derive(Default)]
struct Seen {
    /// Each file read: name, path, length.
    files: Vec<(String, PathBuf, usize)>,
    /// Each package of a library opened (its initialisers ran, whatever
    /// came after): package, file.
    packages: Vec<(String, String)>,
}

/// The checks on a plugin file's bytes before it is opened, then
/// [`load_one`]: the same bytes as an earlier file, the suite's build id,
/// the package of an earlier file opened. `seen` gains this file once it is
/// read, and its package once it is opened: a file that fails to open ran
/// no initialisers, so another build of its package may still load.
fn check_then_load(
    path: &Path,
    file: &str,
    seen: &mut Seen,
    expected: &str,
) -> Result<ext::Registrar, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot be read: {e}"))?;
    let same = seen.files.iter().find(|(_, earlier, len)| {
        *len == bytes.len() && std::fs::read(earlier).is_ok_and(|b| b == bytes)
    });
    if let Some((earlier, _, _)) = same {
        return Err(format!("the same library as {earlier}"));
    }
    seen.files
        .push((file.to_string(), path.to_path_buf(), bytes.len()));
    let package = check_file_id(&bytes, expected)?;
    drop(bytes);
    if let Some((_, earlier)) = seen.packages.iter().find(|(p, _)| *p == package) {
        return Err(format!("the same plugin ({package}) as {earlier}"));
    }
    load_one(path, expected, || {
        seen.packages.push((package, file.to_string()))
    })
}

/// The longest id or package name [`check_file_id`] reads behind a marker
/// it finds.
const MAX_ID_LEN: usize = 512;

/// Up to `MAX_ID_LEN` bytes of `rest` before its first NUL, and whether
/// that NUL is there.
fn until_nul(rest: &[u8]) -> (&[u8], bool) {
    match rest.iter().take(MAX_ID_LEN).position(|&b| b == 0) {
        Some(end) => (&rest[..end], true),
        None => (&rest[..rest.len().min(MAX_ID_LEN)], false),
    }
}

/// The package name `bytes`, a plugin file's, hold after `expected`, as
/// `export_plugin!` keeps them ([`ext::plugin_run`]): [`ext::BUILD_ID_MARKER`],
/// the id, a NUL, the package, a NUL. Without any marker the file is no
/// extension plugin; with only other ids it was built for another suite,
/// and the first of them is said.
pub(crate) fn check_file_id(bytes: &[u8], expected: &str) -> Result<String, String> {
    let marker = ext::BUILD_ID_MARKER;
    let mut other: Option<&[u8]> = None;
    let mut at = 0;
    while let Some(found) = find(&bytes[at..], marker) {
        let rest = &bytes[at + found + marker.len()..];
        let (id, ended) = until_nul(rest);
        if ended && id == expected.as_bytes() {
            if let (package, true) = until_nul(&rest[id.len() + 1..]) {
                if !package.is_empty() {
                    return Ok(String::from_utf8_lossy(package).into_owned());
                }
            }
        }
        other.get_or_insert(id);
        at += found + 1;
    }
    match other {
        None => Err("not an extension plugin (no build id)".into()),
        Some(id) => Err(format!(
            "built for another suite build (plugin: {}; suite: {expected})",
            String::from_utf8_lossy(id)
        )),
    }
}

/// Where `needle` first starts in `hay`.
fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    let first = *needle.first()?;
    let mut at = 0;
    while at + needle.len() <= hay.len() {
        let next = hay[at..=hay.len() - needle.len()]
            .iter()
            .position(|&b| b == first)?;
        at += next;
        if &hay[at..at + needle.len()] == needle {
            return Some(at);
        }
        at += 1;
    }
    None
}

type BuildIdFn = unsafe extern "C" fn(*mut usize) -> *const u8;
type RegisterFn = fn(&mut ext::Registrar);

/// One library whose file passed [`check_file_id`]: opened and at once
/// leaked, never closed (its initialisers may have put its code in the
/// suite's lists, gpui's actions among them), `opened` called, its exported
/// build id compared, its register function run inside `catch_unwind`.
fn load_one(path: &Path, expected: &str, opened: impl FnOnce()) -> Result<ext::Registrar, String> {
    let lib: &'static libloading::Library = Box::leak(Box::new(open(path)?));
    opened();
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
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| register(&mut registrar))).map_err(
        |p| {
            let why = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "a panic".to_string());
            format!("its register function panicked: {why}")
        },
    )?;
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
        assert!(is_plugin_file(&format!("docxy_ext_example{ext}")));
        assert_eq!(
            is_plugin_file(&format!("libdocxy_ext_example{ext}")),
            !cfg!(windows)
        );
        assert!(!is_plugin_file(&format!("docxy_example{ext}")));
        assert!(!is_plugin_file("docxy_ext_example.txt"));
        assert!(!is_plugin_file("docxy_ext_example"));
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
        let registered = vec![
            ("a.so".to_string(), registrar(true, "first", "one")),
            ("b.so".to_string(), registrar(true, "second", "two")),
        ];
        let mut files: Vec<PluginFile> = registered
            .iter()
            .map(|(f, r)| PluginFile::of(f.clone(), r))
            .collect();
        assert!(files[1].mail);
        let (origins, errors) = merge(&mut extensions, registered, &mut files);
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
        // app-info's entries: the first took its Mail, the second did not.
        assert!(files[0].mail && files[0].left_out.is_empty());
        assert!(!files[1].mail);
        assert_eq!(files[1].left_out, errors);
    }

    /// The build id is looked for in a file's bytes: behind the marker and
    /// before a NUL, anywhere in the file, any earlier other id said.
    #[test]
    fn a_files_build_id_is_found_in_its_bytes() {
        let own = |id: &str, package: &str| {
            let mut b = ext::BUILD_ID_MARKER.to_vec();
            b.extend_from_slice(id.as_bytes());
            b.push(0);
            b.extend_from_slice(package.as_bytes());
            b.push(0);
            b
        };
        let mut file = b"\x7fELF padding".to_vec();
        file.extend(own("old; build", "pkg"));
        file.extend_from_slice(b"more");
        assert_eq!(
            check_file_id(&file, "new; build"),
            Err("built for another suite build (plugin: old; build; suite: new; build)".into())
        );
        file.extend(own("new; build", "pkg"));
        assert_eq!(check_file_id(&file, "new; build"), Ok("pkg".into()));
        // A longer id that starts with the expected one is not it.
        assert!(check_file_id(&own("new; build; x", "pkg"), "new; build").is_err());
        // The id without a package after it is no plugin's run.
        assert!(check_file_id(&own("new; build", ""), "new; build").is_err());
        assert_eq!(
            check_file_id(b"no marker here", "new; build"),
            Err("not an extension plugin (no build id)".into())
        );
        // A plugin's run, as `export_plugin!` makes it, holds the suite's id
        // and the package.
        const RUN: [u8; ext::BUILD_ID_BYTES_LEN + 4] = ext::plugin_run("pkg");
        assert_eq!(check_file_id(&RUN, ext::build_id()), Ok("pkg".into()));
        assert_eq!(ext::build_id_in(&RUN), ext::build_id().as_bytes());
        assert!(ext::build_id().contains("docxy-suite"));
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
        let got = load_dir(&dir, ext::build_id());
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
