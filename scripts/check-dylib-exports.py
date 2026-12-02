#!/usr/bin/env python3
"""Fail when the suite's Rust dylib exports too many symbols (#2330).

The suite library (`docxy_suite`) is a Rust `dylib`, so extension plugins share
it with the `suite` exe. A Windows DLL can export at most 65,535 symbols; past
that the link fails (LNK1189). Linux is the proxy, the export counts being
close (release: 50,817 on Linux, 51,448 on Windows): this script counts the
library's defined dynamic symbols and fails above --max, a margin below the
cap, so a change that would break the Windows link fails on Linux first.

    python3 scripts/check-dylib-exports.py suite/target/release/libdocxy_suite.so

It prints `<lib>: N exported symbols (max M)` and exits 1 above the max, 2 if
`nm` is missing or fails. Counting uses `nm -D --defined-only` (`nm -gU` on
macOS). Standard library only.
"""

import argparse
import shutil
import subprocess
import sys

DEFAULT_MAX = 60_000


def count_exports(nm_output):
    """The defined symbols in `nm` output: one per line naming a symbol
    (`<address> <type> <name>`). Undefined ones (`U`, `w`, `v` with no
    address) are left out even if `--defined-only` was not honoured."""
    n = 0
    for line in nm_output.splitlines():
        parts = line.split()
        if len(parts) < 3:
            # `nm` prints undefined symbols as `<type> <name>` with no address.
            continue
        if parts[1] in ("U", "w", "v") and set(parts[0]) == {"0"}:
            continue
        n += 1
    return n


def nm_command(lib, platform=sys.platform):
    if platform == "darwin":
        return ["nm", "-gU", lib]
    return ["nm", "-D", "--defined-only", lib]


def verdict(lib, count, maximum):
    """The line to print and the exit code."""
    line = f"{lib}: {count} exported symbols (max {maximum})"
    if count > maximum:
        return line + ": over the limit (Windows caps a DLL at 65,535, LNK1189)", 1
    return line, 0


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("lib", help="the shared library to check")
    ap.add_argument("--max", type=int, default=DEFAULT_MAX, help=f"default {DEFAULT_MAX}")
    args = ap.parse_args(argv)
    if shutil.which("nm") is None:
        print("check-dylib-exports: `nm` not found (install binutils)", file=sys.stderr)
        return 2
    run = subprocess.run(nm_command(args.lib), capture_output=True, text=True)
    if run.returncode != 0:
        print(
            f"check-dylib-exports: nm failed on {args.lib}: {run.stderr.strip()}",
            file=sys.stderr,
        )
        return 2
    line, code = verdict(args.lib, count_exports(run.stdout), args.max)
    print(line, file=sys.stderr if code else sys.stdout)
    return code


if __name__ == "__main__":
    sys.exit(main())
