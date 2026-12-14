from typing import assert_type

import qasmkit as q

result = q.analyze('OPENQASM 3; include "g.inc";', includes={"g.inc": "qubit q;"})
assert_type(result, q.Analysis)
for diagnostic in result.diagnostics:
    assert_type(diagnostic.code, str | None)
    if diagnostic.primary:
        assert_type(diagnostic.primary.text(), str)
program = result.require_program()
assert_type(program, q.Program)
assert_type(program.sources[0].utf16_position(0), tuple[int, int])
assert_type(program.to_source(), str)
circuit = q.loads("OPENQASM 2.0; qreg q[1]; creg c[1]; measure q -> c;").to_ir()
assert_type(circuit, q.Circuit)
assert_type(circuit.stats(), q.CircuitStats)
assert_type(circuit.stats().depth, int | None)
assert_type(circuit.requirements(), tuple[str, ...])
assert_type(circuit.physical_qubit(0), int | None)
assert_type(circuit.sample(shots=10, seed=1), dict[str, int])

syntax = q.parse("custom q;", version="2.0")
assert_type(syntax, q.SyntaxResult)
assert_type(q.lex("OPENQASM 3;").tokens, q.TokenStream)
for token in syntax.tokens:
    assert_type(token, q.Token)
    assert_type(token.span, q.Span)
if syntax.root:
    for node in q.walk(syntax.root):
        assert_type(node, q.SyntaxNode)
        assert_type(node.child("name"), q.SyntaxNode | None)
        assert_type(node.children, tuple[q.SyntaxNode, ...])

assert_type(syntax.require_root(), q.SyntaxNode)
assert_type(program.semantic, q.SemanticModel)
assert_type(result.semantic, q.SemanticModel | None)
for symbol in program.semantic.symbols:
    assert_type(symbol.type, q.SemanticType)
    assert_type(program.semantic.references_to(symbol.id), tuple[q.Reference, ...])
assert_type(q.syntax_schema("3.1")["schema_version"], int)
assert_type(q.NodeTransformer().transform(syntax), q.SyntaxResult)
assert_type(q.EditableAst(syntax).to_source(), str)
assert_type(q.EditorDocument("OPENQASM 3;").statements, tuple[q.EditorStatement, ...])
frontend = q.Frontend("2.0")
frontend.register_rule(lambda p: [q.RuleDiagnostic("TEST", "checking", severity="note")])
assert_type(frontend.analyze("qreg q[1];"), q.ExtensionAnalysis)
assert_type(q.diagnostic_to_dict(q.RuleDiagnostic("E", "test")), dict[str, object])

assert_type(program.opaque_calibrations, tuple[q.Span, ...])
model = q.loads("OPENQASM 3.1; int i = 2;").semantic
assert_type(model.expressions, tuple[q.Expression, ...])
expr = model.expressions[0]
assert_type(expr.type, q.SemanticType | None)
if expr.span:
    assert_type(model.type_at(expr.span.start, expr.span.end), q.SemanticType | None)
tree = q.parse("OPENQASM 3.1; int i = 2;").require_root()
assert_type(model.type_of(tree), q.SemanticType | None)
assert_type(frontend.analyze("qreg q[1];").semantic, q.SemanticModel | None)
assert_type(model.runtime_checks, tuple[q.RuntimeCheck, ...])
assert_type(program.sources[0].offset_at(0, 0), int)
