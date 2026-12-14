"""Check what users can read and run with the installed distribution."""

from dataclasses import is_dataclass
import doctest
from importlib.metadata import metadata
from importlib.resources import files
import inspect
from pathlib import Path
import re
import subprocess
import sys
import unittest

import qasmkit as q


class DocumentationTests(unittest.TestCase):
    def test_help_for_public_api(self):
        for name in q.__all__:
            if name.startswith("_"):
                continue
            obj = getattr(q, name)
            with self.subTest(name=name):
                self.assertTrue(obj.__doc__)
                if name == "SYNTAX_SCHEMA_VERSION":
                    self.assertEqual(obj, 1)
                    continue
                if not isinstance(obj, type):
                    self.assertIn("Returns:", obj.__doc__)
                    self.assertIn("Raises:", obj.__doc__)
                    for parameter in inspect.signature(obj).parameters:
                        self.assertIn(f"{parameter}:", obj.__doc__)
                    continue
                for key, member in vars(obj).items():
                    if not key.startswith("_"):
                        # Slotted dataclasses document fields in Attributes.
                        if is_dataclass(obj) and key in obj.__annotations__:
                            self.assertIn(f"{key}:", obj.__doc__)
                        else:
                            self.assertTrue(member.__doc__, f"{name}.{key}")

    def test_docstring_examples(self):
        failures, attempted = doctest.testmod(q)
        self.assertGreater(attempted, 0)
        self.assertEqual(failures, 0)

    def test_package_readme_examples(self):
        readme = Path(__file__).resolve().parents[1] / "README.md"
        if not readme.exists():  # sdist may relocate the readme to the root.
            readme = Path(__file__).resolve().parents[3] / "README.md"
        text = metadata("qasmkit")["Description"].replace("\r\n", "\n")
        self.assertEqual(text.strip(), readme.read_text(encoding="utf-8").strip())
        self.run_examples(text)

    def test_tutorial_examples(self):
        tutorial = Path(__file__).resolve().parents[3] / "docs/python.md"
        if tutorial.exists():
            self.run_examples(tutorial.read_text(encoding="utf-8"))

    def test_installed_guides(self):
        guides = files(q) / "guides"
        for name in ("syntax", "editing", "extensions", "editor"):
            with self.subTest(guide=name):
                filename = f"python-{name}.md"
                text = (guides / filename).read_text(encoding="utf-8")
                source = Path(__file__).resolve().parents[3] / "docs" / filename
                if source.exists():
                    self.assertEqual(text, source.read_text(encoding="utf-8"))
                self.run_examples(text)

    def run_examples(self, text):
        examples = re.findall(r"^```python\n(.*?)^```$", text, re.M | re.S)
        self.assertTrue(examples)
        for number, source in enumerate(examples, 1):
            with self.subTest(example=number):
                run = subprocess.run(
                    [sys.executable, "-I", "-X", "utf8", "-c", source],
                    capture_output=True, timeout=30,
                )
                self.assertEqual(run.returncode, 0, run.stderr.decode("utf-8", "replace"))
