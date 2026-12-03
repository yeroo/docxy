//! Build script: on Windows, compile `docxy.rc` so the app icon
//! (`assets/docxy.ico`) is embedded into `suite.exe` — giving it a proper icon
//! in Explorer, the taskbar, and Alt-Tab. With the `html-export` feature it
//! also builds the docxwasm engine that editable-HTML export embeds. It
//! refuses an opt-level at which the suite's dylib would export too many
//! symbols for Windows (#2337, `build/opt_level.rs`).

#[path = "build/opt_level.rs"]
mod opt_level;

fn main() {
    println!("cargo:rerun-if-changed=docxy.rc");
    println!("cargo:rerun-if-changed=assets/docxy.ico");
    println!("cargo:rerun-if-changed=build/opt_level.rs");

    // The profile building this package, its own entries applied (#2337).
    if let Some(why) = std::env::var("OPT_LEVEL")
        .ok()
        .as_deref()
        .and_then(opt_level::refusal)
    {
        panic!("{why}");
    }

    // With `html-export`, embed the docxwasm engine new editable-HTML bundles
    // carry (htmlbundle::engine_build; the root workspace is two levels up).
    if std::env::var_os("CARGO_FEATURE_HTML_EXPORT").is_some() {
        let manifest = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
        let root = manifest.join("..").join("..");
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        if let Err(e) = htmlbundle::engine_build::prepare_engine(&root, &out) {
            panic!("html-export: {e}");
        }
    }

    delay_load_print_dlls();
    plugin_runtime();

    #[cfg(windows)]
    {
        // GPUI's debug render path can exceed the PE default 1 MiB main-thread
        // stack during an ordinary selection redraw. Release builds use less
        // stack, which hid the failure from the live harness. Reserve 8 MiB for
        // suite.exe; Windows still commits stack pages only as they are needed.
        println!("cargo:rustc-link-arg-bin=suite=/STACK:8388608");

        // v3 API: (resource_file, macro_definitions). Surface a real error if the
        // resource compiler is missing or the .rc/.ico can't be found, rather
        // than silently shipping an icon-less exe.
        if let Err(e) =
            embed_resource::compile("docxy.rc", embed_resource::NONE).manifest_required()
        {
            println!("cargo:warning=failed to embed the app icon: {e:?}");
        }
    }
}

/// The suite as the runtime its extension plugins link against (#2330).
///
/// `DOCXY_EXT_BUILD_BASE`: the package version and the rustc that built it,
/// the first part of `ext::BUILD_ID_PARTS` (the commit, through `buildinfo`,
/// is the rest), which `ext::export_plugin!` compiles into each plugin.
///
/// The `suite` exe finds the suite library and the toolchain's shared std
/// beside itself, where cargo leaves the library in `target/<profile>/`,
/// `scripts/stage-suite-runtime.py` puts std, and the packages put both:
/// Linux through the `$ORIGIN` rpath; macOS through `@executable_path` and,
/// in the app, `@executable_path/../Frameworks`, which apply because the
/// suite library's install name is `@rpath/libdocxy_suite.dylib` (`-C rpath`
/// in `suite/.cargo/config.toml`). Windows looks beside the exe first
/// anyway.
fn plugin_runtime() {
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let version = std::process::Command::new(rustc)
        .arg("-V")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|v| v.trim().to_string())
        .unwrap_or_else(|| "rustc unknown".to_string());
    let pkg = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    println!("cargo:rustc-env=DOCXY_EXT_BUILD_BASE=docxy-suite {pkg}; {version}");
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("linux") => println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN"),
        Ok("macos") => {
            println!("cargo:rustc-link-arg-bins=-Wl,-rpath,@executable_path");
            println!("cargo:rustc-link-arg-bins=-Wl,-rpath,@executable_path/../Frameworks");
            // `io-surface` links its framework only with its `link` feature,
            // which core-video turns off. A static exe dead-strips the
            // `IOSurface*` functions nothing calls, but a dylib exports and
            // keeps them, so the suite library must link the framework itself.
            // Every other framework crate in the macOS graph has its `link`
            // feature on or links without one.
            println!("cargo:rustc-link-lib=framework=IOSurface");
        }
        _ => {}
    }
}

/// The in-box DLLs only printing uses (#2258): Windows.Data.Pdf draws a
/// print job, prntvpt reads the driver's print capabilities. They are
/// delay-loaded, as PdfCraft's own applications do (`apps/pdfcraft/build.rs`,
/// the same list as `pdfcraft-print`'s `spool::PRINT_DLLS`), so the suite
/// still starts on a Windows without them: `pdfcraft-print` checks for them
/// before it prints and says which one is missing. For every executable of
/// the package (`rustc-link-arg`, not `-bin=suite`): the test executables
/// link `winprint` too. MSVC only; nothing elsewhere. Read from the target's
/// cfg, not `cfg!`, which is the build script's own host.
fn delay_load_print_dlls() {
    const DELAY_LOADED: [&str; 2] = ["windows.data.pdf.dll", "prntvpt.dll"];
    let os = std::env::var("CARGO_CFG_TARGET_OS");
    let env = std::env::var("CARGO_CFG_TARGET_ENV");
    if os.as_deref() != Ok("windows") || env.as_deref() != Ok("msvc") {
        return;
    }
    for dll in DELAY_LOADED {
        println!("cargo:rustc-link-arg=/DELAYLOAD:{dll}");
    }
    println!("cargo:rustc-link-arg=delayimp.lib");
}
