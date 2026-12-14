"""Binding identities are local to one analysis and independent of spelling."""

import unittest

import qasmkit as q


class SemanticTests(unittest.TestCase):
    def test_qasm2_formals_and_global_references(self):
        model = q.loads(
            "OPENQASM 2.0; gate rot(t) a { U(t,0,0) a; } "
            "qreg a[2]; creg c[2]; rot(pi) a; measure a -> c; if(c==0) reset a;"
        ).semantic
        self.assertIsInstance(model, q.SemanticModel)
        gate, = model.symbols_named("rot")
        self.assertEqual((gate.type.parameters, gate.type.qubits), (1, 1))
        actual, formal = model.symbols_named("a")
        self.assertEqual(formal.parent_id, gate.id)
        self.assertTrue(formal.type.scalar)
        self.assertEqual(actual.type.width, 2)
        self.assertEqual(len(model.references_to(actual.id)), 3)
        self.assertEqual(len(model.references_to(formal.id)), 1)
        self.assertEqual(len(model.references_to(model.symbols_named("c")[0].id)), 2)
        symbols = model.symbols
        for use in model.references:
            self.assertEqual(use.span.text(), symbols[use.symbol_id].name)
        with self.assertRaises(IndexError):
            model.references_to(len(symbols))

    def test_qasm3_scopes_types_and_include(self):
        model = q.loads(
            'OPENQASM 3.1; include "ops.inc"; uint[8] n = 1; qubit[1] a; rot(n) a;',
            includes={"ops.inc": "gate rot(t) a { U(t,0,0) a; }"},
        ).semantic
        number, = model.symbols_named("n")
        self.assertEqual((number.type.name, number.type.width), ("uint", 8))
        formal, actual = model.symbols_named("a")
        self.assertTrue(formal.type.scalar)
        self.assertFalse(actual.type.scalar)
        self.assertEqual(formal.span.filename, "ops.inc")
        self.assertNotEqual(formal.instance, actual.instance)
        for sym in (formal, actual):
            use, = model.references_to(sym.id)
            self.assertEqual(use.instance, sym.instance)
            self.assertEqual(use.span.text(), "a")
        with self.assertRaises(AttributeError):
            actual.name = "other"

    def test_partial_bindings(self):
        for version, decl in [("2.0", "qreg q[1];"), ("3.0", "qubit q;")]:
            result = q.analyze(f"OPENQASM {version}; {decl} reset absent; reset q;")
            self.assertFalse(result.ok)
            self.assertEqual(result.diagnostics[0].primary.text(), "absent")
            model = result.semantic
            self.assertEqual(model.symbols_named("absent"), ())
            symbol, = model.symbols_named("q")
            use, = model.references_to(symbol.id)
            self.assertEqual(use.span.text(), "q")
