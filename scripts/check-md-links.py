#!/usr/bin/env python3
"""Check the links of Markdown and HTML files (#2331, #2333).

For each Markdown file given, every link outside code (fenced blocks and code
spans): inline links and images `[text](target)`, reference definitions
`[label]: target`, and HTML `<a href>` / `<img src>`. For an `.html`/`.htm`
file (the site, #2333), as `html.parser` reads it: every `<a href>`, and
each `<img>`/`<source>` `src` and `srcset` candidate. Each failure is one
line on stdout, `file:line: message`, exit 1 if any:

1. a relative target (resolved against the file's folder; `/path` against
   the repository root) must exist, after its `?query` and `#fragment` are cut
   and it is percent-decoded. A link to this repository's own files on GitHub,
   `https://github.com/yeroo/docxy/blob/main/<path>` (or `tree/main/`), is
   checked the same way against `<path>` under the root, offline (a line
   fragment, `#L12`, or any fragment after a `?query`, is not checked);
2. a `#fragment` on a Markdown target (or alone, for the file itself) must be
   one of that file's anchors: its headings slugged as GitHub does
   (lowercase, punctuation dropped, each space a `-`, a repeat `-1`, `-2`, ...)
   and its HTML `<a id>` / `<a name>` anchors. On an HTML target, any
   element's `id` and an `<a name>` are its anchors;
3. with `--external`, every http(s) target must answer 2xx or 3xx (HEAD,
   then GET when HEAD is refused). Not for CI: the network decides.

Other schemes (`mailto:` and the like) are not checked.

Standard library only; runs as `python3` on Linux and `python` on Windows.
"""

import argparse
import concurrent.futures
import html
import html.parser
import re
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
USER_AGENT = "docxy-link-check (+stdlib urllib)"

# Any indentation: a fence inside a list item is indented under it.
FENCE = re.compile(r"^[ \t]*(`{3,}|~{3,})")
ATX = re.compile(r"^ {0,3}(#{1,6})(?:[ \t]+(.*?))?(?:[ \t]+#+)?[ \t]*$")
SETEXT = re.compile(r"^ {0,3}(=+|-+)[ \t]*$")
# A footnote definition, `[^1]: text`, is not a link.
REF_DEF = re.compile(r"^ {0,3}\[(?!\^)([^\]]+)\]:[ \t]*(<[^>]*>|\S+)")
LIST_ITEM = re.compile(r"^[ \t]*([-*+]|\d+[.)])[ \t]")
HTML_ATTR = re.compile(
    r"<(a|img)\b[^>]*?\b(href|src)\s*=\s*(\"[^\"]*\"|'[^']*'|[^\s>]+)",
    re.IGNORECASE,
)
HTML_ANCHOR = re.compile(
    r"<a\b[^>]*?\b(?:id|name)\s*=\s*(\"[^\"]*\"|'[^']*'|[^\s>]+)", re.IGNORECASE
)
SCHEME = re.compile(r"^[a-zA-Z][a-zA-Z0-9+.-]*:")
# This repository's own files on GitHub, checked offline against the tree.
OWN_FILES = re.compile(r"^https://github\.com/yeroo/docxy/(?:blob|tree)/main/(.*)$")
LINE_FRAGMENT = re.compile(r"^L\d+(C\d+)?(-L\d+(C\d+)?)?$")
HTML_SUFFIXES = (".html", ".htm")


def is_html(path):
    return path.suffix.lower() in HTML_SUFFIXES


class HtmlScan(html.parser.HTMLParser):
    """An HTML text's links and anchors, from its parsed start tags, so
    quoting, comments and `<script>`/`<style>` content are the parser's:
    `href` on `<a>`, `src` and each `srcset` candidate on `<img>` and
    `<source>` as links; any element's `id` and an `<a name>` as anchors."""

    LINKS = {"a": ("href",), "img": ("src", "srcset"), "source": ("src", "srcset")}

    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.links = []  # (line, target)
        self.anchors = set()

    def handle_starttag(self, tag, attrs):
        line, _ = self.getpos()
        raw = self.get_starttag_text() or ""
        for name, value in attrs:
            if value is None:
                continue
            if name == "id" or (tag == "a" and name == "name"):
                self.anchors.add(value)
            if name not in self.LINKS.get(tag, ()):
                continue
            # The attribute's own line, for a tag that spans lines.
            at = re.search(r"\s" + re.escape(name) + r"\s*=", raw, re.IGNORECASE)
            number = line + (raw.count("\n", 0, at.start() + 1) if at else 0)
            if name == "srcset":
                targets = [c.split()[0] for c in value.split(",") if c.strip()]
            else:
                targets = [value.strip()]
            self.links.extend((number, t) for t in targets)

    handle_startendtag = handle_starttag


def html_scan(text):
    scan = HtmlScan()
    scan.feed(text)
    scan.close()
    return scan


def html_anchors(text):
    """Every anchor an HTML text defines: any element's `id` and an
    `<a name>`."""
    return html_scan(text).anchors


def html_links(text):
    """Every link of an HTML text, as (line, target): `<a href>`, and
    `<img>`/`<source>` `src` and `srcset` candidates."""
    return html_scan(text).links


def blank_code(text):
    """The text with fenced blocks and code spans blanked (each character a
    space, newlines kept), so positions and line numbers stay as they were."""
    out = []
    fence = None
    for line in text.split("\n"):
        m = FENCE.match(line)
        if fence is None and m:
            fence = m.group(1)
            out.append("")
        elif fence is not None:
            if m and m.group(1)[0] == fence[0] and len(m.group(1)) >= len(fence):
                if not line.strip().lstrip(fence[0]):
                    fence = None
            out.append("")
        else:
            out.append(blank_spans(line))
    return "\n".join(out)


def blank_spans(line):
    """The line with each code span (a run of n backticks to the next run of
    exactly n) blanked, its backticks included."""
    out = list(line)
    i = 0
    while i < len(line):
        if line[i] != "`":
            i += 1
            continue
        j = i
        while j < len(line) and line[j] == "`":
            j += 1
        ticks = line[i:j]
        close = re.compile(r"(?<!`)" + ticks + r"(?!`)")
        m = close.search(line, j)
        if not m:
            i = j
            continue
        for k in range(i, m.end()):
            out[k] = " "
        i = m.end()
    return "".join(out)


def heading_text(raw):
    """A heading's text as GitHub renders it, for slugging: code spans give
    their content as written (`Vec<T>` stays `Vec<T>`); outside them links
    and images give their text, tags go, entities are decoded, and the
    emphasis marks `*` and `_` (at a word's edge) go."""
    out = []
    for i, part in enumerate(re.split(r"(`+)(.*?)\1", raw)):
        # re.split with two groups yields text, ticks, code, text, ...
        kind = i % 3
        if kind == 1:
            continue
        if kind == 2:
            out.append(part)
            continue
        part = re.sub(r"!?\[([^\]]*)\]\([^)]*\)", r"\1", part)
        part = re.sub(r"<[^>]+>", "", part)
        part = html.unescape(part).replace("*", "")
        part = re.sub(r"(?<![^\W_])_+|_+(?![^\W_])", "", part)
        out.append(part)
    return "".join(out).strip()


def slug(text):
    """GitHub's anchor for a heading's rendered text."""
    s = text.lower()
    s = re.sub(r"[^\w\- ]", "", s)
    return s.replace(" ", "-")


def anchors(text):
    """Every anchor a Markdown text defines: its headings' slugs (repeats
    numbered as GitHub does) and its HTML `<a id>` / `<a name>` values."""
    found = set()
    seen = {}
    # Fenced blocks are blank in `lines`, so no line inside one is a heading;
    # a heading's own text is taken from `raw`, code spans and all.
    lines = blank_code(text).split("\n")
    raw = text.split("\n")
    headings = []
    for i, line in enumerate(lines):
        m = ATX.match(raw[i])
        if m and ATX.match(line):
            headings.append(m.group(2) or "")
            continue
        m = SETEXT.match(line)
        if m and i > 0 and lines[i - 1].strip() and not ATX.match(lines[i - 1]):
            prev = lines[i - 1]
            if LIST_ITEM.match(prev) or "|" in prev:
                continue  # a list item or a table row, not a heading
            headings.append(raw[i - 1].strip())
    for h in headings:
        base = slug(heading_text(h))
        n = seen.get(base, 0)
        seen[base] = n + 1
        found.add(base if n == 0 else f"{base}-{n}")
    for m in HTML_ANCHOR.finditer("\n".join(lines)):
        found.add(m.group(1).strip("\"'"))
    return found


def inline_targets(line):
    """The target of each `[...](target)` on a line, with its column."""
    out = []
    i = line.find("](")
    while i != -1:
        j = i + 2
        while j < len(line) and line[j] in " \t":
            j += 1
        if j < len(line) and line[j] == "<":
            end = line.find(">", j)
            if end != -1:
                out.append(line[j + 1 : end])
            i = line.find("](", j)
            continue
        depth = 0
        k = j
        while k < len(line):
            c = line[k]
            if c == "(":
                depth += 1
            elif c == ")":
                if depth == 0:
                    break
                depth -= 1
            elif c in " \t":
                break
            k += 1
        if k > j:
            out.append(line[j:k])
        i = line.find("](", k)
    return out


def links(text):
    """Every link target of a Markdown text outside code, as (line, target)."""
    found = []
    for number, line in enumerate(blank_code(text).split("\n"), 1):
        m = REF_DEF.match(line)
        if m:
            found.append((number, m.group(2).strip("<>")))
            continue
        for target in inline_targets(line):
            found.append((number, target))
        for m in HTML_ATTR.finditer(line):
            found.append((number, m.group(3).strip("\"'")))
    return found


class Checker:
    def __init__(self, root=ROOT):
        self.root = root
        self.anchor_cache = {}
        self.external = {}  # url -> [(file, line)]

    def anchors_of(self, path):
        key = path.resolve()
        if key not in self.anchor_cache:
            text = path.read_text(encoding="utf-8")
            self.anchor_cache[key] = (
                html_anchors(text) if is_html(path) else anchors(text)
            )
        return self.anchor_cache[key]

    def check_file(self, path):
        problems = []
        text = path.read_text(encoding="utf-8")
        shown = display(path, self.root)
        found = html_links(text) if is_html(path) else links(text)
        for number, target in found:
            where = f"{shown}:{number}"
            local = target
            if target.startswith(("http://", "https://")):
                self.external.setdefault(target, []).append(where)
                own = OWN_FILES.match(target)
                if not own:
                    continue
                local = "/" + own.group(1)
                # GitHub's own fragments (`#L12`, `#L3-L9`), and any on a
                # `?plain=1` view, are lines, not headings: the file only.
                path_part, _, frag = local.partition("#")
                if "?" in path_part or LINE_FRAGMENT.match(frag):
                    local = path_part
            if SCHEME.match(local):
                continue
            part, _, frag = local.partition("#")
            part = urllib.parse.unquote(part.partition("?")[0])
            if part:
                base = self.root if part.startswith("/") else path.parent
                dest = (base / part.lstrip("/")).resolve()
                if not dest.exists():
                    problems.append(f"{where}: {target}: no such file")
                    continue
            else:
                dest = path
            anchored = dest.suffix.lower() == ".md" or is_html(dest)
            if frag and dest.is_file() and anchored:
                frag = urllib.parse.unquote(frag)
                if frag not in self.anchors_of(dest):
                    problems.append(
                        f"{where}: {target}: no heading or anchor "
                        f"#{frag} in {display(dest, self.root)}"
                    )
        return problems

    def check_external(self, timeout, workers=8):
        problems = []

        def fetch(url):
            return url, status_of(url, timeout)

        with concurrent.futures.ThreadPoolExecutor(workers) as pool:
            for url, status in pool.map(fetch, sorted(self.external)):
                if not isinstance(status, int) or not 200 <= status < 400:
                    for where in self.external[url]:
                        problems.append(f"{where}: {url}: {status}")
        return problems


def status_of(url, timeout):
    """The HTTP status the URL answers (HEAD, then GET), or the error."""
    last = None
    for method in ("HEAD", "GET"):
        req = urllib.request.Request(
            url,
            method=method,
            # Some hosts (crates.io) answer 404 unless asked for a page.
            headers={"User-Agent": USER_AGENT, "Accept": "text/html,*/*;q=0.8"},
        )
        try:
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                return resp.status
        except urllib.error.HTTPError as e:
            last = e.code
        except (urllib.error.URLError, OSError, ValueError) as e:
            last = f"error: {getattr(e, 'reason', e)}"
    return last


def display(path, root):
    try:
        return path.resolve().relative_to(root.resolve()).as_posix()
    except ValueError:
        return str(path)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("files", nargs="+", type=Path)
    parser.add_argument(
        "--external", action="store_true", help="also fetch every http(s) link"
    )
    parser.add_argument("--timeout", type=float, default=20.0)
    parser.add_argument(
        "--root",
        type=Path,
        default=ROOT,
        help="what a /path target is under (default: this repository)",
    )
    args = parser.parse_args(argv)
    checker = Checker(args.root)
    problems = []
    for f in args.files:
        if not f.is_file():
            problems.append(f"{f}: no such file")
            continue
        problems.extend(checker.check_file(f))
    if args.external:
        problems.extend(checker.check_external(args.timeout))
    for p in problems:
        print(p)
    count = sum(len(v) for v in checker.external.values())
    print(
        f"{len(args.files)} file(s), {count} external link(s)"
        + (" fetched" if args.external else " not fetched")
        + f", {len(problems)} problem(s)",
        file=sys.stderr,
    )
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
