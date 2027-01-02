"""Check the regular expressions in .github/scripts."""
import ast
from pathlib import Path
import re
import unittest
import warnings

try:
    from re import _constants as constants, _parser as parser
except ImportError:  # Python 3.10
    import sre_constants as constants
    import sre_parse as parser

ROOT = Path(__file__).resolve().parents[3]
# Where an alternative begins and ends, with the anchors for that place.
EDGES = ((0, {constants.AT_BEGINNING, constants.AT_BEGINNING_STRING}), (-1, {constants.AT_END, constants.AT_END_STRING}))


def parts_of(value):
    """The parsed patterns in `value`, which is what the parser gives for one piece of a pattern."""
    if isinstance(value, parser.SubPattern):
        yield value
    elif isinstance(value, (tuple, list)):
        for inner in value:
            yield from parts_of(inner)


def has_loose_anchor(parsed):
    """Whether an anchor belongs to some alternatives of an alternation and not to the others, as in `^a|b`."""
    for kind, value in parsed:
        if kind is constants.BRANCH:
            for edge, anchors in EDGES:
                anchored = [len(part) > 0 and part[edge][0] is constants.AT and part[edge][1] in anchors for part in value[1]]
                if any(anchored) and not all(anchored):
                    return True
        if any(has_loose_anchor(part) for part in parts_of(value)):
            return True
    return False


def string_literals(source):
    """Yield the line and text of each string literal except docstrings."""
    def visit(node):
        if isinstance(node, ast.Constant) and isinstance(node.value, str):
            yield node.lineno, node.value
        elif isinstance(node, ast.JoinedStr):
            yield node.lineno, "".join(part.value if isinstance(part, ast.Constant) else "x" for part in node.values)
        else:
            docstring = None
            if isinstance(node, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)):
                if ast.get_docstring(node) is not None:
                    docstring = node.body[0]
            for child in ast.iter_child_nodes(node):
                if child is not docstring:
                    yield from visit(child)

    yield from visit(ast.parse(source))


def is_loose_pattern(text):
    """Check for a loose anchor under both parsing modes."""
    with warnings.catch_warnings():
        warnings.simplefilter("ignore")
        try:
            return all(has_loose_anchor(parser.parse(text, flags)) for flags in (0, re.VERBOSE))
        except (re.error, OverflowError, RecursionError):
            return False


class PatternTests(unittest.TestCase):
    def test_an_anchor_belongs_to_every_alternative(self):
        loose = []
        for path in sorted((ROOT / ".github/scripts").rglob("*.py")):
            if path == Path(__file__).resolve():
                continue
            for line, text in string_literals(path.read_text(encoding="utf-8")):
                if is_loose_pattern(text):
                    loose.append(f"{path.relative_to(ROOT)}:{line}: {text}")
        self.assertEqual(loose, [], "write ^(?:a|b) for ^a|b, or search for each alternative by itself")

    def test_loose_anchors_are_found(self):
        for pattern in (r"^a|b", r"a|b$", r"^a|b|c$", r"(.*?)(?=^\[|\Z)", r"x(\Aa|b)", r"(?:^a|b)*", r"(?P<name>a|b$)", r"(?i)^a|b"):
            self.assertTrue(has_loose_anchor(parser.parse(pattern)), pattern)
        for pattern in (r"^(?:a|b)$", r"^a$|^b$", r"(?:^a|^b)", r"a|b", r"\ba|b", r"^[a|b]", r"^a\|b", r"[\]|]^", "(?x)a # | b$"):
            self.assertFalse(has_loose_anchor(parser.parse(pattern)), pattern)

    def test_string_literals_are_read_except_docstrings(self):
        source = '''"""A module docstring."""
from re import search
PATTERN = "^a|b"
def find(text, value):
    """A function docstring."""
    local = "^c|d"
    search("^e|f", text)
    return rf"^{value}|g"
'''
        self.assertEqual(
            list(string_literals(source)),
            [(3, "^a|b"), (6, "^c|d"), (7, "^e|f"), (8, "^x|g")],
        )


if __name__ == "__main__":
    unittest.main()
