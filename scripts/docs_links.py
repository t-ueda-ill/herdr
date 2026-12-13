"""Check that links between docs pages point at pages and headings that exist.

English pages live at the docs root and are served under `/docs/<slug>/`;
each locale directory (such as `ja/`) is served under `/<locale>/docs/<slug>/`.
"""

from __future__ import annotations

import argparse
import re
import sys
import unicodedata
from urllib.parse import unquote
from pathlib import Path


DEFAULT_LOCALES = ("ja",)

LINK = re.compile(r"\]\(([^)\s]+)\)|href=\"([^\"]+)\"")
INLINE_CODE = re.compile(r"`[^`\n]*`")
HEADING = re.compile(r"^(#{1,6})[ \t]+(.*?)[ \t#]*$")
MARKDOWN_LINK = re.compile(r"\[([^\]]*)\]\([^)]*\)")
HTML_TAG = re.compile(r"<[^>]+>")
DOCS_URL = re.compile(
    r"^/(?:(?P<locale>[a-z]{2}(?:-[a-z]{2})?)/)?docs/(?P<slug>[^#?]*)(?:\?[^#]*)?(?:#(?P<anchor>.*))?$"
)
FRONTMATTER_LINK = re.compile(r"^\s*(?:-\s+)?link:\s*['\"]?([^'\"\s]+)['\"]?\s*$")
URL_SCHEME = re.compile(r"^[A-Za-z][A-Za-z0-9+.-]*:")
MISPLACED_LOCALE = re.compile(r"^/docs/(?P<locale>[a-z]{2}(?:-[a-z]{2})?)/")


def slugify(text: str) -> str:
    # Mirrors github-slugger, which Starlight uses for heading ids: lowercase,
    # drop punctuation and symbols (full-width ones too), spaces become `-`.
    kept = []
    for char in text.lower():
        if char in "-_ ":
            kept.append(char)
            continue
        category = unicodedata.category(char)
        if category[0] in "PSC" or category in ("Zl", "Zp"):
            continue
        kept.append(char)
    return "".join(kept).replace(" ", "-")


def heading_text(raw: str) -> str:
    text = MARKDOWN_LINK.sub(r"\1", raw)
    text = HTML_TAG.sub("", text)
    return text.replace("`", "").strip()


def split_frontmatter(path: Path) -> tuple[list[str], list[str]]:
    lines = path.read_text(encoding="utf-8").splitlines()
    if lines and lines[0].strip() == "---":
        for index, line in enumerate(lines[1:], start=1):
            if line.strip() == "---":
                return lines[1:index], lines[index + 1 :]
    return [], lines


def prose_lines(path: Path):
    in_fence = False
    for line in split_frontmatter(path)[1]:
        stripped = line.lstrip()
        if stripped.startswith("```") or stripped.startswith("~~~"):
            in_fence = not in_fence
            continue
        if not in_fence:
            yield line


def heading_slugs(path: Path) -> set[str]:
    slugs: set[str] = set()
    seen: dict[str, int] = {}
    for line in prose_lines(path):
        match = HEADING.match(line.lstrip())
        if not match:
            continue
        base = slugify(heading_text(match.group(2)))
        slug = base
        # Why not count per base only: github-slugger also skips a suffix that
        # an earlier heading already produced, such as a literal "Errors-1".
        while slug in slugs:
            seen[base] = seen.get(base, 0) + 1
            slug = f"{base}-{seen[base]}"
        slugs.add(slug)
    for line in prose_lines(path):
        slugs.update(re.findall(r"\bid=\"([^\"]+)\"", line))
    return slugs


def page_locale(docs_root: Path, path: Path, locales: tuple[str, ...]) -> str | None:
    relative = path.relative_to(docs_root)
    if len(relative.parts) > 1 and relative.parts[0] in locales:
        return relative.parts[0]
    return None


def target_page(docs_root: Path, locale: str | None, slug: str) -> Path | None:
    base = docs_root / locale if locale else docs_root
    slug = slug.strip("/")
    candidates = [base / f"{slug}.mdx", base / slug / "index.mdx"] if slug else [base / "index.mdx"]
    return next((candidate for candidate in candidates if candidate.is_file()), None)


def page_links(path: Path):
    # Starlight frontmatter such as `hero.actions[].link` renders as buttons.
    for line in split_frontmatter(path)[0]:
        match = FRONTMATTER_LINK.match(line)
        if match:
            yield match.group(1)
    for line in prose_lines(path):
        for match in LINK.finditer(INLINE_CODE.sub("", line)):
            yield match.group(1) or match.group(2)


def check_docs_links(docs_root: Path, locales: tuple[str, ...] = DEFAULT_LOCALES) -> list[str]:
    errors: list[str] = []
    slug_cache: dict[Path, set[str]] = {}

    def has_anchor(page: Path, anchor: str) -> bool:
        if page not in slug_cache:
            slug_cache[page] = heading_slugs(page)
        # Why decode: a link copied from the browser percent-encodes Japanese.
        return unquote(anchor) in slug_cache[page]

    for path in sorted(docs_root.rglob("*.mdx")):
        locale = page_locale(docs_root, path, locales)
        expected_prefix = f"/{locale}/docs/" if locale else "/docs/"
        name = path.relative_to(docs_root).as_posix()
        for link in page_links(path):
            where = f"{name}: link {link}"
            if link.startswith("#"):
                if link[1:] and not has_anchor(path, link[1:]):
                    errors.append(f"{where}: no such heading on this page")
                continue
            if not link.startswith("/") and not URL_SCHEME.match(link):
                errors.append(f"{where}: use an absolute {expected_prefix} link")
                continue
            if MISPLACED_LOCALE.match(link) or (link.startswith("/") and DOCS_URL.match(link) and not link.startswith(expected_prefix)):
                errors.append(f"{where}: link to the same locale with {expected_prefix}")
                continue
            match = DOCS_URL.match(link)
            if not match:
                continue
            page = target_page(docs_root, match.group("locale"), match.group("slug"))
            if page is None:
                errors.append(f"{where}: no such page")
                continue
            anchor = match.group("anchor")
            if anchor and not has_anchor(page, anchor):
                errors.append(f"{where}: no such heading in {page.relative_to(docs_root).as_posix()}")

    return errors


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--docs-root", type=Path, required=True)
    args = parser.parse_args(argv)
    errors = check_docs_links(args.docs_root)
    for error in errors:
        print(error, file=sys.stderr)
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
