"""Versioned, JSON-compatible descriptions of the Python syntax projection."""

from typing import Final, Literal, TypedDict

SYNTAX_SCHEMA_VERSION: Final = 1


class FieldSchema(TypedDict):
    """A child role, its multiplicity and the possible child kinds."""

    role: str
    cardinality: Literal["one", "optional", "many"]
    kinds: list[str]


class NodeSchema(TypedDict):
    """Ordered child fields, scalar payload description and location availability."""

    fields: list[FieldSchema]
    value: str | None
    span: bool


class SyntaxSchema(TypedDict):
    """Token and AST contract for one explicit language version."""

    schema_version: int
    version: str
    token_kinds: list[str]
    trivia_kinds: list[str]
    nodes: dict[str, NodeSchema]
    defcal_targets: dict[str, NodeSchema]


_TOKENS2 = """KwOpenQasm KwInclude KwQReg KwCReg KwGate KwOpaque KwU KwCx
KwMeasure KwReset KwBarrier KwIf KwPi KwSin KwCos KwTan KwExp KwLn KwSqrt
Semi Comma LParen RParen LBracket RBracket LBrace RBrace Arrow EqEq Plus
Minus Star Slash Caret Ident Integer Real String Unknown"""
_TOKENS3 = """Identifier Keyword Integer Float Imaginary Timing BitString
String HardwareQubit Version Symbol Annotation LineContent CalibrationBlock Error"""


def _node(*fields: tuple[str, str], value: str | None = None, span: bool = True) -> NodeSchema:
    # A suffix denotes an optional or repeated role. Expand to plain JSON data.
    result: list[FieldSchema] = []
    for role, kinds in fields:
        result.append({
            "role": role.rstrip("?*"),
            "cardinality": "many" if role.endswith("*") else
                           "optional" if role.endswith("?") else "one",
            "kinds": kinds.split(),
        })
    return {"fields": result, "value": value, "span": span}


def _nodes2() -> dict[str, NodeSchema]:
    expr = "Real Int Pi Ident Unary Binary MathCall Group Error"
    arg = "Register Indexed"
    op = "UGate CxGate Call Measure Reset Error"
    name = ("name", "Ident")
    callee = (name, ("has_param_parens", "Bool"))
    signature = (*callee, ("param*", "Ident"), ("qubit*", "Ident"))
    return {
        "Program": _node(("header?", "VersionHeader"),
                         ("statement*", "Include QReg CReg Gate Opaque If Barrier Empty " + op)),
        "VersionHeader": _node(value="version"),
        "Include": _node(("path", "String"), value="path"),
        "String": _node(value="path"),
        "QReg": _node(name, ("size", "Int")),
        "CReg": _node(name, ("size", "Int")),
        "Gate": _node(*signature, ("body*", "UGate CxGate Call Barrier Error")),
        "Opaque": _node(*signature),
        "If": _node(("condition", "IfCondition"), ("body", op)),
        "IfCondition": _node(("register", "Ident"), ("value", "Int"), value="=="),
        "Barrier": _node(("operand*", arg + " Ident")),
        "Empty": _node(),
        "Error": _node(),
        "Ident": _node(value="name"),
        "Int": _node(value="literal"),
        "Bool": _node(value="true|false", span=False),
        "Register": _node(name),
        "Indexed": _node(name, ("index", "Int")),
        "Measure": _node(("qubit", arg), ("clbit", arg)),
        "Reset": _node(("target", arg)),
        "UGate": _node(("arg*", expr), ("target", arg)),
        "CxGate": _node(("control", arg), ("target", arg)),
        "Call": _node(*callee, ("arg*", expr), ("operand*", arg)),
        "Real": _node(value="literal"),
        "Pi": _node(value="pi"),
        "Unary": _node(("operand", expr), value="operator"),
        "Binary": _node(("left", expr), ("right", expr), value="operator"),
        "MathCall": _node(("arg", expr), value="function"),
        "Group": _node(("expr", expr)),
    }


def _nodes3() -> dict[str, NodeSchema]:
    stmt = ("Include Declare Alias Gate Call Def Extern Return Delay Box Pragma Annotated "
            "DefcalGrammar Cal Defcal Reset Barrier Measure Assign If Io While For Switch "
            "Break Continue End Block Expr Error")
    expr = ("Ident Integer Float Imaginary Duration DurationOf Array BitString Bool Hardware "
            "Paren Unary Binary Cast CallExpr Measure Index MultiIndex Error")
    selection = "Single Set Range"
    name = ("name", "Ident")
    ty = ("type", "Type")
    ret = ("return_type?", "Type")
    body = ("body", "Block")
    statements = ("statement*", stmt)
    operands = ("operand*", expr)
    value = ("value", expr)
    return {
        "Program": _node(("header?", "VersionHeader"), statements),
        "VersionHeader": _node(),
        "Ident": _node(value="name"),
        "Block": _node(statements, value="braced|single"),
        "Type": _node(("width?", expr), ("element?", "Type"), ("dimension*", expr), value="name"),
        "Param": _node(("type", "Type ArrayRef"), name),
        "ArrayRef": _node(("element", "Type"), ("dimension*", expr), ("rank?", expr),
                          value="readonly|mutable", span=False),
        "Single": _node(value, span=False),
        "Set": _node(("value*", expr), span=False),
        "Range": _node(("start?", expr), ("step?", expr), ("stop?", expr), span=False),
        "Modifier": _node(("arg?", expr), value="name"),
        "Annotation": _node(name, value="content?"),
        "SwitchCase": _node(("label*", expr), body),
        "Include": _node(value="path"),
        "Declare": _node(ty, name, ("init?", expr), value="const?"),
        "Alias": _node(name, ("part*", expr)),
        "Gate": _node(name, ("param*", "Ident"), ("qubit*", "Ident"), body),
        "Call": _node(("modifier*", "Modifier"), name, ("arg*", expr),
                      ("duration?", expr), operands),
        "Def": _node(name, ("param*", "Param"), ret, body),
        "Extern": _node(name, ("param*", "Type ArrayRef"), ret),
        "Return": _node(("value?", expr)),
        "Delay": _node(("duration", expr), operands),
        "Box": _node(("duration?", expr), body),
        "Pragma": _node(value="content"),
        "Annotated": _node(("annotation*", "Annotation"), ("statement", stmt)),
        "DefcalGrammar": _node(value="grammar"),
        "Cal": _node(value="body"),
        "Defcal": _node(("target", "Ident Measure Reset Delay"), ("arg*", "Param " + expr),
                        operands, ret, value="body"),
        "Reset": _node(("operand", expr)),
        "Barrier": _node(operands),
        "Measure": _node(("source", expr), ("target?", expr)),
        "Assign": _node(("target", expr), value, value="operator"),
        "If": _node(("condition", expr), ("then_block", "Block"), ("else_block?", "Block")),
        "Io": _node(ty, name, value="input|output"),
        "While": _node(("condition", expr), body),
        "For": _node(ty, name, ("iterable", selection), body),
        "Switch": _node(value, ("case*", "SwitchCase")),
        "Break": _node(),
        "Continue": _node(),
        "End": _node(),
        "Expr": _node(value),
        "Error": _node(),
        "Integer": _node(value="literal"),
        "Float": _node(value="literal"),
        "Imaginary": _node(value="literal"),
        "Duration": _node(value="literal"),
        "DurationOf": _node(body),
        "Array": _node(("element*", expr)),
        "BitString": _node(value="literal"),
        "Bool": _node(value="true|false"),
        "Hardware": _node(value="hardware"),
        "Paren": _node(value),
        "Unary": _node(value, value="operator"),
        "Binary": _node(("left", expr), ("right", expr), value="operator"),
        "Cast": _node(ty, value),
        "CallExpr": _node(name, ("arg*", expr)),
        "Index": _node(("base", expr), ("selection", selection)),
        "MultiIndex": _node(("base", expr), ("selection*", selection)),
    }


def syntax_schema(version: str) -> SyntaxSchema:
    """Describe the token and node kinds emitted by lex() and parse().

    Args:
        version: Explicit dialect "2.0", "3.0" or "3.1".

    Returns:
        A fresh JSON-compatible dictionary with the schema version, dialect,
        token and trivia kinds, and node descriptions indexed by kind.
        Fields follow child order. Cardinalities are one, optional or many.
        Use defcal_targets for keyword nodes in the Defcal target role.

    Raises:
        TypeError: If version is not a string.
        ValueError: If version is not a supported explicit dialect.
    """
    if not isinstance(version, str):
        raise TypeError("version must be a string")
    if version not in ("2.0", "3.0", "3.1"):
        raise ValueError("version must be '2.0', '3.0' or '3.1'")
    v2 = version == "2.0"
    trivia = ["Whitespace", "Newline", "LineComment", "BlockComment"]
    return {
        "schema_version": SYNTAX_SCHEMA_VERSION,
        "version": version,
        "token_kinds": (_TOKENS2 if v2 else _TOKENS3).split() + trivia,
        "trivia_kinds": trivia,
        "nodes": _nodes2() if v2 else _nodes3(),
        "defcal_targets": {} if v2 else {
            kind: _node(span=False) for kind in ("Measure", "Reset", "Delay")
        },
    }
