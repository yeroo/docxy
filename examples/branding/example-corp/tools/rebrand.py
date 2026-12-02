#!/usr/bin/env python3
"""Turn a pinned docxy release into the Example Corp package.

Standard library only (Python 3.10+). Three commands:

  pin    record a release's files (name, size, SHA-256) and its Office
         automation identities in a pin file;
  build  check every release file against the pin, then lay out the branded
         Linux tarball and the Windows Inno Setup folder (and compile the
         installer when Inno Setup's ISCC is at hand);
  check  check a built package: no upstream name outside allow-list.json, no
         @KEY@ placeholder left, every file taken from the release unchanged.

The released programs are never changed: build copies them byte for byte,
under new file names where the brand renames them. See README.md.
"""

import argparse
import fnmatch
import gzip
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zipfile
from pathlib import Path, PurePosixPath

EXAMPLE = Path(__file__).resolve().parent.parent

UPSTREAM_REPO = "yeroo/docxy"
DOWNLOAD_URL = "https://github.com/{repo}/releases/download/{tag}/{name}"
PIN_FORMAT = 1

# The release files each target needs.
ASSETS = {
    "docxy-suite-linux-x86_64.tar.gz": "linux",
    "docxy-linux-x86_64": "linux",
    "xlsxy-linux-x86_64": "linux",
    "docxy-pdf-linux-x86_64": "linux",
    "docxy-suite-windows-x86_64.zip": "windows",
    "docxy-office-shims-windows-x86_64.zip": "windows",
    "docxy-windows-x86_64.exe": "windows",
    "xlsxy-windows-x86_64.exe": "windows",
    "docxy-pdf-windows-x86_64.exe": "windows",
}
TARGETS = ("linux", "windows")
SHIMS_ZIP = "docxy-office-shims-windows-x86_64.zip"
SHIMS_SCRIPT = "install.ps1"

# The archive members build takes, by archive. A '*' matches a hash in the
# Rust standard library's file name. Members marked optional may be absent.
SUITE_LINUX_DIR = "docxy-suite"
SUITE_LINUX_MEMBERS = {
    "docxy-suite": "required",
    "libdocxy_suite.so": "required",
    "libstd-*.so": "required",
    "LICENSE": "required",
    "NOTICE": "required",
}
SUITE_WINDOWS_DIR = "docxy-suite"
SUITE_WINDOWS_MEMBERS = {
    "suite.exe": "required",
    "suite.pdb": "required",
    "docxy_suite.dll": "required",
    "docxy_suite.pdb": "optional",
    "std-*.dll": "required",
    "LICENSE": "required",
    "NOTICE": "required",
}
SHIM_BINARIES = (
    "xlcomshim.exe",
    "xlcomshim.dll",
    "mktypelib.exe",
    "wordcomshim.exe",
    "wordcomshim.dll",
    "mkwordtypelib.exe",
)
SHIM_TYPELIBS = {"docxy-excel.tlb": "TLB_EXCEL", "docxy-word.tlb": "TLB_WORD"}
# The shims folder's scripts: install.ps1 is read for the COM check; none of
# them is shipped (they name docxy's files and would register outside setup).
SHIM_SCRIPTS = ("install.ps1", "uninstall.ps1", "selftest.ps1", "README.md")

# The names the leak check looks for, in any case, and the upstream
# installers' AppId GUIDs (packaging/inno/suite.iss, tui.iss, comshim.iss):
# a brand's installer must have its own.
UPSTREAM_TOKENS = ("docxy", "xlsxy", "yppxy", "offxy", "yeroo")
UPSTREAM_APPIDS = (
    "B3D8A1F2-4C6E-4A9B-9E21-7F0D2C5A8E11",
    "C4E9B2A3-5D7F-4B0C-8F32-8A1E3D6B9F22",
    "D5F0C3B4-6E80-4C1D-9043-9B2F4E7C0033",
)

# names.json keys the tool itself reads (for file names); every other key
# must be used by a template.
TOOL_KEYS = frozenset(
    {"APP_ID", "DESKTOP_ID", "SUITE_EXE", "DOCS_EXE", "SHEETS_EXE", "TLB_EXCEL", "TLB_WORD"}
)
# names.json keys whose value is Inno Setup text that may hold its constants.
INNO_CONSTANT_KEYS = frozenset({"WIN_INSTALL_DIR"})
FILE_NAME_KEYS = ("APP_ID", "DESKTOP_ID", "SUITE_EXE", "DOCS_EXE", "SHEETS_EXE")
PLACEHOLDER = re.compile(rb"@([A-Z][A-Z0-9_]*)@")
KEY = re.compile(r"^[A-Z][A-Z0-9_]*$")
SAFE_FILE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]*$")
GUID = re.compile(r"^[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}$")
BINARY_MAGIC = (b"\x7fELF", b"MZ", b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe")

BUILD_RECORD = "build.json"
PACKAGE_FILES = ".package-files"
BUILD_TOOL = "examples/branding rebrand.py, build record 1"
ICONS = {
    "png": (16, 32, 48, 64, 128, 256),
    "ico": "icon.ico",
    "wizard": ("wizard-image.bmp", "wizard-small.bmp"),
}


class RebrandError(Exception):
    """A refusal: the message says what and where."""


# ---- small helpers --------------------------------------------------------------


def sha256_file(path):
    digest = hashlib.sha256()
    with open(path, "rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def sha256_bytes(data):
    return hashlib.sha256(data).hexdigest()


def load_json(path, what):
    try:
        with open(path, encoding="utf-8") as f:
            return json.load(f)
    except FileNotFoundError:
        raise RebrandError(f"{what} {path} is not there") from None
    except json.JSONDecodeError as e:
        raise RebrandError(f"{what} {path} is not valid JSON: {e}") from None


def write_json(path, value):
    Path(path).write_text(json.dumps(value, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def targets_of(target):
    return TARGETS if target == "all" else (target,)


def version_of(tag):
    """The package version from a release tag: 'v1.0.0-rc.1' -> '1.0.0-rc.1'."""
    return tag[1:] if tag[:1] in ("v", "V") else tag


def numeric_version(version):
    """Windows' four-part version from a package version: '1.0.0-rc.1' -> '1.0.0'."""
    match = re.match(r"\d+(\.\d+){0,3}", version)
    return match.group(0) if match else "0.0.0"


# ---- names ----------------------------------------------------------------------


def load_names(path):
    """names.json as {KEY: value}, checked."""
    raw = load_json(path, "names file")
    if not isinstance(raw, dict):
        raise RebrandError(f"{path}: expected an object of KEY: {{value, comment}}")
    names = {}
    for key, entry in raw.items():
        if key.startswith("_"):
            continue
        if not KEY.match(key):
            raise RebrandError(f"{path}: {key!r} is not a KEY (capitals, digits, _)")
        if not isinstance(entry, dict) or not isinstance(entry.get("value"), str):
            raise RebrandError(f"{path}: {key} needs a string 'value'")
        if not isinstance(entry.get("comment"), str) or not entry["comment"].strip():
            raise RebrandError(f"{path}: {key} needs a 'comment' saying what it changes")
        value = entry["value"]
        if not value or any(ord(c) < 32 for c in value) or '"' in value:
            raise RebrandError(f"{path}: {key}'s value must be non-empty, one line, without '\"'")
        # Inno Setup reads '{' as the start of a constant in most of setup.iss
        # and registry.iss; only the install folder is meant to hold one.
        if key not in INNO_CONSTANT_KEYS and ("{" in value or "}" in value):
            raise RebrandError(f"{path}: {key}'s value must not contain '{{' or '}}'")
        names[key] = value
    for key in FILE_NAME_KEYS:
        if key not in names:
            raise RebrandError(f"{path}: {key} is missing")
        if not SAFE_FILE.match(names[key]):
            raise RebrandError(f"{path}: {key} {names[key]!r} is not a plain file name")
    for key in ("TLB_EXCEL", "TLB_WORD"):
        if key not in names or not SAFE_FILE.match(names[key]) or not names[key].endswith(".tlb"):
            raise RebrandError(f"{path}: {key} must be a plain file name ending in .tlb")
    if "WIN_APPID" in names and not GUID.match(names["WIN_APPID"]):
        raise RebrandError(f"{path}: WIN_APPID must be a GUID without braces")
    return names


# ---- the Office automation identities (from the shims' install.ps1) ----------------

REGISTER_SHIM = re.compile(
    r"Register-Shim\s+\"(?P<friendly>[^\"]*)\"\s+@\((?P<progids>[^)]*)\)\s*`?\s*"
    r"'(?P<shim>\{[0-9A-Fa-f-]{36}\})'\s+'(?P<office>\{[0-9A-Fa-f-]{36}\})'\s*`?\s*"
    r"\"\$here\\(?P<exe>[^\"]+)\"\s+\"\$here\\(?P<dll>[^\"]+)\"\s+"
    r"\"\$here\\(?P<tlb>[^\"]+)\"\s+\"\$here\\(?P<mk>[^\"]+)\""
)


def com_from_install_ps1(text):
    """The two automation servers' identities, as install.ps1 registers them."""
    com = {}
    for m in REGISTER_SHIM.finditer(text):
        progids = re.findall(r'"([^"]+)"', m.group("progids"))
        app = progids[0].split(".")[0].lower() if progids else ""
        if app not in ("excel", "word"):
            continue
        if len(progids) != 2:
            raise RebrandError(
                f"{SHIMS_SCRIPT}: expected two ProgIDs for {app}, found {progids}; "
                "templates/windows/registry.iss.in maps exactly two"
            )
        com[app] = {
            "progids": progids,
            "shim_clsid": m.group("shim").upper(),
            "office_clsid": m.group("office").upper(),
            "server_exe": m.group("exe"),
            "server_dll": m.group("dll"),
            "typelib": m.group("tlb"),
            "typelib_tool": m.group("mk"),
        }
    missing = {"excel", "word"} - com.keys()
    if missing:
        raise RebrandError(
            f"{SHIMS_SCRIPT}: no Register-Shim call found for {', '.join(sorted(missing))}; "
            "the release's shim installer changed shape"
        )
    return com


def com_keys(com):
    """The COM placeholders the Windows templates use."""
    keys = {}
    for app in ("excel", "word"):
        c = com[app]
        p = f"COM_{app.upper()}_"
        keys[p + "PROGID"] = c["progids"][0]
        keys[p + "PROGID_VERSIONED"] = c["progids"][1]
        keys[p + "SHIM_CLSID"] = c["shim_clsid"]
        keys[p + "OFFICE_CLSID"] = c["office_clsid"]
        # The same, escaped for Inno Setup's [Registry] and [Setup] text,
        # where '{' starts a constant: '{{' is a literal brace. [Code] string
        # literals take the plain ones.
        keys[p + "SHIM_CLSID_INNO"] = inno_escape(c["shim_clsid"])
        keys[p + "OFFICE_CLSID_INNO"] = inno_escape(c["office_clsid"])
        keys[p + "SERVER_EXE"] = c["server_exe"]
        keys[p + "SERVER_DLL"] = c["server_dll"]
        keys[p + "TYPELIB_TOOL"] = c["typelib_tool"]
    return keys


def inno_escape(text):
    """`text` as a literal in Inno Setup text that expands {constants}."""
    return text.replace("{", "{{")


def check_com_against(com, text):
    """Refuse a pin whose COM identities the release's install.ps1 does not hold."""
    found = com_from_install_ps1(text)
    for app in ("excel", "word"):
        for field, value in com[app].items():
            values = value if isinstance(value, list) else [value]
            for v in values:
                if v.lower() not in text.lower():
                    raise RebrandError(
                        f"pin's COM {app}.{field} {v} is not in the release's {SHIMS_SCRIPT}: "
                        "the release changed its automation identities; make a new pin"
                    )
        if found[app] != com[app]:
            raise RebrandError(
                f"pin's COM identities for {app} differ from the release's {SHIMS_SCRIPT}: "
                f"pin {com[app]}, release {found[app]}"
            )


# ---- release files --------------------------------------------------------------


def default_cache(tag):
    """Where --download keeps release files: the user's own cache folder."""
    base = os.environ.get("XDG_CACHE_HOME") or (Path.home() / ".cache")
    return Path(base) / "rebrand" / tag


def download(tag, names, cache, pinned=None):
    """Fetch the release files into `cache` (kept between runs).

    A cached file is used again only when `pinned` ({name: sha256}) says it
    is the right one; otherwise, or with no pin to compare (making a pin),
    it is fetched again.
    """
    cache.mkdir(parents=True, exist_ok=True)
    for name in names:
        dest = cache / name
        if dest.exists() and pinned and sha256_file(dest) == pinned.get(name):
            continue
        url = DOWNLOAD_URL.format(repo=UPSTREAM_REPO, tag=tag, name=name)
        print(f"downloading {url}")
        part = dest.with_name(dest.name + ".part")
        try:
            with urllib.request.urlopen(url) as response, open(part, "wb") as out:
                shutil.copyfileobj(response, out)
        except OSError as e:
            part.unlink(missing_ok=True)
            raise RebrandError(f"could not download {url}: {e}") from None
        part.replace(dest)
    return cache


def release_dir(args, tag, names, pinned=None):
    if args.download:
        return download(tag, names, args.cache or default_cache(tag), pinned)
    if not args.release_dir:
        raise RebrandError("give --release-dir DIR or --download")
    return args.release_dir


def read_install_ps1(shims_zip):
    with zipfile.ZipFile(shims_zip) as z:
        for info in z.infolist():
            if PurePosixPath(info.filename).name == SHIMS_SCRIPT:
                return z.read(info).decode("utf-8-sig")
    raise RebrandError(f"{shims_zip.name} has no {SHIMS_SCRIPT}")


def make_pin(tag, commit, folder, target):
    assets = {}
    for name, needed_by in sorted(ASSETS.items()):
        if needed_by not in targets_of(target):
            continue
        path = folder / name
        if not path.is_file():
            raise RebrandError(f"{name} is not in {folder}")
        assets[name] = {"target": needed_by, "size": path.stat().st_size, "sha256": sha256_file(path)}
    pin = {"format": PIN_FORMAT, "repo": UPSTREAM_REPO, "tag": tag, "commit": commit, "assets": assets}
    if "windows" in targets_of(target):
        pin["com"] = com_from_install_ps1(read_install_ps1(folder / SHIMS_ZIP))
    return pin


def load_pin(path):
    pin = load_json(path, "pin")
    for field in ("format", "tag", "commit", "assets"):
        if field not in pin:
            raise RebrandError(f"pin {path} has no {field!r}")
    if pin["format"] != PIN_FORMAT:
        raise RebrandError(f"pin {path} is format {pin['format']}; this tool reads {PIN_FORMAT}")
    if not re.match(r"^[A-Za-z0-9][A-Za-z0-9._+-]*$", str(pin["tag"])):
        raise RebrandError(f"pin {path}: tag {pin['tag']!r} is not a plain release tag")
    return pin


def verify_assets(pin, folder, target, private):
    """Copy each required release file into `private`, hashing it on the way,
    and refuse any that is missing or not the pinned one. Everything after
    reads the private copies only, so a file changed after this check is
    never used."""
    private.mkdir(parents=True, exist_ok=True)
    for name, needed_by in sorted(ASSETS.items()):
        if needed_by not in targets_of(target):
            continue
        entry = pin["assets"].get(name)
        if entry is None:
            raise RebrandError(f"the pin has no {name}, which the {needed_by} package needs")
        path = folder / name
        if not path.is_file():
            raise RebrandError(f"{name} is missing from {folder}")
        digest = hashlib.sha256()
        size = 0
        with open(path, "rb") as src, open(private / name, "wb") as dest:
            for block in iter(lambda: src.read(1 << 20), b""):
                digest.update(block)
                size += len(block)
                dest.write(block)
        if size != entry["size"]:
            raise RebrandError(f"{name}: {size} bytes, the pin says {entry['size']}; refused")
        if digest.hexdigest() != entry["sha256"]:
            raise RebrandError(
                f"{name}: SHA-256 {digest.hexdigest()} is not the pinned {entry['sha256']}; refused"
            )
    if "windows" in targets_of(target):
        if "com" not in pin:
            raise RebrandError("the pin has no 'com' section, which the Windows package needs")
        check_com_against(pin["com"], read_install_ps1(private / SHIMS_ZIP))
    return private


# ---- archives -------------------------------------------------------------------


def safe_member_path(name, archive):
    p = PurePosixPath(name)
    if p.is_absolute() or ".." in p.parts or "\\" in name:
        raise RebrandError(f"{archive}: unsafe member path {name!r}")
    return p


def match_member(rel, wanted):
    """The pattern in `wanted` that member name `rel` matches, or None."""
    for pattern in wanted:
        if fnmatch.fnmatchcase(rel, pattern):
            return pattern
    return None


def extract_tar(archive, top, wanted, dest):
    """Extract the wanted members of `top/` from a .tar.gz; {name: path}."""
    out = {}
    with tarfile.open(archive, "r:gz") as tar:
        for member in tar.getmembers():
            p = safe_member_path(member.name, archive.name)
            if member.isdir():
                continue
            if not member.isfile():
                raise RebrandError(f"{archive.name}: {member.name} is not a plain file")
            if len(p.parts) != 2 or p.parts[0] != top:
                raise RebrandError(f"{archive.name}: unexpected member {member.name}")
            rel = p.parts[1]
            if match_member(rel, wanted) is None:
                raise RebrandError(
                    f"{archive.name}: unexpected member {member.name}; "
                    "the release added a file this tool does not know"
                )
            target = dest / rel
            with tar.extractfile(member) as src, open(target, "wb") as f:
                shutil.copyfileobj(src, f)
            target.chmod(0o755 if member.mode & 0o111 else 0o644)
            out[rel] = target
    check_present(archive.name, wanted, out)
    return out


def extract_zip(archive, top, wanted, dest, ignore=()):
    """Extract the wanted members of a .zip (under `top/` when given); {name: path}."""
    out = {}
    with zipfile.ZipFile(archive) as z:
        for info in z.infolist():
            name = info.filename.replace("\\", "/")
            p = safe_member_path(name, archive.name)
            if info.is_dir():
                continue
            parts = p.parts
            if top:
                if len(parts) != 2 or parts[0] != top:
                    raise RebrandError(f"{archive.name}: unexpected member {name}")
                rel = parts[1]
            else:
                if len(parts) != 1:
                    raise RebrandError(f"{archive.name}: unexpected member {name}")
                rel = parts[0]
            if rel in ignore:
                continue
            if match_member(rel, wanted) is None:
                raise RebrandError(
                    f"{archive.name}: unexpected member {name}; "
                    "the release added a file this tool does not know"
                )
            target = dest / rel
            with z.open(info) as src, open(target, "wb") as f:
                shutil.copyfileobj(src, f)
            out[rel] = target
    check_present(archive.name, wanted, out)
    return out


def check_present(archive, wanted, out):
    for pattern, need in wanted.items():
        if need == "required" and not any(fnmatch.fnmatchcase(rel, pattern) for rel in out):
            raise RebrandError(f"{archive}: no member matches {pattern}")


# ---- templates ------------------------------------------------------------------


def template_files(templates, target):
    root = templates / target
    return sorted(p for p in root.rglob("*") if p.is_file())


def used_keys(templates):
    keys = set()
    for path in sorted(p for p in templates.rglob("*") if p.is_file()):
        keys.update(m.decode() for m in PLACEHOLDER.findall(str(path.relative_to(templates)).encode()))
        keys.update(m.decode() for m in PLACEHOLDER.findall(path.read_bytes()))
    return keys


def check_orphans(names, templates, names_path):
    orphans = sorted(set(names) - used_keys(templates) - TOOL_KEYS)
    if orphans:
        raise RebrandError(
            f"{names_path}: {', '.join(orphans)} used by no template and not read by the tool; "
            "remove it or use it"
        )


def fill(data, values, where):
    """`data` with every @KEY@ replaced; an unknown key is refused, naming file and line."""

    def replace(m):
        key = m.group(1).decode()
        if key not in values:
            line = data.count(b"\n", 0, m.start()) + 1
            raise RebrandError(f"{where}:{line}: unknown placeholder @{key}@")
        return values[key].encode("utf-8")

    return PLACEHOLDER.sub(replace, data)


def render_templates(templates, target, values, dest):
    """Fill templates/<target>/** into `dest`, dropping each .in suffix."""
    written = []
    for path in template_files(templates, target):
        rel = path.relative_to(templates / target)
        where = f"templates/{target}/{rel.as_posix()}"
        out_rel = fill(rel.as_posix().encode(), values, where).decode()
        if out_rel.endswith(".in"):
            out_rel = out_rel[: -len(".in")]
        out = dest / out_rel
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_bytes(fill(path.read_bytes(), values, where))
        written.append(out)
    return written


# ---- build ----------------------------------------------------------------------


class Record:
    """What build took from the release: output path -> (sha256, source)."""

    def __init__(self):
        self.files = {}

    def add(self, out_path, sha256, source):
        self.files[out_path] = {"sha256": sha256, "from": source}


def copy_release_file(src, dest, record, out_rel, source, mode=None):
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dest)
    if mode is not None:
        dest.chmod(mode)
    record.add(out_rel, sha256_file(dest), source)


def windows_icons(icons, dest, app_id):
    """The installer's icon and wizard pictures, into `dest`."""
    dest.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(icons / ICONS["ico"], dest / f"{app_id}.ico")
    for name in ICONS["wizard"]:
        shutil.copyfile(icons / name, dest / name)


def build_linux(folder, work, out, names, values, templates, icons, record):
    app = names["APP_ID"]
    stage = work / "linux" / app
    stage.mkdir(parents=True)
    suite = work / "linux-suite"
    suite.mkdir()
    asset = "docxy-suite-linux-x86_64.tar.gz"
    members = extract_tar(folder / asset, SUITE_LINUX_DIR, SUITE_LINUX_MEMBERS, suite)

    tarball = f"{app}-{values['VERSION']}-linux-x86_64.tar.gz"
    staged = {}  # path in the tarball -> (file, mode, sha256 source or None)

    def take(src, rel, mode, source):
        staged[f"{app}/{rel}"] = (src, mode, source)

    for rel, path in sorted(members.items()):
        new = names["SUITE_EXE"] if rel == "docxy-suite" else rel
        mode = 0o755 if rel == "docxy-suite" or rel.endswith(".so") else 0o644
        take(path, new, mode, f"{asset}!{SUITE_LINUX_DIR}/{rel}")
    for asset_name, new in (
        ("docxy-linux-x86_64", names["DOCS_EXE"]),
        ("docxy-pdf-linux-x86_64", names["DOCS_EXE"] + "-pdf"),
        ("xlsxy-linux-x86_64", names["SHEETS_EXE"]),
    ):
        take(folder / asset_name, new, 0o755, asset_name)

    generated = render_templates(templates, "linux", values, stage)
    for path in generated:
        rel = path.relative_to(stage).as_posix()
        take(path, rel, 0o755 if rel.endswith(".sh") else 0o644, None)
    for size in ICONS["png"]:
        rel = f"share/icons/hicolor/{size}x{size}/apps/{names['DESKTOP_ID']}.png"
        take(icons / f"icon-{size}.png", rel, 0o644, None)

    # The package's own files, which install.sh records and uninstall.sh
    # removes: never a listing of the folder, which may hold the user's files.
    listing = stage / PACKAGE_FILES
    own = sorted(name.split("/", 1)[1] for name in staged) + [PACKAGE_FILES]
    listing.write_text("".join(f"{rel}\n" for rel in sorted(own)), encoding="utf-8")
    take(listing, PACKAGE_FILES, 0o644, None)

    (out / "linux").mkdir(parents=True, exist_ok=True)
    write_tarball(out / "linux" / tarball, staged, record, f"linux/{tarball}")
    return out / "linux" / tarball


def write_tarball(path, staged, record, record_prefix):
    """A reproducible .tar.gz: sorted members, fixed times, owner root."""
    dirs = set()
    for rel in staged:
        parts = PurePosixPath(rel).parts
        for i in range(1, len(parts)):
            dirs.add("/".join(parts[:i]))

    def info(name, mode, size=0, isdir=False):
        ti = tarfile.TarInfo(name)
        ti.mode = mode
        ti.size = size
        ti.mtime = 0
        ti.uid = ti.gid = 0
        ti.uname = ti.gname = ""
        ti.type = tarfile.DIRTYPE if isdir else tarfile.REGTYPE
        return ti

    with open(path, "wb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0) as gz:
        with tarfile.open(fileobj=gz, mode="w", format=tarfile.PAX_FORMAT) as tar:
            for name in sorted(dirs | set(staged)):
                if name in dirs:
                    tar.addfile(info(name, 0o755, isdir=True))
                    continue
                src, mode, source = staged[name]
                with open(src, "rb") as f:
                    tar.addfile(info(name, mode, Path(src).stat().st_size), f)
                if source is not None:
                    record.add(f"{record_prefix}!{name}", sha256_file(src), source)


def build_windows(folder, work, out, names, values, templates, icons, record):
    win = out / "windows"
    files = win / "files"
    files.mkdir(parents=True)

    suite = work / "windows-suite"
    suite.mkdir()
    asset = "docxy-suite-windows-x86_64.zip"
    members = extract_zip(folder / asset, SUITE_WINDOWS_DIR, SUITE_WINDOWS_MEMBERS, suite)
    for rel, path in sorted(members.items()):
        new = names["SUITE_EXE"] + ".exe" if rel == "suite.exe" else rel
        copy_release_file(path, files / new, record, f"windows/files/{new}", f"{asset}!{SUITE_WINDOWS_DIR}/{rel}")

    for asset_name, new in (
        ("docxy-windows-x86_64.exe", names["DOCS_EXE"] + ".exe"),
        ("docxy-pdf-windows-x86_64.exe", names["DOCS_EXE"] + "-pdf.exe"),
        ("xlsxy-windows-x86_64.exe", names["SHEETS_EXE"] + ".exe"),
    ):
        copy_release_file(folder / asset_name, files / new, record, f"windows/files/{new}", asset_name)

    shims = work / "windows-shims"
    shims.mkdir()
    wanted = {name: "required" for name in SHIM_BINARIES + tuple(SHIM_TYPELIBS)}
    members = extract_zip(folder / SHIMS_ZIP, None, wanted, shims, ignore=SHIM_SCRIPTS)
    for rel, path in sorted(members.items()):
        new = names[SHIM_TYPELIBS[rel]] if rel in SHIM_TYPELIBS else rel
        copy_release_file(path, files / "shims" / new, record, f"windows/files/shims/{new}", f"{SHIMS_ZIP}!{rel}")

    render_templates(templates, "windows", values, win)
    windows_icons(icons, win / "icons", names["APP_ID"])
    return win


def find_iscc(explicit):
    """Inno Setup's compiler: --iscc when given (it must be a file), else the
    usual place on Windows, else None."""
    if explicit:
        if not Path(explicit).is_file():
            raise RebrandError(f"--iscc {explicit} is not a file")
        return explicit
    if os.name == "nt":
        for base in (os.environ.get("ProgramFiles(x86)"), os.environ.get("ProgramFiles")):
            if base:
                candidate = Path(base) / "Inno Setup 6" / "ISCC.exe"
                if candidate.is_file():
                    return candidate
    return None


def is_build(folder):
    """Whether `folder` is a package this tool built (its record says so)."""
    try:
        record = json.loads((folder / BUILD_RECORD).read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return False
    return (
        isinstance(record, dict)
        and record.get("tool") == BUILD_TOOL
        and isinstance(record.get("files"), dict)
    )


def check_out_folder(out):
    """Refuse an --out that holds anything but an earlier build of this tool."""
    if out.exists() and (not out.is_dir() or (any(out.iterdir()) and not is_build(out))):
        raise RebrandError(f"{out} is not empty and not an earlier build of this tool; refused")


def build(args):
    example = args.example
    names_path = example / "names.json"
    templates = example / "templates"
    icons = example / "icons"
    names = load_names(names_path)
    check_orphans(names, templates, names_path)
    pin = load_pin(args.pin)
    targets = targets_of(args.target)
    out = args.out.resolve()
    check_out_folder(out)

    needed = [n for n, t in ASSETS.items() if t in targets]
    pinned = {n: e.get("sha256") for n, e in pin["assets"].items()}
    folder = release_dir(args, pin["tag"], needed, pinned)

    version = version_of(pin["tag"])
    values = dict(names)
    values["VERSION"] = version
    values["VERSION_NUMERIC"] = numeric_version(version)
    iscc = find_iscc(args.iscc) if "windows" in targets else None

    # Everything is built in a folder beside --out and moved there only when
    # it passed its check, so a failed build leaves --out as it was.
    out.parent.mkdir(parents=True, exist_ok=True)
    staging = Path(tempfile.mkdtemp(prefix=f".{out.name}.building-", dir=out.parent))
    try:
        work = staging / "work"
        package = staging / "package"
        package.mkdir()
        private = verify_assets(pin, folder, args.target, work / "release")
        if "windows" in targets:
            values.update(com_keys(pin["com"]))
        record = Record()
        if "linux" in targets:
            tarball = build_linux(private, work, package, names, values, templates, icons, record)
            print(f"built {out / tarball.relative_to(package)}")
        if "windows" in targets:
            win = build_windows(private, work, package, names, values, templates, icons, record)
            print(f"built {out / win.relative_to(package)} (Inno Setup folder)")
        write_json(
            package / BUILD_RECORD,
            {
                "tool": BUILD_TOOL,
                "pin": {"tag": pin["tag"], "commit": pin["commit"], "repo": pin.get("repo", UPSTREAM_REPO)},
                "targets": list(targets),
                "files": record.files,
            },
        )
        problems = check_output(package, example)
        if problems:
            raise RebrandError("the package failed its check:\n  " + "\n  ".join(problems))
        print("check: no upstream name outside the allow-list; every release file unchanged")

        if "windows" in targets:
            if iscc:
                try:
                    subprocess.run([str(iscc), "setup.iss"], cwd=package / "windows", check=True)
                except (OSError, subprocess.CalledProcessError) as e:
                    raise RebrandError(f"ISCC failed on windows/setup.iss: {e}") from None
                print(f"compiled windows/Output/{names['APP_ID']}-setup.exe")
            else:
                print("Inno Setup not found: compile windows/setup.iss on Windows with ISCC.exe")

        check_out_folder(out)
        old = staging / "old"
        if out.exists():
            out.rename(old)
        package.rename(out)
    finally:
        shutil.rmtree(staging, ignore_errors=True)
    print(f"wrote {out}")
    return 0


# ---- check ----------------------------------------------------------------------


def load_allow_list(path):
    raw = load_json(path, "allow-list")
    entries = raw.get("allow") if isinstance(raw, dict) else None
    if not isinstance(entries, list):
        raise RebrandError(f"{path}: expected {{\"allow\": [...]}}")
    for i, e in enumerate(entries):
        if not isinstance(e, dict) or e.get("in") not in ("name", "content"):
            raise RebrandError(f"{path}: entry {i}: 'in' must be 'name' or 'content'")
        for field in ("path", "string", "reason"):
            if not isinstance(e.get(field), str) or not e[field].strip():
                raise RebrandError(f"{path}: entry {i}: needs a non-empty {field!r}")
    return entries


def output_entries(out):
    """Every shipped file of a built package as (path, bytes reader)."""
    for path in sorted(p for p in out.rglob("*") if p.is_file()):
        rel = path.relative_to(out).as_posix()
        if rel == BUILD_RECORD:
            continue
        if rel.endswith(".tar.gz"):
            yield rel, (lambda p=path: p.read_bytes())
            with tarfile.open(path, "r:gz") as tar:
                for member in tar.getmembers():
                    if member.isfile():
                        data = tar.extractfile(member).read()
                        yield f"{rel}!{member.name}", (lambda d=data: d)
        else:
            yield rel, (lambda p=path: p.read_bytes())


def leaks(text, rel, allow, kind):
    """Upstream names in `text` that no allow-list entry for `rel` covers."""
    masked = text
    for e in allow:
        if e["in"] == kind and fnmatch.fnmatchcase(rel, e["path"]):
            masked = masked.replace(e["string"], " " * len(e["string"]))
    lower = masked.lower()
    found = []
    for token in UPSTREAM_TOKENS + tuple(g.lower() for g in UPSTREAM_APPIDS):
        start = 0
        while (i := lower.find(token.lower(), start)) >= 0:
            line = masked.count("\n", 0, i) + 1
            found.append((line, text[i : i + len(token)]))
            start = i + len(token)
    return sorted(found)


def check_output(out, example):
    """Every problem with a built package, as lines; empty when it is clean."""
    allow = load_allow_list(example / "allow-list.json")
    record_path = out / BUILD_RECORD
    if not record_path.is_file():
        return [f"{out} has no {BUILD_RECORD}; build it with `rebrand.py build`"]
    pinned = load_json(record_path, "build record").get("files", {})
    problems = []
    seen = set()
    for rel, read in output_entries(out):
        for line, word in leaks(rel, rel, allow, "name"):
            problems.append(f"{rel}: upstream name {word!r} in the file name")
        if rel in pinned:
            seen.add(rel)
            digest = sha256_bytes(read())
            if digest != pinned[rel]["sha256"]:
                problems.append(f"{rel}: changed since it was taken from {pinned[rel]['from']}")
            continue
        if rel.endswith(".tar.gz") or rel.startswith("windows/Output/"):
            # The tarball's members are checked one by one; ISCC's setup.exe is
            # compiled from the checked windows/ folder.
            continue
        data = read()
        if data.startswith(BINARY_MAGIC):
            problems.append(f"{rel}: a program that is not a pinned release file")
            continue
        text = data.decode("latin-1")
        for line, word in leaks(text, rel, allow, "content"):
            problems.append(f"{rel}:{line}: upstream name {word!r}")
        for m in PLACEHOLDER.finditer(data):
            line = data.count(b"\n", 0, m.start()) + 1
            problems.append(f"{rel}:{line}: placeholder @{m.group(1).decode()}@ left unfilled")
    for rel in sorted(set(pinned) - seen):
        problems.append(f"{rel}: taken from the release but missing from the package")
    return problems


def check(args):
    problems = check_output(args.out, args.example)
    for p in problems:
        print(p, file=sys.stderr)
    if problems:
        raise RebrandError(f"{len(problems)} problem(s) in {args.out}")
    print(f"{args.out}: clean")
    return 0


# ---- command line ---------------------------------------------------------------


def pin_command(args):
    folder = release_dir(args, args.tag, [n for n, t in ASSETS.items() if t in targets_of(args.target)])
    pin = make_pin(args.tag, args.commit, folder, args.target)
    if args.output:
        write_json(args.output, pin)
        print(f"wrote {args.output}")
    else:
        print(json.dumps(pin, indent=2, sort_keys=True))
    return 0


def parser():
    p = argparse.ArgumentParser(prog="rebrand.py", description=__doc__.split("\n\n")[0])
    sub = p.add_subparsers(dest="command", required=True)

    def source(sp):
        sp.add_argument("--release-dir", type=Path, help="a folder holding the release files")
        sp.add_argument("--download", action="store_true", help="fetch the release files from GitHub")
        sp.add_argument("--cache", type=Path, help="where --download keeps them")
        sp.add_argument("--target", choices=("linux", "windows", "all"), default="all")

    sp = sub.add_parser("pin", help="record a release's files in a pin")
    sp.add_argument("--tag", required=True)
    sp.add_argument("--commit", required=True)
    sp.add_argument("--from-dir", dest="release_dir", type=Path, help="same as --release-dir")
    sp.add_argument("-o", "--output", type=Path)
    sp.add_argument("--download", action="store_true", help="fetch the release files from GitHub")
    sp.add_argument("--cache", type=Path)
    sp.add_argument("--target", choices=("linux", "windows", "all"), default="all")
    sp.set_defaults(run=pin_command)

    sp = sub.add_parser("build", help="build the branded packages")
    sp.add_argument("--pin", type=Path, required=True)
    sp.add_argument("--out", type=Path, required=True)
    sp.add_argument("--iscc", type=Path, help="Inno Setup's ISCC.exe, to compile the installer")
    sp.add_argument("--example", type=Path, default=EXAMPLE, help=argparse.SUPPRESS)
    source(sp)
    sp.set_defaults(run=build)

    sp = sub.add_parser("check", help="check a built package")
    sp.add_argument("out", type=Path)
    sp.add_argument("--example", type=Path, default=EXAMPLE, help=argparse.SUPPRESS)
    sp.set_defaults(run=check)
    return p


def main(argv=None):
    args = parser().parse_args(argv)
    try:
        return args.run(args)
    except RebrandError as e:
        print(f"rebrand.py: {e}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(main())
