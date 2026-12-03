#!/usr/bin/env python3
"""Fail when the suite's Rust dylib exports too many symbols for Windows (#2330, #2337).

The suite library (`docxy_suite`) is a Rust `dylib`, so extension plugins share
it with the `suite` exe. A Windows DLL can export at most 65,535 symbols; past
that the link fails (LNK1189). This script checks a build against that cap:

- A `.dll` is checked directly: the count is its PE export directory's
  `NumberOfFunctions` or `NumberOfNames`, the larger (what `dumpbin /exports`
  shows), read here with no tool.
- A Linux `.so` or macOS `.dylib` is a proxy. Its defined dynamic symbols
  (`nm -D --defined-only`, `nm -gU` on macOS) times the profile's ratio
  (`RATIOS`) estimates the Windows count. The estimate must stay within
  `WINDOWS_BUDGET`, a margin under the cap, so a change that would break the
  Windows link fails on Linux first.

The ratios hold only for the dependency set they were measured on. With the PDF
stack in the dylib they were debug 1.110-1.119 and release 1.012; with it out
(#2337, CI run 47107299148 on 47e4ed0e) debug 1.077 and release 0.937. When a
large dependency moves into or out of the dylib, measure them again from one CI
run: the Windows DLL's count over the same commit's Linux count, per profile,
rounded up to 0.01, plus 0.01, and never below 1.00. The Windows DLL check (CI's `suite` and `ui-sweep-windows` jobs) is the
authoritative gate. The Linux estimate fails early, and serves dependent
workspaces that build no Windows DLL in CI.

    python3 scripts/check-dylib-exports.py suite/target/debug/libdocxy_suite.so
    python3 scripts/check-dylib-exports.py suite/target/release        # a profile folder
    python3 scripts/check-dylib-exports.py target                      # debug/ and release/
    python3 scripts/check-dylib-exports.py suite\\target\\debug\\docxy_suite.dll
    python3 scripts/check-dylib-exports.py LIB --forbid pdfcraft,hayro
    python3 scripts/check-dylib-exports.py LIB --forbid ''            # none

Every check also fails when an exported name (demangled on Linux and macOS, as
the export table spells it in a DLL) contains one of `DEFAULT_FORBID`'s
substrings: crates that must never be linked into the dylib (#2337: the PDF
engine is the host exe's, not the library's). `--forbid a,b` replaces that
list, and `--forbid ''` checks none.

A profile folder or target dir is searched for the suite library by its file
name (`libdocxy_suite.so`, `libdocxy_suite.dylib`, `docxy_suite.dll`). A target
dir is searched in its `debug/` and `release/` folders, never in `deps/`, which
holds stale hashed copies. A `.so` or `.dylib` takes its profile from
`--profile`, else from its path (a `release` folder is release), else debug,
whose ratio is the larger.

From a dependent workspace (one that builds `docxy_suite` from a pinned docxy
rev), the script comes from cargo's checkout of that rev:

    DOCXY=$(cargo metadata --format-version 1 | python3 -c "import json,sys,pathlib; \\
      print(next(pathlib.Path(p['manifest_path']).parents[2] \\
      for p in json.load(sys.stdin)['packages'] if p['name'] == 'docxy-suite'))")
    python3 "$DOCXY/scripts/check-dylib-exports.py" target

It prints one line per library and exits 1 when one is over the budget or names
a forbidden crate, and 2 when no library is found, `nm` is missing or fails, or a
DLL is not a PE file. Standard library only.
"""

import argparse
import math
import re
import shutil
import struct
import subprocess
import sys
from pathlib import Path

# The Windows count over the Linux count of the same tree, measured in one CI
# run (#2337: run 47107299148, commit 47e4ed0e, the PDF engine out of the dylib):
# - debug: 39,835 on Windows over 37,000 on Linux, 1.0766: 1.08 plus 0.01;
# - release: 33,730 over 35,995, 0.9371, which the rule makes 0.95. Floored at
#   1.00: a ratio under 1 would let the Linux count itself pass the budget, and
#   the ratio moves with the dependency set (release was 1.012 with the PDF
#   stack inside; debug 1.110, 1.118 and 1.119), so 1.00 costs nothing at 36k.
# Measure again when a large dependency moves into or out of the dylib.
RATIOS = {"debug": 1.09, "release": 1.00}
# The most the Windows DLL may export: 3,535 under the cap.
WINDOWS_BUDGET = 62_000
WINDOWS_CAP = 65_535
# The suite library's file names, per platform.
LIB_NAMES = ("libdocxy_suite.so", "libdocxy_suite.dylib", "docxy_suite.dll")
# The profile folders a target dir is searched in.
PROFILES = ("debug", "release")
# The crates no exported name may come from (#2337): PdfCraft and what only it
# links. The PDF engine is linked into the host exe, never into the dylib.
DEFAULT_FORBID = ("pdfcraft", "hayro", "lopdf", "craft_", "winprint", "vello")
# How many forbidden names a failure lists.
SHOWN_HITS = 5

DEFINED = re.compile(r"^([0-9A-Fa-f]+)\s+(\S)\s+(\S.*)$")


class NotPe(ValueError):
    """The file is not a PE image whose export directory can be read."""


def defined_names(nm_output):
    """The defined symbols' names in `nm` output, one line each
    (`<address> <type> <name>`, the name maybe demangled with spaces).
    Undefined ones (`U`, `w`, `v` with no address, or a zero one) are left out
    even if `--defined-only` was not honoured."""
    names = []
    for line in nm_output.splitlines():
        m = DEFINED.match(line.strip())
        if not m:
            # `nm` prints undefined symbols as `<type> <name>` with no address.
            continue
        addr, kind, name = m.groups()
        if kind in ("U", "w", "v") and set(addr) == {"0"}:
            continue
        names.append(name)
    return names


def nm_command(lib, platform=sys.platform):
    if platform == "darwin":
        return ["nm", "-gU", "-C", lib]
    return ["nm", "-D", "--defined-only", "-C", lib]


def profile_of(path, given=None):
    """`given`, else `release` when the library's profile folder is named so
    (its parent, or its grandparent from `deps/`), else `debug`. Folders above
    the profile folder never count."""
    if given:
        return given
    folder = Path(path).parent
    if folder.name == "deps":
        folder = folder.parent
    return "release" if folder.name == "release" else "debug"


def estimate(count, profile):
    """The Windows count a Linux or macOS count of `profile` stands for."""
    return math.ceil(count * RATIOS[profile])


def verdict(lib, count, profile, budget=WINDOWS_BUDGET):
    """The line to print for a `.so` or `.dylib`, and the exit code."""
    windows = estimate(count, profile)
    line = (
        f"{lib}: {count} exported symbols, about {windows} on Windows "
        f"({profile} x{RATIOS[profile]:.2f}; budget {budget:,} of {WINDOWS_CAP:,})"
    )
    if windows > budget:
        return line + f": over the budget (Windows caps a DLL at {WINDOWS_CAP:,}, LNK1189)", 1
    return line, 0


def dll_verdict(lib, functions, names, budget=WINDOWS_BUDGET):
    """The line to print for a `.dll`, and the exit code."""
    count = max(functions, names)
    line = (
        f"{lib}: {count} exports (functions {functions}, names {names}; "
        f"budget {budget:,} of {WINDOWS_CAP:,})"
    )
    if count > budget:
        return line + f": over the budget (Windows caps a DLL at {WINDOWS_CAP:,}, LNK1189)", 1
    return line, 0


def forbidden(names, forbid):
    """The names that contain one of the `forbid` substrings, in order."""
    return [n for n in names if any(f in n for f in forbid)]


def forbid_verdict(lib, hits, forbid):
    """The line to print when names hit `forbid`, and the exit code (None: no line)."""
    if not hits:
        return None, 0
    shown = "; ".join(hits[:SHOWN_HITS])
    more = f" (and {len(hits) - SHOWN_HITS} more)" if len(hits) > SHOWN_HITS else ""
    return (
        f"{lib}: {len(hits)} exported names contain a forbidden crate "
        f"({', '.join(forbid)}): {shown}{more}",
        1,
    )


def _u16(data, at):
    if at < 0 or at + 2 > len(data):
        raise NotPe(f"truncated at offset {at}")
    return struct.unpack_from("<H", data, at)[0]


def _u32(data, at):
    if at < 0 or at + 4 > len(data):
        raise NotPe(f"truncated at offset {at}")
    return struct.unpack_from("<I", data, at)[0]


def pe_exports(data, want_names=True):
    """A PE image's export directory: `(NumberOfFunctions, NumberOfNames, names)`.
    PE32 and PE32+. `names` is empty unless `want_names`. Raises `NotPe`."""
    if data[:2] != b"MZ":
        raise NotPe("no MZ header")
    pe = _u32(data, 0x3C)
    if data[pe : pe + 4] != b"PE\0\0":
        raise NotPe("no PE signature")
    coff = pe + 4
    sections = _u16(data, coff + 2)
    opt_size = _u16(data, coff + 16)
    opt = coff + 20
    magic = _u16(data, opt)
    if magic == 0x10B:
        count_at, dirs_at = opt + 92, opt + 96
    elif magic == 0x20B:
        count_at, dirs_at = opt + 108, opt + 112
    else:
        raise NotPe(f"unknown optional header magic {magic:#x}")
    if _u32(data, count_at) < 1:
        return 0, 0, []
    export_rva = _u32(data, dirs_at)
    if export_rva == 0:
        return 0, 0, []
    table = opt + opt_size
    spans = []
    for i in range(sections):
        s = table + 40 * i
        if s + 24 > len(data):
            raise NotPe("truncated section table")
        vsize, va, raw_size, raw_ptr = struct.unpack_from("<IIII", data, s + 8)
        spans.append((va, max(vsize, raw_size), raw_ptr))

    def offset(rva):
        for va, size, raw in spans:
            if va <= rva < va + size:
                return raw + rva - va
        raise NotPe(f"RVA {rva:#x} is in no section")

    ed = offset(export_rva)
    functions = _u32(data, ed + 20)
    count = _u32(data, ed + 24)
    names = []
    if want_names and count:
        at = offset(_u32(data, ed + 32))
        for i in range(count):
            start = offset(_u32(data, at + 4 * i))
            end = data.find(b"\0", start)
            if end < 0:
                raise NotPe("an export name runs off the file")
            names.append(data[start:end].decode("utf-8", "replace"))
    return functions, count, names


def libraries(path):
    """The suite libraries `path` names, each with its profile (`None`: from the
    path): a file itself; a profile folder holding one; or a target dir's
    `debug/` and `release/` folders that hold one. Never `deps/`."""
    p = Path(path)
    if p.is_file():
        return [(p, None)]
    if not p.is_dir():
        return []
    found = [(p / n, None) for n in LIB_NAMES if (p / n).is_file()]
    if found:
        return found
    for prof in PROFILES:
        found += [(p / prof / n, prof) for n in LIB_NAMES if (p / prof / n).is_file()]
    return found


def check(lib, profile, budget, forbid, platform=sys.platform):
    """Print `lib`'s lines; return its exit code."""
    lines = []
    if lib.suffix.lower() == ".dll":
        try:
            functions, names_count, names = pe_exports(lib.read_bytes(), want_names=bool(forbid))
        except (OSError, NotPe) as e:
            print(f"check-dylib-exports: {lib} is not a readable DLL: {e}", file=sys.stderr)
            return 2
        lines.append(dll_verdict(lib, functions, names_count, budget))
    else:
        if shutil.which("nm") is None:
            print("check-dylib-exports: `nm` not found (install binutils)", file=sys.stderr)
            return 2
        run = subprocess.run(nm_command(str(lib), platform), capture_output=True, text=True)
        if run.returncode != 0:
            print(f"check-dylib-exports: nm failed on {lib}: {run.stderr.strip()}", file=sys.stderr)
            return 2
        names = defined_names(run.stdout)
        lines.append(verdict(lib, len(names), profile_of(lib, profile), budget))
    if forbid:
        line, code = forbid_verdict(lib, forbidden(names, forbid), forbid)
        if line:
            lines.append((line, code))
    for line, code in lines:
        print(line, file=sys.stderr if code else sys.stdout)
    return max(code for _, code in lines)


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("path", help="the library, its profile folder, or a target dir")
    ap.add_argument("--budget", type=int, default=WINDOWS_BUDGET, help=f"Windows exports allowed, default {WINDOWS_BUDGET}")
    ap.add_argument("--profile", choices=PROFILES, help="the build's profile, for a .so or .dylib")
    ap.add_argument(
        "--forbid",
        default=",".join(DEFAULT_FORBID),
        help="comma-separated substrings no exported name may contain, "
        f"default {','.join(DEFAULT_FORBID)}; '' for none",
    )
    args = ap.parse_args(argv)
    forbid = [f for f in (s.strip() for s in args.forbid.split(",")) if f]
    libs = libraries(args.path)
    if not libs:
        print(
            f"check-dylib-exports: no suite library ({', '.join(LIB_NAMES)}) at {args.path}",
            file=sys.stderr,
        )
        return 2
    code = 0
    for lib, prof in libs:
        code = max(code, check(lib, args.profile or prof, args.budget, forbid))
    return code


if __name__ == "__main__":
    sys.exit(main())
