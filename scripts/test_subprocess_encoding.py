import ast
import pathlib
import unittest

SCRIPTS = pathlib.Path(__file__).resolve().parent


def text_calls_without_encoding(source: str) -> list[int]:
    """Lines of calls that decode output as text without naming the encoding."""
    lines = []
    for node in ast.walk(ast.parse(source)):
        if not isinstance(node, ast.Call):
            continue
        keywords = {keyword.arg: keyword.value for keyword in node.keywords}
        decodes = any(
            isinstance(keywords.get(name), ast.Constant) and keywords[name].value is True
            for name in ("text", "universal_newlines")
        )
        if decodes and "encoding" not in keywords:
            lines.append(node.lineno)
    return lines


class SubprocessEncodingTests(unittest.TestCase):
    def test_a_text_call_without_an_encoding_is_found(self):
        self.assertEqual(
            text_calls_without_encoding(
                "run(['git'], text=True)\nrun(['git'], text=True, encoding='utf-8')\n"
            ),
            [1],
        )

    def test_scripts_name_the_encoding_of_every_text_subprocess(self):
        # Windows decodes with its ANSI code page by default, and git, gh and
        # cargo print UTF-8, so an unnamed encoding breaks on the first
        # non-ASCII byte there.
        found = [
            f"{path.name}:{line}"
            for path in sorted(SCRIPTS.glob("*.py"))
            for line in text_calls_without_encoding(path.read_text(encoding="utf-8"))
        ]
        self.assertEqual(found, [])


if __name__ == "__main__":
    unittest.main()
