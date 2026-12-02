# Linux desktop integration

Build the desktop suite from `suite/` (cargo reads `suite/.cargo/config.toml`,
whose `-C prefer-dynamic` the suite's Rust dylib needs, only there; #2330), put
the toolchain's shared std beside it, then install its launcher and existing
Docxy icon:

```sh
(cd suite && cargo build --release --bin suite)
python3 scripts/stage-suite-runtime.py suite/target/release
python3 packaging/linux/install.py
```

The installer writes only to the current user's XDG data directory (normally
`~/.local/share`). It points the launcher at the build executable, which finds
`libdocxy_suite.so` and the staged `libstd-*.so` beside it; pass a path as its
argument to use an executable installed elsewhere (with those two files beside
it). Re-run it after
moving that executable. The desktop entry matches the suite's Wayland app ID
and X11 window class, so GNOME can display the icon and group its windows.
