"""Exercise project-local declarations and post-verification rules."""

from itertools import repeat
import unittest

import qasmkit as q


GATE = "gate flip(t) a { U(t,0,pi) a; }"
DIALECTS = (("2.0", "qreg q[1];"), ("3.0", "qubit q;"), ("3.1", "qubit q;"))


class ExtensionTests(unittest.TestCase):
    def test_registered_library(self):
        for version, decl in DIALECTS:
            frontend = q.Frontend(version)
            frontend.register_gate(GATE + " // first")
            frontend.register_gate("gate other b { flip(pi) b; }")
            source = f'include "custom.inc"; {decl} reset q; other q;'
            result = frontend.analyze(source)
            self.assertTrue(result.ok, result.diagnostics)
            self.assertEqual(result.sources[0].text, source)
            self.assertEqual(result.sources[1].text, GATE + " // first\ngate other b { flip(pi) b; }")
            program = result.require_program()
            self.assertIs(program, result.program)
            self.assertEqual(program.to_ir().stats().user_gate_counts["other"], 1)
            self.assertFalse(q.Frontend(version).analyze(source).ok)
            self.assertFalse(frontend.analyze(f"{decl} other q;").ok)

    def test_registration_boundary(self):
        for version, decl in DIALECTS:
            frontend = q.Frontend(version)
            for invalid in ("", decl, GATE + decl, GATE + GATE, "gate flip(t) a {"):
                with self.assertRaises(ValueError):
                    frontend.register_gate(invalid)
            frontend.register_gate(GATE)
            with self.assertRaises(ValueError):
                frontend.register_gate(GATE)
            with self.assertRaises(ValueError):
                frontend.analyze("", includes={"./custom.inc": ""})
            frontend.register_rule(lambda p: self.fail("native verification failed"))
            source = f'include "custom.inc"; {decl}\nflip q;'
            failed = frontend.analyze(source, filename="editor")
            self.assertFalse(failed.ok)
            self.assertEqual(failed.diagnostics[0].primary.filename, "editor")
            self.assertEqual(failed.diagnostics[0].primary.line, 2)
            with self.assertRaises(q.RuleError) as caught:
                failed.require_program()
            self.assertIs(caught.exception.analysis, failed)

    def test_gate_body_checked_on_import(self):
        for version, _ in DIALECTS:
            frontend = q.Frontend(version, library="sdk/gates.inc")
            frontend.register_gate("gate bad a { missing a; }")
            failed = frontend.analyze('include "gates.inc";', source_id="sdk/main.qasm")
            self.assertFalse(failed.ok)
            span = failed.diagnostics[0].primary
            self.assertEqual(span.source_id, 1)
            self.assertIn("missing", span.text())

    def test_rules_access_resolved_program(self):
        def deny_flip(program):
            model = program.semantic
            gate, = model.symbols_named("flip")
            yield q.RuleDiagnostic("POLICY", "unsupported gate", gate.span)

        for version, decl in DIALECTS:
            frontend = q.Frontend(version)
            frontend.register_gate(GATE)
            frontend.register_rule(lambda p: [q.RuleDiagnostic("W", "review", severity="warning")])
            source = f'include "custom.inc"; {decl} flip(pi) q;'
            self.assertTrue(frontend.analyze(source).ok)
            frontend.register_rule(deny_flip)
            failed = frontend.analyze(source)
            self.assertIsNone(failed.program)
            self.assertEqual([d.code for d in failed.diagnostics], ["W", "POLICY"])
            with self.assertRaises(q.QasmKitError) as caught:
                failed.require_program()
            self.assertEqual(caught.exception.phase, "rule")
            self.assertEqual(caught.exception.diagnostics[-1].primary.source_id, 1)
            self.assertIn("custom.inc:", str(caught.exception))

    def test_callback_contract(self):
        frontend = q.Frontend("3.1")
        frontend.register_rule(lambda p: repeat(q.RuleDiagnostic("W", "warning", severity="warning")))
        result = frontend.analyze("qubit q;")
        self.assertTrue(result.diagnostics_truncated)
        self.assertFalse(result.ok)
        self.assertEqual(result.diagnostics[-1].code, "RULE_LIMIT")
        frontend = q.Frontend("2.0")
        frontend.register_rule(lambda p: ["invalid"])
        with self.assertRaises(TypeError):
            frontend.analyze("qreg q[1];")
        with self.assertRaises(ValueError):
            q.RuleDiagnostic("A", "message", severity="other")

    def test_cannot_shadow_registered_gate(self):
        for version, decl in DIALECTS:
            sdk = q.Frontend(version)
            sdk.register_gate(GATE)
            source = f'include "custom.inc"; {decl} flip(pi) q;'
            with self.assertRaisesRegex(ValueError, "shadows"):
                sdk.analyze(source, source_id="dir/main.qasm",
                            includes={"dir/other/../custom.inc": "gate flip(t) a { U(0,0,0) a; }"})
            sdk.register_rule(lambda p: [q.RuleDiagnostic("E", "blocked")])
            result = sdk.analyze(source, source_id="dir/main.qasm")
            self.assertFalse(result.ok)
            self.assertEqual(result.semantic.symbols_named("flip")[0].kind, "gate")
        with self.assertRaises(TypeError):
            q.RuleDiagnostic("E", "invalid", severity=1)
