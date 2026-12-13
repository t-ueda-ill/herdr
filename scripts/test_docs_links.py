from __future__ import annotations

import json
import tempfile
import unittest
from pathlib import Path

from scripts.docs_links import check_docs_links, heading_slugs

REPO_ROOT = Path(__file__).resolve().parent.parent
NEXT_DOCS = REPO_ROOT / "docs" / "next" / "website" / "src" / "content" / "docs"


def write(root: Path, name: str, text: str) -> None:
    path = root / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


class HeadingSlugTests(unittest.TestCase):
    def test_slugs_follow_github_slugger_for_ascii_and_japanese(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(
                root,
                "doc.mdx",
                "## SSH and container panes\n\n## `herdr.toml` keys\n\n"
                "## SSH 越しのリモートアタッチ\n\n## 保存（ローカル）\n",
            )

            self.assertEqual(
                heading_slugs(root / "doc.mdx"),
                {
                    "ssh-and-container-panes",
                    "herdrtoml-keys",
                    "ssh-越しのリモートアタッチ",
                    "保存ローカル",
                },
            )

    def test_repeated_headings_get_numbered_slugs_and_fences_are_skipped(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root, "doc.mdx", "## Errors\n\n```sh\n## not a heading\n```\n\n## Errors\n")

            self.assertEqual(heading_slugs(root / "doc.mdx"), {"errors", "errors-1"})

    def test_numbered_slugs_skip_ids_already_taken(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root, "doc.mdx", "## Errors\n\n## Errors-1\n\n## Errors\n")

            self.assertEqual(heading_slugs(root / "doc.mdx"), {"errors", "errors-1", "errors-2"})


class DocsLinkTests(unittest.TestCase):
    def test_links_to_existing_pages_and_headings_pass(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root, "install.mdx", "## Update\n")
            write(root, "guide.mdx", "See [update](/docs/install/#update) and [top](#steps).\n\n## Steps\n")
            write(root, "ja/install.mdx", "## アップデート\n")
            write(root, "ja/guide.mdx", "[更新](/ja/docs/install/#アップデート)\n\n## 手順\n")

            self.assertEqual(check_docs_links(root), [])

    def test_missing_page_and_missing_heading_are_reported(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root, "install.mdx", "## Update\n")
            write(root, "guide.mdx", "[a](/docs/missing/) [b](/docs/install/#verify)\n")

            errors = check_docs_links(root)

            self.assertEqual(len(errors), 2)
            self.assertIn("/docs/missing/", errors[0])
            self.assertIn("/docs/install/#verify", errors[1])

    def test_translated_page_linking_to_another_locale_is_reported(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root, "install.mdx", "## Update\n")
            write(root, "ja/install.mdx", "## アップデート\n")
            write(root, "ja/guide.mdx", "[a](/docs/install/) [b](/docs/ja/install/)\n")

            errors = check_docs_links(root)

            self.assertEqual(len(errors), 2)
            self.assertTrue(all("/ja/docs/" in error for error in errors))

    def test_relative_page_links_are_reported(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root, "skill.mdx", "# Skill\n")
            write(root, "guide.mdx", "[skill](./skill/)\n")

            errors = check_docs_links(root)

            self.assertEqual(len(errors), 1)
            self.assertIn("./skill/", errors[0])

    def test_url_encoded_anchors_match_their_headings(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root, "ja/install.mdx", "## アップデート\n")
            write(
                root,
                "ja/guide.mdx",
                "[a](/ja/docs/install/#%E3%82%A2%E3%83%83%E3%83%97%E3%83%87%E3%83%BC%E3%83%88)"
                " [b](#%E6%89%8B%E9%A0%86)\n\n## 手順\n",
            )

            self.assertEqual(check_docs_links(root), [])

    def test_bare_relative_links_are_reported(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root, "guide.mdx", "[a](missing/) [b](https://example.com/) [c](mailto:a@example.com)\n")

            errors = check_docs_links(root)

            self.assertEqual(len(errors), 1)
            self.assertIn("missing/", errors[0])

    def test_links_inside_code_are_ignored(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root, "guide.mdx", "```md\n[x](/docs/missing/)\n```\n\n`[y](/docs/gone/)`\n")

            self.assertEqual(check_docs_links(root), [])

    def test_frontmatter_action_links_are_checked(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root, "install.mdx", "# Install\n")
            write(
                root,
                "index.mdx",
                "---\nhero:\n  actions:\n    - text: Install\n      link: /docs/install/\n"
                "    - text: Start\n      link: /docs/quick-start/\n---\n\n# Home\n",
            )

            errors = check_docs_links(root)

            self.assertEqual(len(errors), 1)
            self.assertIn("/docs/quick-start/", errors[0])

    def test_links_with_a_query_string_are_still_checked(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root, "install.mdx", "## Update\n")
            write(
                root,
                "guide.mdx",
                "[a](/docs/install/?from=guide#update) [b](/docs/missing/?from=guide#setup)\n",
            )

            errors = check_docs_links(root)

            self.assertEqual(len(errors), 1)
            self.assertIn("/docs/missing/", errors[0])

    def test_current_published_docs_have_no_broken_links(self) -> None:
        manifest = json.loads((REPO_ROOT / "docs" / "versions" / "manifest.json").read_text(encoding="utf-8"))
        current = REPO_ROOT / "docs" / "versions" / manifest["current"] / "website" / "src" / "content" / "docs"

        self.assertEqual(check_docs_links(current), [])

    def test_next_docs_have_no_broken_links(self) -> None:
        self.assertEqual(check_docs_links(NEXT_DOCS), [])


if __name__ == "__main__":
    unittest.main()
