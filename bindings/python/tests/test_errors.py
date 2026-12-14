"""Public exception contracts and detached diagnostics."""

import json
import pickle
import unittest

import qasmkit as q


class ErrorTests(unittest.TestCase):
    def test_strict_tree_reuses_snapshot(self):
        parsed = q.parse("OPENQASM 3; reset q;")
        self.assertIs(parsed.require_root(), parsed.root)
        with self.assertRaisesRegex(ValueError, "lex"):
            q.lex("OPENQASM 3;").require_root()
        for result, phase in [
            (q.parse("oops"), "dispatch"),
            (q.lex("?", version="2.0"), "lex"),
            (q.parse("OPENQASM 3; qubit ;"), "parse"),
            (q.parse("? " * 2048, version="2.0"), "parse"),
        ]:
            with self.assertRaises(q.QasmSyntaxError) as caught:
                result.require_root()
            exc = caught.exception
            self.assertIsInstance(exc, q.QasmKitError)
            self.assertIs(exc.result, result)
            self.assertIs(exc.diagnostics, result.diagnostics)
            self.assertEqual(exc.phase, phase)
            self.assertEqual(exc.diagnostics_truncated, result.truncated)

    def test_hierarchy_and_serialization(self):
        for cls in (q.QasmError, q.CircuitError, q.QasmSyntaxError, q.EmitError, q.RuleError):
            self.assertTrue(issubclass(cls, q.QasmKitError))
            self.assertTrue(issubclass(cls, ValueError))
        for source, phase in [
            ("", "dispatch"), ("OPENQASM 2.0; reset missing;", "analysis"),
            ("OPENQASM 3; qubit q; U(0,0,0) q;", "lower"),
        ]:
            with self.assertRaises(q.QasmKitError) as caught:
                q.loads(source).to_ir()
            exc = caught.exception
            self.assertEqual(exc.phase, phase)
            self.assertFalse(exc.diagnostics_truncated)
            report = q.diagnostic_to_dict(exc.diagnostics[0])
            self.assertEqual(json.loads(json.dumps(report)), report)
            self.assertEqual(pickle.loads(pickle.dumps(report)), report)
            self.assertEqual(report["phase"], phase)
        result = q.analyze('OPENQASM 3; include "g";', includes={"g": "// 😀\nreset missing;"})
        report = q.diagnostic_to_dict(result.diagnostics[0])
        self.assertEqual(report["primary"]["filename"], "g")
        self.assertEqual(report["primary"]["line"], 2)
        self.assertEqual(report["labels"][-1]["span"]["source_id"], 0)
        self.assertIsNone(q.diagnostic_to_dict(q.RuleDiagnostic("E", "test"))["primary"])
        with self.assertRaises(TypeError):
            q.diagnostic_to_dict(None)

    def test_invalid_extensions(self):
        for name in ("", "./x", "a/../b", "stdgates.inc", "a\\b", "/x", "a\0b"):
            with self.assertRaises(ValueError):
                q.Frontend("3.1", library=name)
        with self.assertRaises(TypeError):
            q.Frontend(None)
        frontend = q.Frontend("3.1")
        stale = q.loads("OPENQASM 3.1; qubit q;").semantic.symbols_named("q")[0].span
        frontend.register_rule(lambda p: [q.RuleDiagnostic("E", "stale", stale)])
        with self.assertRaisesRegex(ValueError, "different analysis"):
            frontend.analyze("OPENQASM 3.1; qubit q;")
