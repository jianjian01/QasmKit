"""Boundary conditions of the Python API, run against the installed wheel."""

import unittest
from importlib import metadata, resources
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import qasmkit as q


class ContractTests(unittest.TestCase):
    def test_installed_exports_and_typing(self):
        package = resources.files(q)
        for name in ("py.typed", "_native.pyi"):
            self.assertTrue((package / name).is_file())
        self.assertEqual(q.__version__, metadata.version("qasmkit"))
        for name in q.__all__:
            self.assertIsNotNone(getattr(q, name))
        self.assertIsInstance(q.loads("OPENQASM 3;"), q.Program)

    def test_normalized_versions(self):
        for raw, version in (
            ("2.00", "2.0"), ("03", "3.0"), ("3.00", "3.0"), ("03.01", "3.1")
        ):
            body = "qreg q[1];" if version == "2.0" else "qubit q;"
            source = f"// OPENQASM 4;\r\nOPENQASM {raw}; {body}"
            self.assertEqual(q.loads(source).version, version)
            self.assertEqual(q.loads(body, version=version).version, version)
        self.assertEqual(q.loads("/* OPENQASM 2.0; */ OPENQASM 3;").version, "3.0")

    def test_dispatch_errors(self):
        for source, version, token in (
            ("", "auto", ""), ("qubit q;", "auto", "q"),
            ("OPENQASM 3.1;", "3.0", "3.1"), ("OPENQASM 2.0;", "3.1", "2.0"),
            ("OPENQASM 3.2;", "auto", "3.2"), ("OPENQASM 02.0;", "auto", "02.0"),
            ("OPENQASM 3", "auto", ""), ("OPENQASM ;", "auto", ";"),
            ("\ufeffOPENQASM 3;", "auto", "\ufeff"), ("/* λ", "2.0", "/* λ"),
        ):
            with self.subTest(source=source):
                result = q.analyze(source, version=version)
                self.assertFalse(result.ok)
                self.assertIsNone(result.version)
                self.assertIsNone(result.program)
                error, = result.diagnostics
                self.assertEqual((error.phase, error.code), ("dispatch", "PY001"))
                self.assertEqual(error.primary.text(), token)

    def test_unicode_and_crlf(self):
        source = "// 😀α\r\nOPENQASM 3.2;"
        result = q.analyze(source, filename="editor.qasm")
        file, = result.sources
        self.assertEqual(file.line_col(7), (1, 5))
        self.assertEqual(file.utf16_position(7), (0, 5))
        for offset in (9, 10):
            self.assertEqual(file.line_col(offset), (1, 6))
            self.assertEqual(file.utf16_position(offset), (0, 6))
        self.assertEqual(file.line_col(11), (2, 1))
        self.assertEqual(file.line_col(len(source.encode())), (2, 14))
        for offset in (-1, 4, 8, len(source.encode()) + 1):
            for locate in (file.line_col, file.utf16_position):
                with self.assertRaises(ValueError):
                    locate(offset)
        span = result.diagnostics[0].primary
        self.assertEqual((span.start, span.end, span.line, span.column), (20, 23, 2, 10))
        with self.assertRaisesRegex(q.QasmError, "editor.qasm:2:10"):
            result.require_program()

    def test_no_second_analysis(self):
        with patch.object(q._native, "analyze", wraps=q._native.analyze) as analyze:
            result = q.analyze("OPENQASM 3;")
            self.assertIs(result.program, result.require_program())
            self.assertIs(result.sources, result.program.sources)
            self.assertEqual(analyze.call_count, 1)
            q.loads("OPENQASM 3;")
            self.assertEqual(analyze.call_count, 2)

    def test_known_truncation(self):
        for source in (
            "OPENQASM 2.0; qreg q[1];" + "foo q;" * 1026,
            "OPENQASM 2.0;" + 'include "a";' * 3000,
            "OPENQASM 3;" + "qubit q;" * 200,
        ):
            result = q.analyze(source)
            self.assertTrue(result.diagnostics_truncated)
            self.assertFalse(result.ok)
            self.assertIsNone(result.program)
            self.assertLessEqual(len(result.diagnostics), 1024)

    def test_invalid_arguments(self):
        for includes in ([], {"a": b""}, {1: ""}):
            with self.assertRaises(TypeError):
                q.analyze("", includes=includes)
        with self.assertRaises(TypeError):
            q.analyze(b"OPENQASM 3;")
        with self.assertRaises(ValueError):
            q.analyze("", version="3.2")
        for path in ("", "/abs", "../a", "a/", "c:\\x", "a\0b", "x" * 4097):
            with self.assertRaises(ValueError):
                q.analyze("", source_id=path)
            with self.assertRaises(ValueError):
                q.analyze("", includes={path: ""})

    def test_lazy_includes_stop_at_byte_limit(self):
        class Files(dict):
            def items(self):
                for key in "abc":
                    yield key, "x" * (8 << 20)
                raise AssertionError("read beyond the byte limit")

        with self.assertRaisesRegex(ValueError, "byte budget"):
            q.analyze("OPENQASM 3;", includes=Files())

    def test_input_budgets(self):
        full = "α" * (4 << 20)
        with self.assertRaises(ValueError):
            q.analyze(full + "x")
        for files in (
            {"a": full + "x"}, {"a": full, "b": full, "c": "x"},
            {str(i): "" for i in range(257)},
        ):
            with self.assertRaises(ValueError):
                q.analyze("OPENQASM 3;", includes=files)

    def test_file_errors_and_exact_snapshot(self):
        with TemporaryDirectory() as directory:
            root = Path(directory) / "main.qasm"
            with self.assertRaises(FileNotFoundError):
                q.load(root)
            root.write_bytes(b"\xff")
            with self.assertRaises(UnicodeDecodeError):
                q.load(root)
            root.write_bytes(b" " * ((8 << 20) + 1))
            with self.assertRaises(ValueError):
                q.load(root)
            root.write_bytes(b"OPENQASM 3;\r\n")
            self.assertEqual(q.load(root).sources[0].text, "OPENQASM 3;\r\n")

    def test_exact_diagnostic_boundary(self):
        for count in (1024, 1025):
            result = q.analyze('OPENQASM 2.0;' + 'include "a";' * count)
            self.assertEqual(len(result.diagnostics), 1024)
            self.assertEqual(result.diagnostics_truncated, count > 1024)
            self.assertFalse(result.ok)

    def test_semantic_error_in_virtual_file(self):
        result = q.analyze(
            'OPENQASM 3; include "g.inc";',
            includes={"g.inc": "gate g a { bad a; }"},
        )
        diagnostic, = result.diagnostics
        self.assertEqual(diagnostic.code, "Q3S002")
        self.assertEqual(diagnostic.primary.filename, "g.inc")
        self.assertEqual(diagnostic.primary.text(), "bad")
        self.assertIn(
            ("secondary", "<input>", 'include "g.inc";'),
            [(label.style, label.span.filename, label.span.text())
             for label in diagnostic.labels if label.span],
        )

    def test_reverse_utf16_index(self):
        text = "// " + ("λa😀" * 500) + "\r\n// hi\r\n"
        file = q.lex(text, version="3.1").source
        byte = 0
        for index, char in enumerate(text):
            if not (char == "\n" and text[index - 1] == "\r"):
                self.assertEqual(file.offset_at(*file.utf16_position(byte)), byte)
            byte += len(char.encode())
        self.assertEqual(file.offset_at(2, 0), byte)
        for coords in [(0, 6), (0, -1), (0, 2004), (3, 0)]:
            with self.assertRaises(ValueError):
                file.offset_at(*coords)
