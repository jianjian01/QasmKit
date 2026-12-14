"""Check syntax reuse against a fresh native parse of each revision."""

from unittest import TestCase
from unittest.mock import patch

import qasmkit as q
from qasmkit import _native
from qasmkit.editor import EditorDocument


class EditorTests(TestCase):
    def check_revision(self, doc):
        full = q.parse(doc.source.text, version=doc.version or "auto", filename=doc.source.name)
        self.assertEqual((doc.ok, doc.truncated), (full.ok, full.truncated))
        self.assertEqual([str(d) for d in doc.diagnostics], [str(d) for d in full.diagnostics])
        self.assertEqual([(t.kind, t.text, t.span.start, t.span.end) for t in doc.tokens],
                         [(t.kind, t.text, t.span.start, t.span.end) for t in full.tokens])
        nodes = [n for n in full.root.children if n.role == "statement"]
        self.assertEqual(len(doc.statements), len(nodes))
        for stmt, node in zip(doc.statements, nodes):
            self.assertEqual(
                [(n.kind, n.role, n.value, stmt.byte_range(n)) for n in q.walk(stmt.node)],
                [(n.kind, n.role, n.value, (n.span.start, n.span.end) if n.span else None)
                 for n in q.walk(node)],
            )

    def test_subtree_reuse(self):
        for version, decl in (("2.0", "qreg q[2];"), ("3.0", "qubit[2] q;"),
                              ("3.1", "qubit[2] q;")):
            source = f"OPENQASM {version}; {decl} custom q; reset q;"
            doc = EditorDocument(source, filename="editor")
            before = doc.statements
            with self.assertRaises(ValueError):
                before[0].byte_range(q.parse(source).root.child("statement"))
            with self.assertRaises(TypeError):
                before[0].byte_range(None)
            start = source.index("[") + 1
            with patch.object(_native, "syntax", wraps=_native.syntax) as parse:
                doc.apply_edit(start, start + 1, "123")
                self.assertEqual([c.args[0] for c in parse.call_args_list if c.args[3]],
                                 [decl.replace("2", "123")])
            self.assertEqual(doc.reused_statements, 2)
            self.assertIs(before[-1].node, doc.statements[-1].node)
            self.assertEqual(before[-1].start + 2, doc.statements[-1].start)
            self.check_revision(doc)
            i = doc.source.text.index("custom")
            doc.apply_edit(i, i + 6, "x")
            self.assertEqual(doc.reused_statements, 2)
            self.check_revision(doc)
            doc.apply_edit(start, start + 3, "1")
            self.check_revision(doc)

    def test_fallback_and_recovery(self):
        for version in ("2.0", "3.1"):
            doc = EditorDocument("reset q; reset r;", version=version, filename="buffer")
            doc.apply_edit(6, 7, "")
            self.assertEqual(doc.reused_statements, 0)
            self.assertFalse(doc.ok)
            self.assertEqual(doc.diagnostics[0].primary.filename, "buffer")
            self.assertEqual(doc.statements[-1].node.span.text(), "reset r;")
            self.check_revision(doc)
            doc.apply_edit(6, 6, "q")
            self.assertTrue(doc.ok)
            doc.apply_edit(0, 0, "/*")
            self.assertFalse(doc.ok)
            self.check_revision(doc)
        doc = EditorDocument("OPENQASM 2.0; reset q; reset r;")
        doc.apply_edit(9, 12, "3.1")
        self.assertEqual(doc.version, "3.1")
        self.assertEqual(doc.reused_statements, 0)
        doc.apply_edit(0, 1, "")
        self.assertIsNone(doc.version)
        self.assertFalse(doc.statements)

    def test_positions_queries_and_atomic_validation(self):
        doc = EditorDocument("//🙂\r\nreset q;\r", version="3.1")
        original = doc.source.text
        self.assertEqual(doc.position_at(6), (0, 4))
        self.assertEqual(doc.offset_at(0, 4), 6)
        self.assertEqual(doc.offset_at(1, 0), 8)
        self.assertEqual(doc.offset_at(2, 0), 17)
        self.assertEqual(doc.token_at(2).text, "//🙂")
        self.assertIsNone(doc.statement_at(2))
        self.assertIs(doc.statement_at(8), doc.statements[0])
        self.assertIsNone(doc.token_at(17))
        for pos in ((0, 3), (0, 5), (3, 0), (-1, 0)):
            with self.assertRaises(ValueError):
                doc.offset_at(*pos)
        for edit in ((4, 5, ""), (8, 0, ""), (0, 18, ""), (0, 0, "x" * 8388609)):
            with self.assertRaises(ValueError):
                doc.apply_edit(*edit)
        with self.assertRaises(TypeError):
            doc.apply_edit(1, 2, b"")
        self.assertEqual(doc.source.text, original)
        doc.apply_edit(2, 6, "π")
        self.assertEqual(doc.position_at(6), (1, 0))
        self.check_revision(doc)

    def test_incremental_insert_delete_replace_and_nested_blocks(self):
        for version, block in (("2.0", "gate g a { x a; }"),
                               ("3.0", "if (true) { x a; }"),
                               ("3.1", "if (true) { x a; }")):
            with self.subTest(version=version):
                doc = EditorDocument(f"OPENQASM {version}; reset a; {block} reset b;")
                left, middle, right = doc.statements
                original_tokens = doc.tokens
                i = doc.source.text.index("x a;")
                doc.apply_edit(i, i + 4, "y a; z a;")
                self.assertEqual(doc.reused_statements, 2)
                self.assertIsNot(doc.statements[1].node, middle.node)
                self.check_revision(doc)
                i = doc.statements[1].start
                doc.apply_edit(i, i, "// λ\r\nreset c; reset d; ")
                self.assertEqual(doc.reused_statements, 3)
                self.check_revision(doc)
                doc.apply_edit(doc.statements[1].start, doc.statements[2].end, "x a;")
                self.assertEqual(doc.reused_statements, 3)
                self.check_revision(doc)
                doc.apply_edit(doc.statements[1].start, doc.statements[2].end, "")
                self.assertEqual(doc.reused_statements, 2)
                self.assertIs(doc.statements[0].node, left.node)
                self.assertIs(doc.statements[-1].node, right.node)
                self.assertIn(block, "".join(t.text for t in original_tokens))
                self.check_revision(doc)

    def test_trivia_merges_and_line_modes(self):
        for version in ("2.0", "3.1"):
            doc = EditorDocument(f"OPENQASM {version}; reset a;  reset b;")
            i = doc.statements[1].start - 1
            doc.apply_edit(i, i, "\t")
            self.assertEqual(doc.reused_statements, 2)
            self.check_revision(doc)
            doc.apply_edit(i, i, "//")
            self.assertEqual(doc.reused_statements, 0)
            self.assertEqual(len(doc.statements), 1)
            self.check_revision(doc)
        doc = EditorDocument("OPENQASM 3.1; pragma foo\nreset q;")
        i = doc.source.text.index("\n")
        doc.apply_edit(i, i + 1, "")
        self.assertEqual(len(doc.statements), 1)
        self.check_revision(doc)
        doc = EditorDocument("OPENQASM 2.0; reset q;")
        doc.apply_edit(doc.statements[0].start, doc.statements[0].end, "")
        self.assertFalse(doc.ok)
        self.check_revision(doc)

    def test_large_document_only_lexes_changed_statement(self):
        doc = EditorDocument("OPENQASM 3.1;\n" + "reset q;\n" * 8000)
        i = doc.statements[4000].start + 6
        with patch.object(_native, "syntax", wraps=_native.syntax) as parse:
            doc.apply_edit(i, i + 1, "other")
            self.assertEqual([c.args[0] for c in parse.call_args_list], ["reset other;"])
        self.assertEqual(doc.reused_statements, 7999)
        self.check_revision(doc)

    def test_context_sensitive_boundaries(self):
        for replacement in ("eset q; //", "eset q; pragma payload"):
            doc = EditorDocument("OPENQASM 3.1; reset a; reset b;")
            first = doc.statements[0]
            doc.apply_edit(first.start + 1, first.end - 1, replacement)
            self.assertEqual(doc.reused_statements, 0)
            self.check_revision(doc)
        doc = EditorDocument("OPENQASM 3.1; if (true) pragma foo\nreset q;")
        i = doc.source.text.index("\n")
        doc.apply_edit(i, i + 1, "")
        self.assertEqual(len(doc.statements), 1)
        self.check_revision(doc)
        doc = EditorDocument("OPENQASM 3.1; if (true) { x q; } reset q;")
        i = doc.statements[0].end
        branch = " else { y q; }"
        doc.apply_edit(i, i, branch)
        self.assertTrue(doc.ok)
        self.check_revision(doc)
        doc.apply_edit(i, i + len(branch), "")
        self.assertTrue(doc.ok)
        self.check_revision(doc)
        doc = EditorDocument("reset q;", version="3.1")
        doc.apply_edit(0, 0, "OPENQASM 3.1;")
        self.assertEqual(doc.reused_statements, 0)
        self.check_revision(doc)
        doc.apply_edit(13, 13, "OPENQASM 3.1;")
        self.assertFalse(doc.ok)
        self.check_revision(doc)

    def test_token_limits_and_atomicity(self):
        doc = EditorDocument("reset q;", version="2.0")
        for parse in (q.lex, q.parse):
            with self.assertRaisesRegex(ValueError, "token stream exceeds 500000 tokens"):
                parse(";" * 500_001, version="2.0")
        with self.assertRaisesRegex(ValueError, "token stream exceeds 500000 tokens"):
            doc.apply_edit(0, 0, ";" * 500_001)
        self.assertEqual(doc.source.text, "reset q;")
        doc = EditorDocument("reset q;" * 25_000, version="3.1")
        self.assertEqual(len(doc.tokens), 100_000)
        doc.apply_edit(6, 7, "r")
        self.assertEqual(doc.reused_statements, 24_999)
        self.assertTrue(doc.ok)
        doc.apply_edit(0, 0, " ")
        self.assertEqual(doc.reused_statements, 0)
        self.assertEqual(len(doc.tokens), 100_001)
        self.assertTrue(doc.ok)
