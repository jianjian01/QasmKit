# 用 Python 处理编辑器中的连续修改

[Python 教程](python.md)介绍了单次解析。编辑器可为每个打开的 OpenQASM 2.0、3.0 或 3.1 文件保留一个 `EditorDocument`。文档只做语法检查，不展开包含文件。需要符号和类型检查时，向 `analyze()` 传入当前的 `doc.source.text` 和相应选项。如果项目使用自定义门库或检查规则，请改用[配置好的 Frontend](python-extensions.md) 调用 `analyze()`。

## 从 UTF-16 位置更新源码

`offset_at(line, character)` 接收从零开始的行号和 UTF-16 码元列号，返回 UTF-8 字节偏移。`apply_edit` 的两个偏移均以修改前的文档为准，左闭右开。每次修改后，请按新版本计算下一次修改的位置。

```python
import qasmkit as q

doc = q.EditorDocument("// 🙂\r\nOPENQASM 3.1;\nqubit[2] q;\nreset q;")
assert doc.offset_at(0, 5) == 7
first_reset = doc.statements[-1]
doc.apply_edit(doc.offset_at(2, 6), doc.offset_at(2, 7), "12")
assert doc.ok and doc.reused_statements == 1
reset = doc.statement_at(doc.offset_at(3, 0))
assert reset.node is first_reset.node
assert reset.start == first_reset.start + 1
assert doc.position_at(reset.start) == (3, 0)
assert doc.token_at(reset.start).text == "reset"
assert reset.byte_range(reset.node) == (reset.start, reset.end)
```

行尾支持 LF、CRLF 和 CR。行末位置对应整个换行符之前。越界、拆开 UTF-8 字符或 UTF-16 代理对、替换范围反向、修改后超过 8 MiB 都会引发 `ValueError`，文档保持原样。参数类型错误会引发 `TypeError`。

## 增量解析的范围

首次加载会完整解析。文档没有诊断时，编辑器会尝试只对受影响的顶层语句及必要的相邻空白和注释重新分词、解析。插入、删除、跨语句替换都可以复用范围外的语句。修改嵌套代码时，会重新解析包含它的整条顶层语句。即使文件超过 64 KiB 也能使用这条路径。

`reused_statements` 记录上次修改沿用的顶层语句子树数。源码未变时沿用所有语句。编辑器仍会复制源码、维护行索引并调整后续词法单元和语句的位置，修改开销仍随文档大小增长。

修改版本头、产生语法错误或无法确认词法边界安全时，编辑器完整解析新版本。例如，删除换行可能让行注释或 `pragma` 吞掉后续语句。为保留解析预算并限制旧快照占用，修改前后任一词法流超过 100,000 个单元（含空白和注释），或自上次全量解析以来局部片段累计超过 8 MiB 时，也会完整解析。语法错误保留在 `diagnostics` 中，仍可查看恢复出的语句。使用 `ok` 和 `truncated` 判断结果是否完整有效。

`statements` 不含版本头。`EditorStatement.start` 和 `end` 对应取得该语句时的文档。其 `node.span` 始终指向原解析快照，可能只覆盖局部片段。遍历 `q.walk(statement.node)` 时，用 `statement.byte_range(node)` 获取该版本的字节范围，再用 `doc.position_at` 转换为编辑器位置。文档再次修改后应重新查询语句。传入另一棵树的节点会引发 `ValueError`。

## 结合类型信息提供悬停提示

编辑后的语句可能来自不同快照。先用 `byte_range` 映射到当前文档，再把映射后的字节范围传给同一版本的 `model.type_at`。它按完整表达式范围查询。这里语法树增量更新，语义分析仍对当前完整源码执行。异步编辑器应记录请求所属版本，丢弃过时结果。

```python
import qasmkit as q

doc = q.EditorDocument("OPENQASM 3.1; int n=1; bool flag=n>0;")
i = doc.source.text.index("=1;") + 1
doc.apply_edit(i, i + 1, "123")
model = q.loads(doc.source.text).semantic
statement = doc.statements[-1]
comparison = statement.node.child("init")
assert model.type_at(*statement.byte_range(comparison)).name == "bool"
assert model.type_at(*statement.byte_range(comparison.child("left"))).name == "int"
```
