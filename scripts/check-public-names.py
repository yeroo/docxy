#!/usr/bin/env python3
"""Name no private repository in this repository (#2331).

docxy is public; some of its owner's repositories are not, and none of them
may be named here. This script checks every text file git tracks (binary
files, those with a NUL byte, and the vendored `suite/vendor/gpui_linux/`
are skipped), each failure
one line on stdout, exit 1 if any:

1. every `yeroo/<name>` names a repository known to be public (PUBLIC), a
   branch (`yeroo/issue-123-some-slug`, as a merge commit names it), or is the
   Kotlin package path `kotlin/dev/yeroo/<name>` (or `java/dev/...`);
2. no name has the shape of an editor's specification repository,
   `<word>-<editor>-spec` (SPEC_SHAPE).

The lists name only public things, so this script names nothing private. A
new public repository is added to PUBLIC; a private one is described in
words ("the generated corpus, not public"), never named.

Standard library only; runs as `python3` on Linux and `python` on Windows.
"""

import argparse
import re
import subprocess
import sys
from pathlib import Path

OWNER = "yeroo"

# The owner's repositories that are public: naming these is fine.
PUBLIC = {"docxy", "docxy-corpus", "agwinterm", "agworkbench"}

# Paths whose files are someone else's code, copied in.
SKIP_PREFIXES = ("suite/vendor/gpui_linux/",)

OWNER_REF = re.compile(
    r"(?<![A-Za-z0-9_.-])" + OWNER + r"/([A-Za-z0-9_.-]+)", re.IGNORECASE
)
# A Kotlin or Java source path, `src/main/kotlin/dev/yeroo/offxy/...`: a
# package, not a repository. Only these exact folders, so a `~/dev/` or a
# `github.dev` path is still checked.
PACKAGE_DIRS = ("kotlin/dev/", "java/dev/")
BRANCH = re.compile(r"issue-\d+(-[a-z0-9-]*)?$", re.IGNORECASE)
SPEC_SHAPE = re.compile(
    r"\b[a-z0-9]+-(word|excel|project|mail|chat|sheet)-spec\b", re.IGNORECASE
)


def ref_name(raw):
    """The repository name in a `yeroo/<raw>` match: a sentence's full stop
    and a clone URL's `.git` are not part of it."""
    name = raw.rstrip(".")
    if name.lower().endswith(".git"):
        name = name[: -len(".git")]
    return name.rstrip(".")


def check_text(path, text):
    """Each problem in one file's text, as `path:line: message`."""
    problems = []
    for number, line in enumerate(text.splitlines(), 1):
        for m in OWNER_REF.finditer(line):
            name = ref_name(m.group(1))
            if name.lower() in PUBLIC or BRANCH.match(name):
                continue
            if line[: m.start()].endswith(PACKAGE_DIRS):
                continue
            problems.append(
                f"{path}:{number}: {OWNER}/{name} is not a known public "
                "repository: describe it without its name, or add it to "
                "PUBLIC in scripts/check-public-names.py if it is public"
            )
        for m in SPEC_SHAPE.finditer(line):
            problems.append(
                f"{path}:{number}: {m.group(0)} looks like a specification "
                "repository's name: describe it without its name"
            )
    return problems


def tracked_files(root):
    out = subprocess.run(
        ["git", "-C", str(root), "ls-files", "-z"],
        check=True,
        capture_output=True,
    ).stdout
    return [p for p in out.decode("utf-8").split("\0") if p]


def read_text(path):
    """The file's text, or None for a binary file (a NUL byte, as git
    decides) or one that is gone (a deletion not yet committed)."""
    try:
        data = path.read_bytes()
    except (FileNotFoundError, IsADirectoryError):
        return None
    if b"\0" in data[:8192]:
        return None
    return data.decode("utf-8", errors="replace")


def check_tree(root, files):
    problems = []
    for rel in files:
        if rel.startswith(SKIP_PREFIXES):
            continue
        text = read_text(root / rel)
        if text is not None:
            problems.extend(check_text(rel, text))
    return problems


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--root",
        default=Path(__file__).resolve().parent.parent,
        type=Path,
        help="the repository to check (default: this script's)",
    )
    args = parser.parse_args(argv)
    problems = check_tree(args.root, tracked_files(args.root))
    for p in problems:
        print(p)
    if problems:
        print(f"{len(problems)} private-name problem(s)", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
