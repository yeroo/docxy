//! Format plugins: `yppx_*` shared libraries that read and/or write more
//! file types, loaded at runtime ([`crate::plugin_abi`] is their ABI).
//!
//! A host calls [`load_plugins`] (or [`load_plugins_with_errors`]) once at
//! start with its plugin directories and registers what it returns in its
//! [`super::Registry`]. Each type a library declares becomes one
//! [`ProjectFormat`]: its `read` calls `yppx_plugin_read` and parses the MSPDI
//! with [`read_mspdi`], its `write` serialises with [`write_mspdi`] and calls
//! `yppx_plugin_write` with the source bytes (the optional `_ex` variants of
//! both also carry the plan's formatting). A library is loaded once and
//! kept for the life of the process, and calls into it are serialised.
//!
//! A host that names itself ([`Host`], through [`load_plugins_for`]) also
//! reads each library's version target (`yppx_plugin_target`,
//! [`Target`]) before any other symbol and skips one built for another
//! version, and loads the user-interface symbols of a library that has them
//! as a [`UiPlugin`]: its manifest, and calls for state, commands and the
//! chart overlay ([`crate::uiplugin`]). A library without the target symbol
//! is a format plugin only (its UI symbols are not looked up). Such a host
//! also reads a library's settings schema (`yppx_settings_schema`, #2328)
//! and keeps its `yppx_settings_apply` ([`PluginSettings`]), and through
//! [`load_plugins_with`] may leave a library the user switched off loaded
//! but unregistered: its formats and UI are not in [`Loaded`].
//!
//! Loading a library runs its initialisation code with the host's rights:
//! put only plugins you trust in a plugin directory.

use super::ProjectFormat;
use crate::formatting::Formatting;
use crate::json::Json;
use crate::model::Project;
use crate::mspdi::{read_mspdi, write_mspdi};
use crate::plugin_abi::{self as abi, YppxBuf};
use crate::uiplugin::{
    Command, CommandResult, Manifest, OverlayCtx, SettingsSchema, Shape, State, StateCtx, Target,
};
use std::collections::HashSet;
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The host loading plugins: its name as the version target names it
/// (`suite`, `yppxy`) and its `CARGO_PKG_VERSION`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Host<'a> {
    pub name: &'a str,
    pub version: &'a str,
}

/// What [`load_plugins_for`] found.
#[derive(Default)]
pub struct Loaded {
    /// Every format the loaded libraries declare, in load order.
    pub formats: Vec<Box<dyn ProjectFormat>>,
    /// The libraries with user-interface symbols, in load order.
    pub ui: Vec<Arc<UiPlugin>>,
    /// One entry per library loaded.
    pub plugins: Vec<PluginInfo>,
    /// Why each library that was not loaded was skipped (`"<path>: <why>"`).
    pub errors: Vec<String>,
    /// The same, as the library's path and the reason.
    pub skipped: Vec<(PathBuf, String)>,
    /// The libraries with settings (#2328), switched off or not, in load
    /// order.
    pub settings: Vec<Arc<PluginSettings>>,
    /// Why a loaded library's settings could not be read
    /// (`"<path>: <why>"`): it loaded without them (#2328).
    pub settings_errors: Vec<String>,
}

/// A loaded library, for `app-info`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginInfo {
    /// Its file name.
    pub file: String,
    pub path: PathBuf,
    /// The extensions it declares.
    pub formats: Vec<String>,
    /// Its version target, when it has one.
    pub target: Option<Target>,
    /// Whether it is a UI plugin.
    pub ui: bool,
    /// Its key for the host's settings ([`plugin_key`]): its file name
    /// lower-cased, without the library extension.
    pub key: String,
    /// Its settings schema (#2328), when it has the settings symbols and the
    /// schema parsed.
    pub settings: Option<SettingsSchema>,
    /// Whether its formats and UI were registered: false for a library the
    /// host switched off ([`load_plugins_with`]).
    pub enabled: bool,
}

/// A library's key in a host's settings (#2328): its file name lower-cased,
/// without the platform's library extension (`yppx_mpp` for `Yppx_Mpp.dll`),
/// so a file renamed in case on a case-blind file system keeps its settings.
pub fn plugin_key(file_name: &str) -> String {
    let lower = file_name.to_ascii_lowercase();
    let suffix = std::env::consts::DLL_SUFFIX;
    match lower.strip_suffix(suffix) {
        Some(stem) if !stem.is_empty() => stem.to_string(),
        _ => lower,
    }
}

/// Every format the plugins in `dirs` declare, in directory order (and file
/// name order within one); a library that cannot be loaded is skipped. See
/// [`load_plugins_with_errors`] for why one was. Of two libraries with the
/// same file name (in any case) in two directories, only one loads: see
/// [`load_plugins_with`].
pub fn load_plugins(dirs: &[PathBuf]) -> Vec<Box<dyn ProjectFormat>> {
    load_plugins_with_errors(dirs).0
}

/// [`load_plugins`], with a message for each library that did not load
/// (`"<path>: <why>"`). A directory that does not exist is no error; the
/// same library reached through two directories loads once, and of two with
/// the same file name the later directory's ([`load_plugins_with`]).
pub fn load_plugins_with_errors(dirs: &[PathBuf]) -> (Vec<Box<dyn ProjectFormat>>, Vec<String>) {
    let loaded = load_plugins_for(dirs, None);
    (loaded.formats, loaded.errors)
}

/// [`load_plugins_with_errors`] for a named host: each library's version
/// target is checked for `host` first (a library targeting another version
/// is skipped with the reason among the errors), and a library with the UI
/// symbols is a [`UiPlugin`] too. With no host the targets are not checked
/// and no UI loads. Of two libraries with one [`plugin_key`] (the same file
/// name, in any case, in two directories), the later directory's loads,
/// falling back to the earlier one when it does not ([`load_plugins_with`]).
pub fn load_plugins_for(dirs: &[PathBuf], host: Option<Host>) -> Loaded {
    load_plugins_with(dirs, host, &|_| false)
}

/// [`load_plugins_for`], leaving the libraries whose [`plugin_key`] `off`
/// names switched off (#2328): such a library is loaded and its schema read
/// (its [`PluginInfo`] says `enabled: false`, and it is among
/// [`Loaded::settings`]), but its formats and UI are not registered. A
/// library's settings that cannot be read (one symbol of the two, a schema
/// that does not parse) are said in [`Loaded::settings_errors`]; the library
/// loads without them.
///
/// One library loads per key, as a library's settings and switch are saved
/// by key: of the libraries with one key, the last found (the later
/// directory's) is tried first, then the one before it, until one loads, as
/// a later directory's type took over an earlier one's when both loaded.
/// Each that fails is said among the errors as before; each earlier one
/// never tried is only in [`Loaded::skipped`], naming the one that loaded
/// (shadowing is the directories' precedence, not a fault). The libraries
/// that load register in the order they were found, so a later directory's
/// still comes after an earlier one's.
pub fn load_plugins_with(
    dirs: &[PathBuf],
    host: Option<Host>,
    off: &dyn Fn(&str) -> bool,
) -> Loaded {
    let mut loaded = Loaded::default();
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && is_plugin_file(path))
            .collect();
        paths.sort();
        for path in paths {
            let key = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if seen.insert(key) {
                found.push(path);
            }
        }
    }
    let chosen = choose_by_key(&found, |path| load_plugin_for(path, host));
    for (path, why) in chosen.failed {
        loaded.errors.push(format!("{}: {why}", path.display()));
        loaded.skipped.push((path, why));
    }
    loaded.skipped.extend(chosen.shadowed);
    for (path, mut library) in chosen.loaded {
        if let Some(e) = library.settings_error.take() {
            loaded
                .settings_errors
                .push(format!("{}: {e}", path.display()));
        }
        loaded.settings.extend(library.settings);
        if off(&library.info.key) {
            library.info.enabled = false;
        } else {
            loaded.formats.extend(library.formats);
            loaded.ui.extend(library.ui);
        }
        loaded.plugins.push(library.info);
    }
    loaded
}

/// What [`choose_by_key`] made of the libraries found.
struct Chosen<L> {
    /// One per key that loaded, in the order the libraries were found.
    loaded: Vec<(PathBuf, L)>,
    /// Each tried that did not load, with why.
    failed: Vec<(PathBuf, String)>,
    /// Each earlier one of a key never tried, with the one that loaded.
    shadowed: Vec<(PathBuf, String)>,
}

/// Loads one of each [`plugin_key`] among `found` (in the order found): the
/// last of a key first, then the one before it, until `load` succeeds.
fn choose_by_key<L>(
    found: &[PathBuf],
    mut load: impl FnMut(&Path) -> Result<L, String>,
) -> Chosen<L> {
    let key = |p: &Path| {
        plugin_key(
            &p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        )
    };
    // Each key's candidates, as indices into `found`, keys first seen first.
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (i, path) in found.iter().enumerate() {
        let k = key(path);
        match groups.iter_mut().find(|(g, _)| *g == k) {
            Some((_, members)) => members.push(i),
            None => groups.push((k, vec![i])),
        }
    }
    let mut loaded: Vec<(usize, L)> = Vec::new();
    let mut failed = Vec::new();
    let mut shadowed = Vec::new();
    for (k, members) in groups {
        let mut tried = members.iter().rev();
        let mut winner = None;
        for &i in tried.by_ref() {
            match load(&found[i]) {
                Ok(library) => {
                    winner = Some(i);
                    loaded.push((i, library));
                    break;
                }
                Err(e) => failed.push((found[i].clone(), e)),
            }
        }
        if let Some(w) = winner {
            for &i in tried {
                shadowed.push((
                    found[i].clone(),
                    format!(
                        "not loaded: {} has the same key ({k}) and loaded instead",
                        found[w].display()
                    ),
                ));
            }
        }
    }
    loaded.sort_by_key(|(i, _)| *i);
    Chosen {
        loaded: loaded
            .into_iter()
            .map(|(i, l)| (found[i].clone(), l))
            .collect(),
        failed,
        shadowed,
    }
}

/// One library [`load_plugin_for`] loaded.
pub struct Library {
    pub formats: Vec<Box<dyn ProjectFormat>>,
    pub ui: Option<Arc<UiPlugin>>,
    pub info: PluginInfo,
    /// Its settings (#2328), when it has them and they could be read.
    pub settings: Option<Arc<PluginSettings>>,
    /// Why its settings could not be read; the library loads without them.
    pub settings_error: Option<String>,
}

/// Whether `path` names a plugin library: `yppx_` and the platform's
/// shared-library extension (`.dll`, `.so`, `.dylib`), in any case.
pub fn is_plugin_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let name = name.to_ascii_lowercase();
    name.len() > abi::FILE_PREFIX.len() + std::env::consts::DLL_SUFFIX.len()
        && name.starts_with(abi::FILE_PREFIX)
        && name.ends_with(std::env::consts::DLL_SUFFIX)
}

/// Load the plugin library at `path` (whatever its name) and return a format
/// for each type it declares. No version check, no UI: see
/// [`load_plugin_for`].
pub fn load_plugin(path: &Path) -> Result<Vec<Box<dyn ProjectFormat>>, String> {
    load_plugin_for(path, None).map(|library| library.formats)
}

/// Load the plugin library at `path`: its version target first (checked
/// for `host`, when one is named), then its formats, then its UI symbols
/// (looked up only when it has a target and a host is named).
pub fn load_plugin_for(path: &Path, host: Option<Host>) -> Result<Library, String> {
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    // SAFETY: loading runs the library's initialisers; plugin directories
    // hold libraries the person installed for this purpose (see the module
    // docs).
    let library = unsafe { libloading::Library::new(&path) }.map_err(|e| e.to_string())?;
    // Unloading a library whose code has run is unsound on some platforms
    // (its thread-local destructors, say, may still be registered), so a
    // library stays loaded for good, even one refused below.
    let library: &'static libloading::Library = Box::leak(Box::new(library));
    let name = path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    // The version target, before any other symbol: a library built for
    // another version of this host is not called at all. `free` and
    // `last_error` are needed to read it, so they are looked up first; a
    // library without them is no plugin either way.
    // SAFETY: each symbol is looked up with the type the ABI declares for it;
    // the pointers stay valid because the library is never unloaded.
    let free: abi::FreeFn = unsafe { symbol(library, abi::SYMBOL_FREE)? };
    // SAFETY: as above.
    let last_error: abi::LastErrorFn = unsafe { symbol(library, abi::SYMBOL_LAST_ERROR)? };
    // SAFETY: as above.
    let target_fn: Option<abi::TargetFn> = unsafe { optional_symbol(library, abi::SYMBOL_TARGET) };
    let target = match target_fn {
        Some(f) => {
            let text = call_buf(&name, free, last_error, |out| {
                // SAFETY: an ABI call with a buffer for the plugin to fill.
                unsafe { f(out) }
            })?;
            let target = Target::parse(&text)?;
            if let Some(host) = host {
                target.check(host.name, host.version)?;
            }
            Some(target)
        }
        None => None,
    };
    // SAFETY: as above.
    let version = unsafe { (symbol::<abi::AbiFn>(library, abi::SYMBOL_ABI)?)() };
    if version != abi::ABI_VERSION {
        return Err(format!(
            "plugin ABI version {version}, this build speaks {}",
            abi::ABI_VERSION
        ));
    }
    // SAFETY: as above.
    let api = unsafe {
        Api {
            formats: symbol(library, abi::SYMBOL_FORMATS)?,
            read: symbol(library, abi::SYMBOL_READ)?,
            write: symbol(library, abi::SYMBOL_WRITE)?,
            read_ex: optional_symbol(library, abi::SYMBOL_READ_EX),
            write_ex: optional_symbol(library, abi::SYMBOL_WRITE_EX),
            free,
            last_error,
        }
    };
    let plugin = Arc::new(Plugin {
        name: name.clone(),
        api,
        lock: Mutex::new(()),
    });
    let decls = plugin.formats()?;
    // The UI symbols, only behind a version target (an ABI-1 library is
    // never asked) and for a named host: all five or none.
    let ui = if target.is_some() && host.is_some() {
        UiPlugin::load(library, &plugin)?.map(Arc::new)
    } else {
        None
    };
    // The settings symbols (#2328), behind the same gate as the UI's. A
    // problem with them costs the settings, never the formats.
    let (settings, settings_error) = if target.is_some() && host.is_some() {
        match PluginSettings::load(library, &plugin) {
            Ok(settings) => (settings.map(Arc::new), None),
            Err(e) => (None, Some(e)),
        }
    } else {
        (None, None)
    };
    let info = PluginInfo {
        key: plugin_key(&name),
        file: name,
        path,
        formats: decls.iter().map(|d| d.ext.clone()).collect(),
        target,
        ui: ui.is_some(),
        settings: settings.as_ref().map(|s| s.schema.clone()),
        enabled: true,
    };
    let formats = decls
        .into_iter()
        .map(|decl| {
            // `parse_formats` lets only letters, digits, `_` and `-` through.
            let ext_c = CString::new(decl.ext.as_str()).expect("extensions hold no NUL");
            Box::new(PluginFormat {
                plugin: Arc::clone(&plugin),
                // One small leak per declared type, for `extensions()`'s
                // borrowed slice; plugins load once per process.
                ext: Box::leak(decl.ext.into_boxed_str()),
                ext_c,
                label: decl.label,
                read: decl.read,
                write: decl.write,
                default: decl.default,
            }) as Box<dyn ProjectFormat>
        })
        .collect();
    Ok(Library {
        formats,
        ui,
        info,
        settings,
        settings_error,
    })
}

/// # Safety
/// `T` must be the type the ABI declares for `name`.
unsafe fn symbol<T: Copy>(library: &libloading::Library, name: &str) -> Result<T, String> {
    // SAFETY: the caller names the symbol's type.
    unsafe { optional_symbol::<T>(library, name) }
        .ok_or_else(|| format!("not a format plugin: it has no {name}"))
}

/// # Safety
/// `T` must be the type the ABI declares for `name`.
unsafe fn optional_symbol<T: Copy>(library: &libloading::Library, name: &str) -> Option<T> {
    // SAFETY: the caller names the symbol's type.
    unsafe { library.get::<T>(name.as_bytes()) }
        .ok()
        .map(|symbol| *symbol)
}

/// Run `call` with an empty buffer, take what the library put in it as UTF-8
/// text, and turn a non-zero code into its message. For the calls made
/// before a [`Plugin`] exists or outside its format calls.
fn call_buf(
    name: &str,
    free: abi::FreeFn,
    last_error: abi::LastErrorFn,
    call: impl FnOnce(*mut YppxBuf) -> i32,
) -> Result<String, String> {
    let mut buf = YppxBuf::empty();
    let code = call(&mut buf);
    let bytes = take_buf(free, buf);
    if code != abi::OK {
        return Err(error_message(name, free, last_error, code));
    }
    String::from_utf8(bytes).map_err(|_| format!("{name}: the reply is not UTF-8"))
}

/// Copy a buffer the library filled and give it back.
fn take_buf(free: abi::FreeFn, mut buf: YppxBuf) -> Vec<u8> {
    if buf.ptr.is_null() {
        return Vec::new();
    }
    // SAFETY: the ABI makes `ptr` point at `len` bytes the plugin owns
    // until `yppx_plugin_free`.
    let bytes = unsafe { std::slice::from_raw_parts(buf.ptr, buf.len) }.to_vec();
    // SAFETY: a buffer the plugin filled, freed once.
    unsafe { free(&mut buf) };
    bytes
}

/// The message for a non-zero `code` just returned.
fn error_message(name: &str, free: abi::FreeFn, last_error: abi::LastErrorFn, code: i32) -> String {
    format!("{name}: {}", error_text(free, last_error, code))
}

/// The library's message for a non-zero `code` just returned, without its
/// name: `yppx_plugin_last_error`'s, else what the code means.
fn error_text(free: abi::FreeFn, last_error: abi::LastErrorFn, code: i32) -> String {
    let mut buf = YppxBuf::empty();
    // SAFETY: an ABI call with a buffer for the plugin to fill.
    let status = unsafe { last_error(&mut buf) };
    let text = take_buf(free, buf);
    let message = String::from_utf8_lossy(&text);
    let message = message.trim();
    if status == abi::OK && !message.is_empty() {
        message.to_string()
    } else {
        format!("{} (code {code})", abi::code_name(code))
    }
}

/// The library's entry points.
struct Api {
    formats: abi::FormatsFn,
    read: abi::ReadFn,
    write: abi::WriteFn,
    /// Optional: when present, read and write carry the plan's formatting.
    read_ex: Option<abi::ReadExFn>,
    write_ex: Option<abi::WriteExFn>,
    free: abi::FreeFn,
    last_error: abi::LastErrorFn,
}

/// One loaded library, shared by the formats it declares.
struct Plugin {
    /// Its file name, for messages.
    name: String,
    api: Api,
    /// Held across every call (and the `last_error` after it), so the library
    /// is called from one thread at a time.
    lock: Mutex<()>,
}

impl Plugin {
    /// Copy a buffer the library filled and give it back.
    fn take(&self, buf: YppxBuf) -> Vec<u8> {
        take_buf(self.api.free, buf)
    }

    /// The message for a non-zero `code` just returned, the lock still held.
    fn error(&self, code: i32) -> String {
        error_message(&self.name, self.api.free, self.api.last_error, code)
    }

    /// A file's bytes to its MSPDI text and formatting text (empty without
    /// any), through `yppx_plugin_read_ex` when the library has it, else
    /// `yppx_plugin_read`. Both buffers are freed whatever the code.
    fn read_file(&self, ext: &CStr, bytes: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut mspdi = YppxBuf::empty();
        let mut formatting = YppxBuf::empty();
        // SAFETY: an ABI call; every pointer is valid for its length for the
        // duration of the call.
        let code = unsafe {
            match self.api.read_ex {
                Some(read_ex) => read_ex(
                    ext.as_ptr(),
                    bytes.as_ptr(),
                    bytes.len(),
                    &mut mspdi,
                    &mut formatting,
                ),
                None => (self.api.read)(ext.as_ptr(), bytes.as_ptr(), bytes.len(), &mut mspdi),
            }
        };
        let mspdi = self.take(mspdi);
        let formatting = self.take(formatting);
        if code != abi::OK {
            return Err(self.error(code));
        }
        Ok((mspdi, formatting))
    }

    /// MSPDI text and the plan's formatting to a file's bytes, through
    /// `yppx_plugin_write_ex` when the library has it (`formatting` NULL
    /// and 0 when `None`), else `yppx_plugin_write`.
    fn write_file(
        &self,
        ext: &CStr,
        mspdi: &str,
        formatting: Option<&str>,
        source: Option<&[u8]>,
    ) -> Result<Vec<u8>, String> {
        let (source_ptr, source_len) =
            source.map_or((std::ptr::null(), 0), |s| (s.as_ptr(), s.len()));
        let (fmt_ptr, fmt_len) =
            formatting.map_or((std::ptr::null(), 0), |f| (f.as_ptr(), f.len()));
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut out = YppxBuf::empty();
        // SAFETY: an ABI call; every pointer is valid for its length for the
        // duration of the call, and `source_ptr` and `fmt_ptr` are NULL
        // without a source or formatting.
        let code = unsafe {
            match self.api.write_ex {
                Some(write_ex) => write_ex(
                    ext.as_ptr(),
                    mspdi.as_ptr(),
                    mspdi.len(),
                    fmt_ptr,
                    fmt_len,
                    source_ptr,
                    source_len,
                    &mut out,
                ),
                None => (self.api.write)(
                    ext.as_ptr(),
                    mspdi.as_ptr(),
                    mspdi.len(),
                    source_ptr,
                    source_len,
                    &mut out,
                ),
            }
        };
        let bytes = self.take(out);
        if code != abi::OK {
            return Err(self.error(code));
        }
        Ok(bytes)
    }

    /// A JSON call: `input` in, the reply's text out, with a non-zero code
    /// as `Err((code, message))`.
    fn call_json(&self, f: abi::UiCallFn, input: &str) -> Result<String, (i32, String)> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut buf = YppxBuf::empty();
        // SAFETY: an ABI call; the input is valid for its length for the
        // duration of the call, and `buf` is for the plugin to fill.
        let code = unsafe { f(input.as_ptr(), input.len(), &mut buf) };
        let bytes = self.take(buf);
        if code != abi::OK {
            return Err((code, self.error(code)));
        }
        String::from_utf8(bytes).map_err(|_| {
            (
                abi::INTERNAL_ERROR,
                format!("{}: the reply is not UTF-8", self.name),
            )
        })
    }

    /// The types the library declares.
    fn formats(&self) -> Result<Vec<abi::FormatDecl>, String> {
        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut buf = YppxBuf::empty();
        // SAFETY: an ABI call with a buffer for the plugin to fill.
        let code = unsafe { (self.api.formats)(&mut buf) };
        let json = self.take(buf);
        if code != abi::OK {
            return Err(self.error(code));
        }
        let json = String::from_utf8(json).map_err(|_| "the formats JSON is not UTF-8")?;
        abi::parse_formats(&json)
    }
}

/// The library's user-interface entry points.
struct UiApi {
    state: abi::UiCallFn,
    command: abi::UiCallFn,
    overlay: abi::UiCallFn,
}

/// A library's user interface: its manifest, read once, and the calls the
/// host makes for control state, commands and the chart overlay.
pub struct UiPlugin {
    plugin: Arc<Plugin>,
    api: UiApi,
    manifest: Manifest,
}

impl UiPlugin {
    /// The UI of `library`, when it has the symbols: all five, with
    /// `yppx_ui_abi` at [`abi::UI_ABI_VERSION`]; none is no UI; some is a
    /// refusal.
    fn load(
        library: &'static libloading::Library,
        plugin: &Arc<Plugin>,
    ) -> Result<Option<UiPlugin>, String> {
        let present: Vec<&str> = abi::UI_SYMBOLS
            .iter()
            .copied()
            // SAFETY: only the symbol's presence is read here.
            .filter(|name| unsafe { optional_symbol::<abi::AbiFn>(library, name) }.is_some())
            .collect();
        if present.is_empty() {
            return Ok(None);
        }
        if present.len() != abi::UI_SYMBOLS.len() {
            let missing: Vec<&str> = abi::UI_SYMBOLS
                .iter()
                .copied()
                .filter(|name| !present.contains(name))
                .collect();
            return Err(format!(
                "a UI plugin exports every yppx_ui_* symbol; this one lacks {}",
                missing.join(", ")
            ));
        }
        // SAFETY: each symbol is looked up with the type the ABI declares.
        let version = unsafe { (symbol::<abi::AbiFn>(library, abi::SYMBOL_UI_ABI)?)() };
        if version != abi::UI_ABI_VERSION {
            return Err(format!(
                "plugin UI ABI version {version}, this build speaks {}",
                abi::UI_ABI_VERSION
            ));
        }
        // SAFETY: as above.
        let (manifest_fn, api) = unsafe {
            (
                symbol::<abi::FormatsFn>(library, abi::SYMBOL_UI_MANIFEST)?,
                UiApi {
                    state: symbol(library, abi::SYMBOL_UI_STATE)?,
                    command: symbol(library, abi::SYMBOL_UI_COMMAND)?,
                    overlay: symbol(library, abi::SYMBOL_UI_OVERLAY)?,
                },
            )
        };
        let manifest = {
            let _guard = plugin.lock.lock().unwrap_or_else(|e| e.into_inner());
            let text = call_buf(
                &plugin.name,
                plugin.api.free,
                plugin.api.last_error,
                // SAFETY: an ABI call with a buffer for the plugin to fill.
                |out| unsafe { manifest_fn(out) },
            )?;
            Manifest::parse(&text).map_err(|e| format!("{}: {e}", plugin.name))?
        };
        Ok(Some(UiPlugin {
            plugin: Arc::clone(plugin),
            api,
            manifest,
        }))
    }

    /// The library's file name.
    pub fn name(&self) -> &str {
        &self.plugin.name
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// `yppx_ui_state`: the controls' state and a dialog's values for `ctx`.
    pub fn state(&self, ctx: &StateCtx) -> Result<State, String> {
        let text = self
            .plugin
            .call_json(self.api.state, &ctx.json())
            .map_err(|(_, e)| e)?;
        State::parse(&text).map_err(|e| format!("{}: {e}", self.plugin.name))
    }

    /// `yppx_ui_command`: run `cmd`. `None` when the command is not this
    /// plugin's ([`abi::UNSUPPORTED_EXTENSION`]).
    pub fn command(&self, cmd: &Command) -> Result<Option<CommandResult>, String> {
        match self.plugin.call_json(self.api.command, &cmd.json()) {
            Ok(text) => CommandResult::parse(&text)
                .map(Some)
                .map_err(|e| format!("{}: {e}", self.plugin.name)),
            Err((abi::UNSUPPORTED_EXTENSION, _)) => Ok(None),
            Err((_, e)) => Err(e),
        }
    }

    /// `yppx_ui_overlay`: the shapes to draw over the chart for `ctx`.
    pub fn overlay(&self, ctx: &OverlayCtx) -> Result<Vec<Shape>, String> {
        let text = self
            .plugin
            .call_json(self.api.overlay, &ctx.json())
            .map_err(|(_, e)| e)?;
        crate::uiplugin::parse_shapes(&text).map_err(|e| format!("{}: {e}", self.plugin.name))
    }
}

/// Both settings symbols or neither (#2328): `Ok(None)` for neither, an
/// error naming the one missing for one alone.
fn both_or_neither<A, B>(schema: Option<A>, apply: Option<B>) -> Result<Option<(A, B)>, String> {
    match (schema, apply) {
        (Some(a), Some(b)) => Ok(Some((a, b))),
        (None, None) => Ok(None),
        (Some(_), None) => Err(format!(
            "it exports {} without {}",
            abi::SYMBOL_SETTINGS_SCHEMA,
            abi::SYMBOL_SETTINGS_APPLY
        )),
        (None, Some(_)) => Err(format!(
            "it exports {} without {}",
            abi::SYMBOL_SETTINGS_APPLY,
            abi::SYMBOL_SETTINGS_SCHEMA
        )),
    }
}

/// A library's settings (#2328): its schema, read once at load, and its
/// `yppx_settings_apply`.
pub struct PluginSettings {
    plugin: Arc<Plugin>,
    apply: abi::SettingsApplyFn,
    key: String,
    schema: SettingsSchema,
}

impl PluginSettings {
    /// The settings of `library`, when it has both symbols.
    fn load(
        library: &'static libloading::Library,
        plugin: &Arc<Plugin>,
    ) -> Result<Option<PluginSettings>, String> {
        // SAFETY: each symbol is looked up with the type the ABI declares;
        // the library is never unloaded.
        let found = unsafe {
            both_or_neither(
                optional_symbol::<abi::FormatsFn>(library, abi::SYMBOL_SETTINGS_SCHEMA),
                optional_symbol::<abi::SettingsApplyFn>(library, abi::SYMBOL_SETTINGS_APPLY),
            )
        }?;
        let Some((schema_fn, apply)) = found else {
            return Ok(None);
        };
        let schema = {
            let _guard = plugin.lock.lock().unwrap_or_else(|e| e.into_inner());
            let text = call_buf(
                &plugin.name,
                plugin.api.free,
                plugin.api.last_error,
                // SAFETY: an ABI call with a buffer for the plugin to fill.
                |out| unsafe { schema_fn(out) },
            )?;
            SettingsSchema::parse(&text)?
        };
        Ok(Some(PluginSettings {
            plugin: Arc::clone(plugin),
            apply,
            key: plugin_key(&plugin.name),
            schema,
        }))
    }

    /// The library's file name.
    pub fn name(&self) -> &str {
        &self.plugin.name
    }

    /// Its [`plugin_key`].
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn schema(&self) -> &SettingsSchema {
        &self.schema
    }

    /// `yppx_settings_apply` with `values` (an object, normally
    /// [`SettingsSchema::values`]), under the lock every call into the
    /// library takes, so it never runs inside a read or a write. A refusal
    /// is the library's message alone, without its name: the host names it.
    pub fn apply(&self, values: &Json) -> Result<(), String> {
        let text = values.to_string();
        let _guard = self.plugin.lock.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: an ABI call; `text` is valid for its length for the
        // duration of the call.
        let code = unsafe { (self.apply)(text.as_ptr(), text.len()) };
        if code != abi::OK {
            return Err(error_text(
                self.plugin.api.free,
                self.plugin.api.last_error,
                code,
            ));
        }
        Ok(())
    }
}

/// One type a plugin declares, as a [`ProjectFormat`].
struct PluginFormat {
    plugin: Arc<Plugin>,
    ext: &'static str,
    ext_c: CString,
    label: String,
    read: bool,
    write: bool,
    /// Declared `"default": true`: the type Save As proposes for a new plan.
    default: bool,
}

impl ProjectFormat for PluginFormat {
    fn extensions(&self) -> &[&str] {
        std::slice::from_ref(&self.ext)
    }

    fn label(&self) -> &str {
        &self.label
    }

    fn reads(&self) -> bool {
        self.read
    }

    fn writes(&self) -> bool {
        self.write
    }

    fn is_default(&self) -> bool {
        self.default
    }

    fn read(&self, bytes: &[u8]) -> Result<Project, String> {
        if !self.read {
            return Err(format!("{}: does not read .{}", self.plugin.name, self.ext));
        }
        let plugin = &self.plugin;
        let (xml, formatting) = plugin.read_file(&self.ext_c, bytes)?;
        let xml = String::from_utf8(xml)
            .map_err(|_| format!("{}: the MSPDI it returned is not UTF-8", plugin.name))?;
        let mut project = read_mspdi(&xml)?;
        if !formatting.is_empty() {
            let text = String::from_utf8(formatting)
                .map_err(|_| format!("{}: the formatting it returned is not UTF-8", plugin.name))?;
            project.formatting = Formatting::from_xml(&text)
                .map_err(|e| format!("{}: the formatting it returned: {e}", plugin.name))?;
            // The tasks' rich notes travel in the same text (#1801).
            crate::formatting::apply_notes(&mut project, &text)
                .map_err(|e| format!("{}: the formatting it returned: {e}", plugin.name))?;
        }
        Ok(project)
    }

    fn write(&self, project: &Project, source: Option<&[u8]>) -> Result<Vec<u8>, String> {
        if !self.write {
            return Err(format!(
                "{}: does not write .{}",
                self.plugin.name, self.ext
            ));
        }
        let xml = write_mspdi(project);
        // The formatting and the tasks' rich notes (#1801), NULL without
        // either.
        let formatting = crate::formatting::part_xml(project);
        self.plugin
            .write_file(&self.ext_c, &xml, formatting.as_deref(), source)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_files_are_yppx_libraries() {
        let suffix = std::env::consts::DLL_SUFFIX;
        for name in ["yppx_example", "YPPX_Example", "yppx_a"] {
            let file = format!("{name}{suffix}");
            assert!(is_plugin_file(Path::new(&file)), "{file}");
            assert!(is_plugin_file(&Path::new("dir").join(&file)), "{file}");
        }
        for name in [
            format!("libyppx_example{suffix}"),
            format!("yppx_{suffix}"),
            "yppx_example.txt".to_string(),
            "yppx_example".to_string(),
            format!("other{suffix}"),
        ] {
            assert!(!is_plugin_file(Path::new(&name)), "{name}");
        }
    }

    #[test]
    fn missing_dirs_and_non_libraries_load_nothing() {
        let dir = std::env::temp_dir().join(format!("projcore-plugins-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join(format!("yppx_fake{}", std::env::consts::DLL_SUFFIX));
        std::fs::write(&fake, b"not a library").unwrap();
        std::fs::write(dir.join("readme.txt"), b"ignored").unwrap();
        let (formats, errors) = load_plugins_with_errors(&[dir.join("missing"), dir.clone()]);
        assert!(formats.is_empty());
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with(&fake.display().to_string()),
            "{errors:?}"
        );
        assert!(load_plugins(&[dir.clone(), dir.clone()]).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    thread_local! {
        static CALLS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    fn note(call: String) {
        CALLS.with(|c| c.borrow_mut().push(call));
    }

    fn calls() -> Vec<String> {
        CALLS.with(|c| std::mem::take(&mut *c.borrow_mut()))
    }

    unsafe extern "C" fn stub_formats(_: *mut YppxBuf) -> i32 {
        abi::OK
    }
    unsafe extern "C" fn stub_read(
        _: *const std::os::raw::c_char,
        _: *const u8,
        _: usize,
        _: *mut YppxBuf,
    ) -> i32 {
        note("read".into());
        abi::OK
    }
    unsafe extern "C" fn stub_write(
        _: *const std::os::raw::c_char,
        _: *const u8,
        _: usize,
        _: *const u8,
        _: usize,
        _: *mut YppxBuf,
    ) -> i32 {
        note("write".into());
        abi::OK
    }
    unsafe extern "C" fn stub_read_ex(
        _: *const std::os::raw::c_char,
        _: *const u8,
        _: usize,
        _: *mut YppxBuf,
        _: *mut YppxBuf,
    ) -> i32 {
        note("read_ex".into());
        abi::OK
    }
    unsafe extern "C" fn stub_write_ex(
        _: *const std::os::raw::c_char,
        _: *const u8,
        _: usize,
        formatting: *const u8,
        formatting_len: usize,
        _: *const u8,
        _: usize,
        _: *mut YppxBuf,
    ) -> i32 {
        note(format!(
            "write_ex null={} len={formatting_len}",
            formatting.is_null()
        ));
        abi::OK
    }
    unsafe extern "C" fn stub_free(_: *mut YppxBuf) {}
    unsafe extern "C" fn stub_last_error(_: *mut YppxBuf) -> i32 {
        1
    }

    fn stub_plugin(read_ex: bool, write_ex: bool) -> Plugin {
        Plugin {
            name: "stub".into(),
            api: Api {
                formats: stub_formats,
                read: stub_read,
                write: stub_write,
                read_ex: read_ex.then_some(stub_read_ex as abi::ReadExFn),
                write_ex: write_ex.then_some(stub_write_ex as abi::WriteExFn),
                free: stub_free,
                last_error: stub_last_error,
            },
            lock: Mutex::new(()),
        }
    }

    #[test]
    fn settings_symbols_come_both_or_neither() {
        assert_eq!(both_or_neither::<u8, u8>(None, None), Ok(None));
        assert_eq!(both_or_neither(Some(1), Some(2)), Ok(Some((1, 2))));
        let e = both_or_neither(Some(1), None::<u8>).unwrap_err();
        assert!(
            e.ends_with("yppx_settings_schema without yppx_settings_apply"),
            "{e}"
        );
        let e = both_or_neither(None::<u8>, Some(1)).unwrap_err();
        assert!(
            e.ends_with("yppx_settings_apply without yppx_settings_schema"),
            "{e}"
        );
    }

    #[test]
    fn of_libraries_with_one_key_the_last_that_loads_wins() {
        let suffix = std::env::consts::DLL_SUFFIX;
        let p = |dir: &str, name: &str| PathBuf::from(dir).join(format!("{name}{suffix}"));
        let found = vec![
            p("a", "yppx_mpp"),
            p("a", "yppx_other"),
            p("b", "Yppx_Mpp"),
            p("c", "yppx_mpp"),
            p("c", "yppx_bad"),
        ];
        // `c/yppx_mpp` and `c/yppx_bad` fail: `b`'s copy of yppx_mpp loads,
        // `a`'s is never tried, yppx_bad has no other copy.
        let mut tried = Vec::new();
        let chosen = choose_by_key(&found, |path| {
            tried.push(path.to_path_buf());
            if path.starts_with("c") {
                Err("broken".to_string())
            } else {
                Ok(path.to_path_buf())
            }
        });
        assert_eq!(
            tried,
            [
                p("c", "yppx_mpp"),
                p("b", "Yppx_Mpp"),
                p("a", "yppx_other"),
                p("c", "yppx_bad")
            ]
        );
        // In the order found, not the order tried.
        let loaded: Vec<&Path> = chosen.loaded.iter().map(|(p, _)| p.as_path()).collect();
        assert_eq!(loaded, [p("a", "yppx_other"), p("b", "Yppx_Mpp")]);
        let failed: Vec<&Path> = chosen.failed.iter().map(|(p, _)| p.as_path()).collect();
        assert_eq!(failed, [p("c", "yppx_mpp"), p("c", "yppx_bad")]);
        assert_eq!(chosen.shadowed.len(), 1);
        let (path, why) = &chosen.shadowed[0];
        assert_eq!(path, &p("a", "yppx_mpp"));
        let b = p("b", "Yppx_Mpp").display().to_string();
        assert!(
            why.contains("same key (yppx_mpp)") && why.contains(&b),
            "{why}"
        );
        // Every copy failing: each said, none shadowed.
        let chosen = choose_by_key::<()>(&found[..1], |_| Err("x".into()));
        assert!(chosen.loaded.is_empty() && chosen.shadowed.is_empty());
        assert_eq!(chosen.failed.len(), 1);
    }

    #[test]
    fn a_plugin_key_is_its_file_name_lower_cased_without_the_extension() {
        let suffix = std::env::consts::DLL_SUFFIX;
        assert_eq!(plugin_key(&format!("Yppx_Mpp{suffix}")), "yppx_mpp");
        assert_eq!(
            plugin_key(&format!("yppx_mpp{}", suffix.to_ascii_uppercase())),
            "yppx_mpp"
        );
        assert_eq!(plugin_key("YPPX_Odd"), "yppx_odd");
    }

    unsafe extern "C" fn stub_apply(values: *const u8, len: usize) -> i32 {
        // SAFETY: the host passes `len` bytes.
        let text = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(values, len) });
        note(format!("apply {text}"));
        if text.contains("fail") { 4 } else { abi::OK }
    }

    #[test]
    fn apply_hands_the_values_over_and_says_a_refusal() {
        let settings = PluginSettings {
            plugin: Arc::new(stub_plugin(false, false)),
            apply: stub_apply,
            key: "stub".into(),
            schema: SettingsSchema::default(),
        };
        settings
            .apply(&Json::obj(vec![("a", Json::Bool(true))]))
            .unwrap();
        assert_eq!(calls(), [r#"apply {"a":true}"#]);
        let e = settings
            .apply(&Json::obj(vec![("a", Json::str("fail"))]))
            .unwrap_err();
        assert_eq!(e, "internal error (code 4)", "no library name");
    }

    #[test]
    fn each_ex_symbol_is_used_alone_and_the_plain_one_otherwise() {
        let ext = CString::new("x").unwrap();
        for (read_ex, write_ex) in [(false, false), (true, false), (false, true), (true, true)] {
            let plugin = stub_plugin(read_ex, write_ex);
            plugin.read_file(&ext, b"f").unwrap();
            plugin.write_file(&ext, "<x/>", Some("<f/>"), None).unwrap();
            plugin.write_file(&ext, "<x/>", None, None).unwrap();
            let expected = [
                if read_ex { "read_ex" } else { "read" },
                if write_ex {
                    "write_ex null=false len=4"
                } else {
                    "write"
                },
                if write_ex {
                    "write_ex null=true len=0"
                } else {
                    "write"
                },
            ];
            assert_eq!(calls(), expected, "read_ex={read_ex} write_ex={write_ex}");
        }
    }
}
