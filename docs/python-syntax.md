# Python Token 与语法树契约

了解安装与解析入口，请参阅 [Python 教程](python.md)。要按字段遍历或修改语法树，见[遍历和改写 OpenQASM](python-editing.md)。

`qasmkit.syntax_schema(version)` 返回当前安装包支持的完整 Token 种类、节点种类和字段表。可用 `"2.0"`、`"3.0"` 或 `"3.1"` 查询。自动识别源码时先检查 `result.version`，分派失败时它为 `None`。每次调用都返回独立字典，可直接导出 JSON。

```python
import json
import qasmkit as q

result = q.parse("OPENQASM 3.1; reset q;")
assert result.version is not None and result.root is not None
schema = q.syntax_schema(result.version)
assert schema["schema_version"] == 1
print(json.dumps(schema, indent=2))
for node in q.walk(result.root):
    print(node.kind, node.role, node.value)
```

## 版本与兼容性

`schema_version` 是 Python 语法接口版本，独立于包版本和 OpenQASM 方言。版本 1 保留现有种类、字段名称、顺序、数量和含义。删除、改名或不兼容地改变这些约定需要升级接口版本。新增种类和可选字段可在同一版本中出现，消费者应保留处理未知种类的分支。3.0 和 3.1 共用节点表，语言版本仍限制哪些语句可用，例如 `Switch` 需要 3.1。字段表描述解析结果，不能代替语义检查。

## Token

`token_kinds` 列出所有 `Token.kind`，包括错误和空白，不含 EOF。`trivia_kinds` 是其中令 `Token.is_trivia` 为真的子集，包含 Whitespace、Newline、LineComment、BlockComment。2.0 的块注释会产生诊断，仍保留为 trivia。2.0 用 KwReset、Semi 等细分类别，3.x 用 Keyword、Symbol 等类别，具体拼写见 `Token.text`。完整流中按顺序拼接所有文本可还原输入。使用前检查 `result.truncated` 和诊断。

## 节点与子字段

根节点的 `kind` 为 Program，`role` 为 root。每个 `nodes[kind]` 描述一类节点。

| 键 | 含义 |
| --- | --- |
| `fields` | 按 `node.children` 顺序排列。每项的 `role` 为子字段名，`kinds` 为允许的子节点种类。 |
| `cardinality`（字段内） | one 恰好一个，optional 零或一个，many 零到多个。重复字段连续出现。 |
| `value` | 为 null 时节点无标量值。其余描述字符串载荷，末尾的问号表示可能为 None，竖线分隔枚举值。literal、operator、name 等表示字面量、运算符和名称。 |
| `span` | 是否有源码位置。区间按 UTF-8 字节计算，左闭右开。Type 和 Modifier 的位置只覆盖名称。 |

OpenQASM 3 的 Defcal 节点在 target 字段下可放置 Measure、Reset、Delay 关键字。这三个关键字没有子字段和位置，查询时使用 `schema["defcal_targets"][child.kind]` 覆盖普通描述。具名门目标仍用 Ident。解析出错后可能产生 Error 节点，后续语句仍可遍历。

```python
import qasmkit as q

for version in ("2.0", "3.1"):
    result = q.parse("measure q -> c;", version=version)
    assert result.ok and result.root is not None
    measure = result.root.child("statement")
    assert measure is not None
    fields = q.syntax_schema(version)["nodes"]["Measure"]["fields"]
    print(version, [(field["role"], field["cardinality"]) for field in fields])
    print([child.span.text() for child in measure.children if child.span])
```

2.0 的 Measure 包含 qubit 和 clbit，3.x 包含 source 和可选的 target。`node.child(role)` 只返回首个匹配项，读取所有参数或操作数时应按 `role` 筛选 `node.children`。3.x 的测量表达式也使用 Measure，此时只有 source。
