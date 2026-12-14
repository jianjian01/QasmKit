# 在 Python 中遍历和改写 OpenQASM

[Python 教程](python.md)介绍了安装和解析。以下操作适用于 OpenQASM 2.0、3.0 和 3.1。一次解析对应一个文件，遍历不会展开 `include`。节点种类和字段名可在 [Token 与语法树契约](python-syntax.md)中查询。

## 收集门调用

继承 `NodeVisitor` 并按节点的 `kind` 定义方法。下面的访问器只收集 `Call` 的名称，跳过参数中的函数调用。

```python
import qasmkit as q

class GateNames(q.NodeVisitor):
    def __init__(self) -> None:
        self.names: list[str] = []

    def visit_Call(self, node: q.SyntaxNode) -> None:
        name = node.child("name")
        if name is not None and name.value is not None:
            self.names.append(name.value)

parsed = q.parse("OPENQASM 3.1; custom(sin(1.0)) q;")
assert parsed.root is not None
visitor = GateNames()
visitor.visit(parsed.root)
assert visitor.names == ["custom"]
```

未定义处理方法时，访问器会按字段顺序访问子节点。定义方法后，若还需访问子节点，在方法中调用 `self.generic_visit(node)`。语法错误后仍可访问恢复出的树。版本分派失败时 `root` 可能为空。默认遍历使用显式栈。若在自定义处理方法中递归访问子节点，仍受 Python 递归深度限制。

## 批量改写同类节点

继承 `NodeTransformer`。处理方法返回字符串会替换节点所覆盖的源码，返回空字符串会删除它，返回 `None` 会保留它。新文本在本轮不会被再次访问。示例会替换所有角色为 `name` 的同名标识符，包括声明中的名称。它不做作用域分析。

```python
import qasmkit as q

class Rename(q.NodeTransformer):
    def visit_Ident(self, node: q.SyntaxNode) -> str | None:
        if node.role == "name" and node.value == "custom":
            return "vendor"
        return None

parsed = q.parse("// 😀\r\ncustom q;", version="2.0")
result = Rename().transform(parsed)
assert result.ok, result.diagnostics
assert result.source.text == "// 😀\r\nvendor q;"
```

## 按节点编辑并检查结果

`EditableAst` 以原始节点的 UTF-8 字节范围记录编辑，保留范围外的注释和空白。删除列表元素时分隔符可能在范围之外，可改写整个父节点。不要同时替换父节点和子节点。

```python
import qasmkit as q

editor = q.EditableAst(q.parse("qubit q; reset q; reset q;", version="3.0"))
_, first, second = editor.root.children
editor.remove(second)
editor.replace(first, "barrier q;")
assert editor.to_source() == "qubit q; barrier q; "
result = editor.parse()
assert result.ok, result.diagnostics
assert q.analyze(result.source.text, version="3.0").ok
```

编辑需要未截断的解析树。无位置、空范围或来自其他解析结果的节点会触发 `ValueError`，即使两次解析的源码相同。替换文本总量和生成的文件分别限 8 MiB。输出时会拒绝重叠编辑。`parse()` 和 `transform()` 保留原方言与文件名，返回新树及语法诊断。检查 `ok` 后再使用结果，需要语义验证时调用 `analyze()`。继续编辑新树时，用新结果构建另一个 `EditableAst`。
