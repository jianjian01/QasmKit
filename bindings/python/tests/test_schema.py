"""Exercise the installed schema against both native syntax projections."""

import json
import unittest

import qasmkit as q

_Q2 = """OPENQASM 2.0; // header
include "a.inc";
gate g(t) a,b { U(-sin((t/pi)),0,1.0) a; CX a,b; barrier a,b; }
opaque f(t) a;
qreg q[2]; creg c[2]; if(c==1) g(pi) q[1],q[0]; measure q -> c;
reset q; barrier q;
"""
_Q3 = """OPENQASM 3.1; // header
include "a.inc";
pragma custom hint
defcalgrammar "openpulse";
cal { play(); }
defcal measure $0 -> bit { read(); }
defcal reset $0 {}
defcal delay[10ns] $0 {}
@ann text
gate g(t) a { U(t,0,0) a; }
input int i; output bit c; qubit[2] q;
let r = q[0] ++ q[1];
def f(readonly array[int, 2] a, mutable array[int, #dim = 1] b) -> int {
    return a[0];
}
extern ext(float) -> int;
array[int[32], 2, 2] a = {{0,1},{2,3}};
int k = a[0,1]; k += int(-(.5 + sin(1)));
complex z = 1im; bit[2] bits = "01";
duration t = durationof({ reset q; });
box[1us] { delay[10ns] q; barrier q; }
ctrl(1) @ g(pi)[1ns] q[0], q[1];
measure q[0] -> c;
if (true) reset q; else { reset $0; }
while (true) { break; }
for int j in [0:1:3] { continue; }
for int j in {1,2} {}
switch (k) { case 0 {} default {} }
(ext(1));
end;
"""


class SchemaTests(unittest.TestCase):
    def test_versions_and_independence(self):
        for version in ("2.0", "3.0", "3.1"):
            data = q.syntax_schema(version)
            self.assertEqual(data["schema_version"], 1)
            self.assertEqual(data["version"], version)
            self.assertEqual(json.loads(json.dumps(data)), data)
            data["nodes"]["Program"]["fields"].clear()
            self.assertTrue(q.syntax_schema(version)["nodes"]["Program"]["fields"])
        with self.assertRaises(ValueError):
            q.syntax_schema("auto")
        with self.assertRaises(TypeError):
            q.syntax_schema(None)

    def test_projection(self):
        for version, source, invalid, extra in [
            ("2.0", _Q2, "; qreg q[]; reset q;", "sin cos tan exp ln sqrt + - * / ^ ?"),
            ("3.0", _Q3.replace("3.1", "3.0").replace(
                "switch (k) { case 0 {} default {} }", ""
            ), "qubit ; reset q;", "§"),
            ("3.1", _Q3, "qubit ; reset q;", "§"),
        ]:
            schema = q.syntax_schema(version)
            parsed = q.parse(source)
            self.assertTrue(parsed.ok, [str(d) for d in parsed.diagnostics])
            recovered = q.parse(invalid, version=version)
            self.assertFalse(recovered.ok)
            self.assertEqual(recovered.root.children[-1].kind, "Reset")
            self.assertEqual(recovered.diagnostics[0].primary.line, 1)
            tokens = set()
            for result in (parsed, recovered, q.lex("/* comment */ " + extra, version=version)):
                for token in result.tokens:
                    self.assertEqual(token.is_trivia, token.kind in schema["trivia_kinds"])
                    tokens.add(token.kind)
            self.assertEqual(tokens, set(schema["token_kinds"]))

            seen = set()
            keywords = set()
            roles = set()
            for result in (parsed, recovered):
                self.assertEqual((result.root.kind, result.root.role), ("Program", "root"))
                for node in q.walk(result.root):
                    kind = node.kind
                    if node.role == "target" and kind in schema["defcal_targets"]:
                        spec = schema["defcal_targets"][kind]
                        keywords.add(kind)
                    else:
                        spec = schema["nodes"][kind]
                        seen.add(kind)
                    self.assertEqual(node.span is not None, spec["span"], kind)
                    if not (spec["value"] or "").endswith("?"):
                        self.assertEqual(node.value is None, spec["value"] is None, kind)
                    children = list(node.children)
                    for field in spec["fields"]:
                        role = field["role"]
                        count = 0
                        while children and children[0].role == role:
                            self.assertIn(children.pop(0).kind, field["kinds"])
                            count += 1
                            roles.add((kind, role))
                        if field["cardinality"] == "one":
                            self.assertEqual(count, 1, (kind, role))
                        if field["cardinality"] == "optional":
                            self.assertLessEqual(count, 1, (kind, role))
                    self.assertFalse(children, (kind, [c.role for c in children]))
            # The shared 3.x projection also describes 3.1-only statements.
            skipped = {"Switch", "SwitchCase"} if version == "3.0" else set()
            self.assertEqual(seen, set(schema["nodes"]) - skipped)
            self.assertEqual(keywords, set(schema["defcal_targets"]))
            self.assertEqual(roles, {
                (kind, field["role"]) for kind, spec in schema["nodes"].items()
                for field in spec["fields"]
                if kind not in skipped
            })
