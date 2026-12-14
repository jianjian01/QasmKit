"""Source-preserving edits against immutable frontend snapshots."""

import unittest

import qasmkit as q


class EditingTests(unittest.TestCase):
    def test_visit_and_prune(self):
        class Names(q.NodeVisitor):
            def visit_Call(self, node):
                seen.append(node.kind)

            def visit_Ident(self, node):
                seen.append(node.value)

        for version in ("2.0", "3.0", "3.1"):
            seen = []
            tree = q.parse("foo q; reset r;", version=version)
            Names().visit(tree.root)
            self.assertEqual(seen, ["Call", "r"])
        with self.assertRaises(TypeError):
            Names().visit(None)

    def test_default_descent_does_not_recurse(self):
        import sys

        class Rewrite(q.NodeTransformer):
            def visit_Int(self, node):
                return "2"

        expression = "+".join(["1"] * 200)
        parsed = q.parse(f"foo({expression}) q;", version="2.0")
        self.assertTrue(parsed.ok)
        limit = sys.getrecursionlimit()
        try:
            sys.setrecursionlimit(150)
            rewritten = Rewrite().transform(parsed)
        finally:
            sys.setrecursionlimit(limit)
        self.assertEqual(rewritten.source.text, parsed.source.text.replace("1", "2"))

    def test_transform_and_reuse(self):
        class Rename(q.NodeTransformer):
            def visit_Call(self, node):
                self.generic_visit(node)

            def visit_Ident(self, node):
                if node.value == "q":
                    return "target"

            def visit_Reset(self, node):
                return ""

        rewrite = Rename()
        for version in ("2.0", "3.0", "3.1"):
            text = "// 😀\r\nfoo q;\treset q; // q\r\n"
            parsed = q.parse(text, version=version, filename="edit.qasm")
            result = rewrite.transform(parsed)
            self.assertTrue(result.ok, result.diagnostics)
            self.assertEqual(result.version, version)
            self.assertEqual(result.source.name, "edit.qasm")
            self.assertEqual(result.source.text, "// 😀\r\nfoo target;\t // q\r\n")
            self.assertEqual(len(result.root.children), 1)
            self.assertEqual(result.root.children[0].span.text(), "foo target;")
            self.assertEqual(parsed.source.text, text)

    def test_batch_and_recovery(self):
        for version, invalid in (("2.0", "qreg q[];"), ("3.1", "qubit ;")):
            editor = q.EditableAst(q.parse("foo q; reset r;", version=version, filename="src"))
            first, last = editor.root.children
            editor.replace(last, "reset t;")
            editor.replace(first, invalid)
            edited = editor.parse()
            self.assertFalse(edited.ok)
            self.assertEqual(edited.diagnostics[0].primary.filename, "src")
            self.assertEqual(edited.diagnostics[0].primary.start, invalid.index(
                "]" if version == "2.0" else ";"
            ))
            self.assertEqual(edited.root.children[-1].span.text(), "reset t;")
            repair = q.EditableAst(edited)
            repair.remove(repair.root.children[0])
            self.assertTrue(repair.parse().ok)
            self.assertEqual(repair.to_source(), " reset t;")

    def test_reject_invalid_edits(self):
        parsed = q.parse("foo q;", version="2.0")
        editor = q.EditableAst(parsed)
        call = editor.root.children[0]
        with self.assertRaises(ValueError):
            editor.replace(editor.parse().root.children[0], "bar q;")
        with self.assertRaises(ValueError):
            editor.remove(call.child("has_param_parens"))
        with self.assertRaises(TypeError):
            editor.replace(call, b"bad")
        with self.assertRaises(ValueError):
            editor.replace(call, "🙂" * (2**21 + 1))
        self.assertEqual(editor.to_source(), "foo q;")
        editor.replace(call.child("name"), "bar")
        editor.remove(call)
        with self.assertRaisesRegex(ValueError, "overlapping"):
            editor.parse()
        for bad in (q.lex("", version="2.0"), q.parse(""), q.parse("? " * 2048, version="2.0")):
            with self.assertRaises(ValueError):
                q.EditableAst(bad)

    def test_transformer_handler_error(self):
        class Invalid(q.NodeTransformer):
            def visit_Reset(self, node):
                return 42

        parsed = q.parse("reset q;", version="3.1")
        with self.assertRaises(TypeError):
            Invalid().transform(parsed)
        self.assertEqual(q.NodeTransformer().transform(parsed).source.text, "reset q;")
