#!/usr/bin/env python3
"""Put the Rust standard library beside the suite exe (#2330).

The suite library (`docxy_suite`) is a Rust `dylib`, built with
`-C prefer-dynamic` (suite/.cargo/config.toml), so the `suite` exe and every
extension plugin share one copy of it, of gpui and of std. The exe therefore
needs the toolchain's shared std at run time: `libstd-<hash>.so` on Linux,
`std-<hash>.dll` on Windows, `libstd-<hash>.dylib` on macOS. cargo puts the
suite's own library beside the exe in `target/<profile>/`, but not std: it
lives in the toolchain. This copies it there, so that folder runs as shipped:

    python3 scripts/stage-suite-runtime.py suite/target/release

The packaging steps copy the folder's runtime files from there (the Linux
tarball, the Windows installer, the macOS app), and the UI sweep stages it
before it starts the suite straight from `target/release`. The exe finds the
libraries beside it: Windows looks in the exe's folder first, Linux through
the `$ORIGIN` rpath and macOS through `@executable_path` (both from
suite/docxy/build.rs). It prints the files it staged.

Standard library only; runs as `python3` on Linux and macOS, `python` on Windows.
"""

import argparse
import shutil
import subprocess
import sys
from pathlib import Path


def lib_names(platform=sys.platform):
    """(prefix, suffix) of a shared library on `platform`."""
    if platform == "win32":
        return "", ".dll"
    if platform == "darwin":
        return "lib", ".dylib"
    return "lib", ".so"


def suite_lib_name(platform=sys.platform):
    prefix, suffix = lib_names(platform)
    return f"{prefix}docxy_suite{suffix}"


def std_candidates(dirs, platform=sys.platform):
    """The shared std libraries in `dirs`, in order, without repeats."""
    prefix, suffix = lib_names(platform)
    seen, out = set(), []
    for d in dirs:
        for p in sorted(Path(d).glob(f"{prefix}std-*{suffix}")):
            if p.name not in seen:
                seen.add(p.name)
                out.append(p)
    return out


def rustc_print(what):
    rustc = shutil.which("rustc")
    if rustc is None:
        raise SystemExit("stage-suite-runtime: rustc not found")
    return subprocess.run(
        [rustc, "--print", what], capture_output=True, text=True, check=True
    ).stdout.strip()


def std_dirs():
    """Where the toolchain keeps its shared std: the target libdir (Linux and
    macOS), and the sysroot's `bin` (Windows keeps its DLLs there too)."""
    dirs = [Path(rustc_print("target-libdir"))]
    sysroot = Path(rustc_print("sysroot"))
    dirs += [sysroot / "bin", sysroot / "lib"]
    return [d for d in dirs if d.is_dir()]


def stage(folder, dirs, platform=sys.platform, with_suite_lib=True):
    """Copy the one shared std found in `dirs` into `folder`, where the
    suite's library must already be unless `with_suite_lib` is false (a
    docxy-pdf of its own folder needs std alone). Returns the files staged;
    raises SystemExit with the reason when it cannot."""
    folder = Path(folder)
    suite_lib = folder / suite_lib_name(platform)
    if with_suite_lib and not suite_lib.is_file():
        raise SystemExit(
            f"stage-suite-runtime: {suite_lib} is missing; build the suite from suite/ "
            "(cargo reads suite/.cargo/config.toml only there)"
        )
    found = std_candidates(dirs, platform)
    if len(found) != 1:
        where = ", ".join(str(d) for d in dirs) or "(no toolchain folder)"
        names = ", ".join(p.name for p in found) or "none"
        raise SystemExit(
            f"stage-suite-runtime: expected one shared std in {where}, found {names}"
        )
    std = found[0]
    to = folder / std.name
    shutil.copy2(std, to)
    return [suite_lib, to] if with_suite_lib else [to]


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("folder", type=Path, help="the suite's target/<profile> folder")
    args = ap.parse_args(argv)
    for f in stage(args.folder, std_dirs()):
        print(f"staged: {f}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
