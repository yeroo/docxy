//! Build script: on Windows, compile `docxy.rc` so the app icon
//! (`assets/docxy.ico`) is embedded into `suite.exe` — giving it a proper icon
//! in Explorer, the taskbar, and Alt-Tab. With the `html-export` feature it
//! also builds the docxwasm engine that editable-HTML export embeds.
fn main() {
    println!("cargo:rerun-if-changed=docxy.rc");
    println!("cargo:rerun-if-changed=assets/docxy.ico");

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
/// `DOCXY_EXT_BUILD_ID`: what a plugin must have been built against to be
/// loaded, compiled into the plugin through `ext::export_plugin!`. Stage A
/// of #2330: the package version and the rustc that built it, enough to show
/// the check; the real id (the docxy and gpui revs) is Stage B's.
///
/// On Linux the `suite` exe finds `libdocxy_suite.so` beside itself
/// (`$ORIGIN`), as cargo leaves it in `target/<profile>/` and an installer
/// puts it next to the exe; libstd comes from the loader path.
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
    println!("cargo:rustc-env=DOCXY_EXT_BUILD_ID=docxy-suite {pkg}; {version}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux") {
        println!("cargo:rustc-link-arg-bins=-Wl,-rpath,$ORIGIN");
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
