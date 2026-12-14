"""Exercise QasmKit as a frontend for a third-party SDK and editor."""

from collections.abc import Iterable
import unittest

import qasmkit as q


class SyntaxTests(unittest.TestCase):
    def test_lossless_single_scan(self):
        for header, text, keyword in [
            ("2.0", "qreg q[2];", "KwQReg"),
            ("3.0", "qubit[2] λ;", "Keyword"),
            ("3.1", "qubit[2] λ;", "Keyword"),
        ]:
            source = f'// 🙂\r\nOPENQASM {header};\tinclude "a//b"; {text} // end'
            lexed = q.lex(source)
            parsed = q.parse(source)
            self.assertIsNone(lexed.root)
            for result in (lexed, parsed):
                self.assertTrue(result.ok, result.diagnostics)
                self.assertEqual(result.version, header)
                self.assertEqual(result.source.text, source)
                stream = result.tokens
                self.assertIsInstance(stream, Iterable)
                self.assertEqual("".join(t.text for t in stream), source)
                self.assertEqual(stream[-1].kind, "LineComment")
                self.assertIn(keyword, [t.kind for t in stream if not t.is_trivia])
                for t in stream:
                    self.assertEqual(t.span.text(), t.text)
                for i in (len(stream), -len(stream) - 1):
                    with self.assertRaises(IndexError):
                        _ = stream[i]
            self.assertEqual([(t.kind, t.text) for t in lexed.tokens],
                             [(t.kind, t.text) for t in parsed.tokens])

    def test_custom_gate_import(self):
        for version in ("2.0", "3.0", "3.1"):
            source = 'include "vendor.inc"; custom(1+2*3) q[0], q[1];'
            parsed = q.parse(source, version=version)
            self.assertTrue(parsed.ok)
            self.assertFalse(q.analyze(source, version=version).ok)
            inc, call = parsed.root.children
            self.assertEqual((inc.kind, inc.value), ("Include", "vendor.inc"))
            self.assertEqual(call.child("name").value, "custom")
            self.assertIsNone(call.child("condition"))
            self.assertEqual(call.child("arg").value, "+")
            self.assertEqual(call.child("arg").child("right").value, "*")
            self.assertEqual([n.span.text() for n in call.children if n.role == "operand"],
                             ["q[0]", "q[1]"])

    def test_distinguish_call_and_expression(self):
        r = q.parse("OPENQASM 3; custom(sin(1.0)) q;")
        self.assertTrue(r.ok)
        self.assertEqual([n.kind for n in q.walk(r.root) if n.kind.startswith("Call")],
                         ["Call", "CallExpr"])

    def test_syntax_error_preserves_later_statement(self):
        for version, text in [("2.0", "qreg q[];"), ("3.1", "qubit ;")]:
            source = f"// 😀\r\n{text} reset q;"
            self.assertTrue(q.lex(source, version=version).ok)
            r = q.parse(source, version=version, filename="buffer")
            self.assertFalse(r.ok)
            self.assertFalse(r.truncated)
            self.assertEqual([n.kind for n in r.root.children], ["Error", "Reset"])
            d = r.diagnostics[0]
            self.assertEqual((d.phase, d.primary.filename, d.primary.line),
                             ("parse", "buffer", 2))
            last = r.root.children[-1]
            del r
            self.assertEqual(last.span.text(), "reset q;")
            self.assertEqual(d.primary.line, 2)
            with self.assertRaises(AttributeError):
                last.kind = "Error"

    def test_malformed_trivia_and_tokens(self):
        for version in ("2.0", "3.0"):
            for text in ("/* unfinished", " \t/* x */\n\x00🙂", '// x\r\n"'):
                r = q.lex(text, version=version)
                self.assertFalse(r.ok)
                self.assertEqual("".join(t.text for t in r.tokens), text)
                self.assertEqual(r.diagnostics[-1].phase, "lex")

    def test_dispatch_and_empty_buffers(self):
        for fn in (q.lex, q.parse):
            for text, version in [("", "auto"), ("OPENQASM 3;", "2.0")]:
                r = fn(text, version=version)
                self.assertIsNone(r.version)
                self.assertIsNone(r.root)
                self.assertFalse(r.tokens)
                self.assertEqual(r.diagnostics[0].code, "PY001")
            for version in ("2.0", "3.0", "3.1"):
                r = fn("OPENQASM ", version=version)
                self.assertFalse(r.ok)
                self.assertEqual(r.diagnostics[0].phase, "dispatch")
                self.assertEqual(r.tokens[0].text, "OPENQASM")
                self.assertEqual(r.root is None, fn is q.lex)
                self.assertFalse(fn("", version=version).tokens)
            with self.assertRaises(ValueError):
                fn("", version="3")
            with self.assertRaises(ValueError):
                fn("", filename="x" * 4097)
            with self.assertRaises(TypeError):
                fn(b"")
        with self.assertRaises(TypeError):
            list(q.walk(None))

    def test_limits_and_partial_stream(self):
        for fn in (q.lex, q.parse):
            r = fn("? " * 2048, version="2.0")
            self.assertTrue(r.truncated)
            self.assertEqual(len(r.diagnostics), 1024)
            self.assertFalse(r.ok)
        r = q.lex("x " * 125001, version="3.1")
        self.assertTrue(r.truncated)
        self.assertFalse(r.ok)
        self.assertEqual(len(r.tokens), 250000)
