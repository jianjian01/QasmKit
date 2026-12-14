"""Public workflows against an installed qasmkit wheel."""

import gc
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory

import qasmkit


# Header spelling, effective version, register, standard library, missing, cycle.
DIALECTS = (
    ("2.0", "2.0", "qreg q[1];", "qelib1.inc", "Q2I001", "Q2I002"),
    ("3", "3.0", "qubit[1] q;", "stdgates.inc", "Q3I002", "Q3I001"),
    ("3.1", "3.1", "qubit[1] q;", "stdgates.inc", "Q3I002", "Q3I001"),
)
GATE = "gate prep a { U(0, 0, 0) a; }"


def snapshot(program):
    return program.version, tuple((s.id, s.name, s.text) for s in program.sources)


class WorkflowTests(unittest.TestCase):
    def test_verified_program_and_loads(self):
        for header, version, register, library, *_ in DIALECTS:
            with self.subTest(version=version):
                source = (
                    f'OPENQASM {header};\ninclude "{library}";\n'
                    f'include "prep.inc";\n{register}\nprep q[0]; h q[0];'
                )
                files = {"prep.inc": GATE, library: "invalid!"}
                result = qasmkit.analyze(source, includes=files)
                self.assertTrue(result.ok, result.diagnostics)
                self.assertFalse(result.diagnostics_truncated)
                self.assertEqual(result.version, version)
                program = result.require_program()
                self.assertIsInstance(program, qasmkit.Program)
                self.assertEqual(program.version, version)
                self.assertEqual(program.sources[0].text, source)
                self.assertIn(GATE, [s.text for s in program.sources])
                self.assertEqual(snapshot(program), snapshot(result.program))
                direct = qasmkit.loads(source, includes=files)
                self.assertEqual(snapshot(program), snapshot(direct))

    def test_relative_resolution_then_virtual_root_fallback(self):
        for header, version, register, *_ in DIALECTS:
            with self.subTest(version=version):
                source = (
                    f'OPENQASM {header};\ninclude "lib/a.inc";\n'
                    f'{register}\nprep q[0];'
                )
                files = {
                    "project/lib/a.inc": 'include "../b.inc";',
                    "lib/a.inc": "invalid!",
                    "project/b.inc": 'include "prep.inc";',
                    "prep.inc": GATE,
                }
                program = qasmkit.loads(
                    source, source_id="project/main.qasm",
                    filename="display/only.qasm", includes=files,
                )
                files.clear()
                self.assertEqual(program.sources[0].name, "display/only.qasm")
                self.assertEqual(
                    {s.name for s in program.sources[1:]},
                    {"project/lib/a.inc", "project/b.inc", "prep.inc"},
                )

    def test_prefixed_standard_name_requires_virtual_file(self):
        for header, version, register, library, missing, _ in DIALECTS:
            with self.subTest(version=version):
                source = (
                    f'OPENQASM {header};\ninclude "./{library}";\n'
                    f'{register}\nprep q[0];'
                )
                result = qasmkit.analyze(source)
                self.assertIn(missing, [d.code for d in result.diagnostics])
                program = qasmkit.loads(source, includes={library: GATE})
                self.assertEqual(program.sources[1].text, GATE)

    def test_normalized_collisions(self):
        for files in (
            {"prj/lib/../main.qasm": GATE},
            {"prj/a.inc": GATE, "prj/./a.inc": GATE},
        ):
            with self.subTest(files=files), self.assertRaises(ValueError):
                qasmkit.analyze(
                    "OPENQASM 3;", source_id="prj/main.qasm", includes=files
                )

    def test_root_cycle_diagnostic_and_exception(self):
        for header, version, _, _, missing, cycle in DIALECTS:
            with self.subTest(version=version):
                source = f'OPENQASM {header};\ninclude "a.inc";'
                child = '// comment\n  include "main.qasm";'
                options = dict(
                    filename="editor.qasm", source_id="prj/main.qasm",
                    includes={"prj/a.inc": child},
                )
                result = qasmkit.analyze(source, **options)
                self.assertFalse(result.ok)
                self.assertIsNone(result.program)
                self.assertEqual(result.version, version)
                codes = [d.code for d in result.diagnostics]
                self.assertNotIn(missing, codes)
                self.assertIn(cycle, codes)
                diagnostic = result.diagnostics[codes.index(cycle)]
                self.assertEqual(diagnostic.phase, "analysis")
                self.assertEqual(diagnostic.severity, "error")
                span = diagnostic.primary
                self.assertEqual(span.filename, "prj/a.inc")
                self.assertEqual(result.sources[span.source_id].text, child)
                expected = '"main.qasm"' if version == "2.0" else 'include "main.qasm";'
                self.assertEqual(span.text(), expected)
                self.assertEqual((span.line, span.column), (2, 11 if version == "2.0" else 3))
                self.assertEqual(span.start, child.index(expected))
                self.assertEqual(span.end, span.start + len(expected))
                self.assertIn(
                    ("editor.qasm", 'include "a.inc";'),
                    [(label.span.filename, label.span.text())
                     for label in diagnostic.labels if label.style == "secondary"],
                )
                for call in (result.require_program, lambda: qasmkit.loads(source, **options)):
                    with self.assertRaises(qasmkit.QasmError) as caught:
                        call()
                    error = caught.exception
                    self.assertFalse(error.analysis.ok)
                    self.assertEqual([d.code for d in error.diagnostics], codes)
                    self.assertEqual(
                        error.analysis.diagnostics[codes.index(cycle)].primary.text(),
                        expected,
                    )

    def test_semantic_errors_prevent_program_and_recover(self):
        for header, version, register, *_ in DIALECTS:
            with self.subTest(version=version):
                source = f"OPENQASM {header};\n{register}\n{register}\n{register}"
                result = qasmkit.analyze(source)
                self.assertFalse(result.ok)
                self.assertIsNone(result.program)
                code = "Q2S002" if version == "2.0" else "Q3S001"
                duplicates = [d for d in result.diagnostics if d.code == code]
                self.assertEqual([d.primary.line for d in duplicates], [3, 4])
                with self.assertRaises(qasmkit.QasmError):
                    result.require_program()

    def test_load_only_reads_root(self):
        with TemporaryDirectory() as directory:
            root = Path(directory) / "other.qasm"
            (root.parent / "prep.inc").write_text(GATE, encoding="utf-8", newline="\n")
            for header, version, register, _, missing, _ in DIALECTS:
                with self.subTest(version=version):
                    source = (
                        f'OPENQASM {header};\ninclude "prep.inc";\n'
                        f'{register}\nprep q[0];'
                    )
                    root.write_text(source, encoding="utf-8", newline="\n")
                    with self.assertRaises(qasmkit.QasmError) as caught:
                        qasmkit.load(root)
                    self.assertIn(missing, [d.code for d in caught.exception.diagnostics])
                    program = qasmkit.load(
                        root, source_id="virtual/main.qasm",
                        includes={"virtual/prep.inc": GATE},
                    )
                    self.assertEqual(program.version, version)
                    self.assertEqual(program.sources[0].name, str(root))
                    self.assertEqual(program.sources[0].text, source)

    def test_read_only_results(self):
        result = qasmkit.analyze('OPENQASM 3; include "missing.inc";')
        program = qasmkit.loads("OPENQASM 3; qubit q;")
        diagnostic = result.diagnostics[0]
        for sequence in (
            result.sources, result.diagnostics, program.sources,
            diagnostic.labels, diagnostic.notes,
        ):
            self.assertIsInstance(sequence, tuple)
        for obj, field in (
            (result, "ok"), (result, "program"), (result, "diagnostics"),
            (program, "version"), (program, "sources"),
            (program.sources[0], "text"), (diagnostic, "code"),
            (diagnostic.primary, "start"), (diagnostic.labels[0], "style"),
        ):
            with self.subTest(field=field), self.assertRaises(AttributeError):
                setattr(obj, field, getattr(obj, field))

    def test_spans_retain_their_own_snapshot_across_threads(self):
        def analyze_missing(name):
            source = f'OPENQASM 3; include "{name}.inc";'
            return qasmkit.analyze(source).diagnostics[0].primary

        with ThreadPoolExecutor(max_workers=4) as pool:
            spans = list(pool.map(analyze_missing, range(10)))
        gc.collect()
        self.assertEqual({s.source_id for s in spans}, {0})
        with ThreadPoolExecutor(max_workers=2) as pool:
            texts = list(pool.map(lambda s: s.text(), spans))
        self.assertEqual(texts, [f'include "{i}.inc";' for i in range(10)])
