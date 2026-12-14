"""Exercise inference as an SDK consuming an installed wheel would."""

from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import qasmkit as q


class ExpressionTests(unittest.TestCase):
    def check_types(self, text, expected):
        model = q.loads(text).semantic
        root = q.parse(text).require_root()
        by_range = {}
        for expr in model.expressions:
            self.assertIsInstance(expr, q.Expression)
            self.assertIsInstance(expr.type, q.SemanticType, expr.span.text())
            span = expr.span
            self.assertEqual(expr.type, model.type_at(span.start, span.end))
            by_range[span.start, span.end] = expr.type
        nodes = {}
        for node in q.walk(root):
            ty = model.type_of(node)
            if ty is not None:
                nodes[node.span.start, node.span.end] = ty
        self.assertEqual(nodes, by_range)
        observed = {e.span.text(): e.type.name for e in model.expressions}
        for spelling, name in expected.items():
            self.assertEqual(observed[spelling], name, spelling)
        self.assertIsNone(model.type_of(root))
        return model

    def test_qasm2_groups_formals_and_nested_operators(self):
        text = ("OPENQASM 2.0; gate g(t) a { U(-sin((t/pi)),0,1.0) a; } "
                "qreg q[1]; g(pi/2) q;")
        model = self.check_types(text, {key: "angle" for key in (
            "-sin((t/pi))", "sin((t/pi))", "(t/pi)", "t/pi", "t", "pi", "0", "1.0", "pi/2", "2"
        )})
        self.assertEqual(len(model.expressions), 11)
        self.assertEqual(len({e.type for e in model.expressions}), 1)
        self.assertTrue(all(e.instance is None for e in model.expressions))

    def test_qasm3_scalar_types_and_scopes(self):
        for version in ("3.0", "3.1"):
            text = f"""OPENQASM {version};
            int[8] i; float x=sin(i); complex z=1im; duration d=durationof({{reset $0;}});
            bit[2] b="10"; bool a=!(false); uint[8] n=1; angle θ=pi/2;
            if (n > 0) {{ bool i; i; }} i; int k=int(x);
            """
            model = self.check_types(text, {
                "8": "int", "sin(i)": "float", "1im": "complex", "$0": "qubit",
                "durationof({reset $0;})": "duration", '"10"': "bit", "!(false)": "bool",
                "(false)": "bool", "false": "bool", "n": "uint", "n > 0": "bool",
                "int(x)": "int",
            })
            self.assertEqual([(e.type.name, e.type.width) for e in model.expressions
                              if e.span.text() == "i"], [("int", 8), ("bool", None), ("int", 8)])

    def test_arrays_timing_measurements_and_selections(self):
        text = """OPENQASM 3.1;
        include "stdgates.inc";
        array[int[8],2,2] a={{1,2},{3,4}};
        qubit[3] q; bit[2] c=measure q[0:1];
        x[2ns] q[{0,2}];
        for int j in [0:1:1] { a[j,1]=a[0,0]; }
        def read(qubit r) -> bit { return measure r; }
        """
        model = self.check_types(text, {
            "a[j,1]": "int", "{{1,2},{3,4}}": "int", "q[0:1]": "qubit",
            "measure q[0:1]": "bit", "measure r": "bit", "2ns": "duration",
        })
        types = {e.span.text(): e.type for e in model.expressions}
        self.assertNotIn("x[2ns]", types)
        self.assertNotIn("x", types)
        self.assertEqual(types["a"].shape, (2, 2))
        self.assertEqual(types["{1,2}"].shape, (2,))
        self.assertEqual(types["a[j,1]"].width, 8)
        self.assertTrue(types["measure r"].scalar)
        self.assertFalse(types["measure q[0:1]"].scalar)
        self.assertEqual(types["q[{0,2}]"].width, 2)

    def test_partial_inference_and_repeated_include(self):
        src = 'OPENQASM 3.1; include "use.inc"; int v; include "use.inc";'
        result = q.analyze(src, includes={"use.inc": "v;"})
        self.assertFalse(result.ok)
        model = result.semantic
        first, second = model.expressions
        self.assertIsNone(first.type)
        self.assertEqual(second.type.name, "int")
        self.assertEqual((first.instance, second.instance), (1, 2))
        node = q.parse("v;", version="3.1").require_root().child("statement").child("value")
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            model.type_of(node, source_id=1)
        self.assertEqual(model.type_of(node, source_id=1, instance=2), second.type)
        self.assertIsNone(model.type_at(0, 1, source_id=1, instance=1))
        with self.assertRaises(IndexError):
            model.type_of(node, source_id=1, instance=0)
        for source in ("OPENQASM 2.0; qreg q[1]; U(missing+1,0,0) q;",
                       "OPENQASM 3.1; int i=missing+1;"):
            result = q.analyze(source)
            self.assertFalse(result.ok)
            table = {e.span.text(): e.type for e in result.semantic.expressions}
            self.assertIsNone(table["missing"])
            self.assertIsNone(table["missing+1"])
            self.assertIsNotNone(table["1"])

    def test_dynamic_indices_are_opt_in_and_preserve_obligations(self):
        text = "OPENQASM 3.1; int i; qubit[3] q; reset q[i];"
        self.assertFalse(q.analyze(text).ok)
        with TemporaryDirectory() as directory:
            path = Path(directory) / "root.qasm"
            path.write_text(text, encoding="utf-8")
            programs = (q.load(path, dynamic_qubit_indices=True),
                        q.loads(text, dynamic_qubit_indices=True),
                        q.Frontend("3.1").analyze(text, dynamic_qubit_indices=True).require_program())
        for p in programs:
            model = p.semantic
            check = next(c for c in model.runtime_checks if c.kind == "bounds")
            self.assertEqual((check.width, check.span.text(), check.instance), (3, "i", 0))
            self.assertEqual(model.expressions[-2].span.text(), "q[i]")
            self.assertTrue(model.expressions[-2].type.scalar)
            with self.assertRaises(q.CircuitError):
                p.to_ir()
        with self.assertRaises(ValueError):
            q.loads("OPENQASM 2.0; qreg q[1];", dynamic_qubit_indices=True)
        with self.assertRaises(TypeError):
            q.analyze(text, dynamic_qubit_indices="yes")

    def test_stale_nodes_invalid_ranges_and_threads(self):
        text = "int λ = 1;"
        model = q.loads(text, version="3.1").semantic
        def number(source=text, version="3.1"):
            return q.parse(source, version=version).require_root().child("statement").child("init")
        with self.assertRaisesRegex(ValueError, "revision"):
            model.type_of(number("int λ = 2;"))
        with self.assertRaisesRegex(ValueError, "dialect"):
            model.type_of(number(version="3.0"))
        with self.assertRaises(TypeError):
            model.type_of(None)
        with self.assertRaises(IndexError):
            model.type_at(0, 1, source_id=99)
        for pair in ((5, 6), (4, 5), (6, 4), (0, 90)):
            with self.assertRaises(ValueError):
                model.type_at(*pair)
        with ThreadPoolExecutor(4) as pool:
            self.assertEqual([ty.name for ty in pool.map(model.type_of, [number() for _ in range(64)])],
                             ["int"] * 64)

    def test_editor_types_after_shift_and_reparse(self):
        doc = q.EditorDocument("OPENQASM 3; int a=1; int b=a+1;")
        original = doc.statements[-1].node
        i = doc.source.text.index("1;")
        doc.apply_edit(i, i+1, "12345")
        self.assertIs(doc.statements[-1].node, original)
        model = q.loads(doc.source.text).semantic
        for statement in doc.statements:
            node = statement.node.child("init")
            self.assertEqual(model.type_at(*statement.byte_range(node)).name, "int")
            with self.assertRaises(ValueError):
                model.type_of(node)

    def test_opaque_calibration_warning_sites(self):
        program = q.loads('OPENQASM 3.1; defcalgrammar "openpulse"; include "p";',
                          includes={"p": "cal { play(); } defcal x $0 {}"})
        self.assertEqual([(s.filename, s.text()) for s in program.opaque_calibrations],
                         [("p", "cal { play(); }"), ("p", "defcal x $0 {}")])
        self.assertEqual(q.loads('OPENQASM 3.1; defcalgrammar "openpulse";').opaque_calibrations, ())
        self.assertEqual(q.loads("OPENQASM 2.0; qreg q[1];").opaque_calibrations, ())
