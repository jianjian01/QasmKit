# 把自定义门和检查规则接入 Python 前端

有关安装和内置检查，见 [Python 教程](python.md)。需要按节点定位或修复违规调用时，可结合[访问器和改写器](python-editing.md)使用。

每个 SDK 实例创建自己的 `Frontend`，选择固定方言。两套方言都可以用 `register_gate` 注册单条无版本头的门定义。源码用 `include "custom.inc";` 指定导入位置，因此不会改变用户文件的行号或字节偏移。可以用构造参数 `library` 自定义虚拟路径，它须从虚拟根目录开始，使用普通路径段，不能占用标准库名。

## 定义门并下沉

```python
import qasmkit as q

for dialect, reg in [("2.0", "qreg q[1];"), ("3.0", "qubit q;"), ("3.1", "qubit q;")]:
    sdk = q.Frontend(dialect)
    sdk.register_gate("gate flip a { U(pi,0,pi) a; }")
    source = f'include "custom.inc"; {reg} reset q; flip q;'
    result = sdk.analyze(source)
    program = result.require_program()
    assert program.sources[0].text == source
    assert program.to_ir().stats().user_gate_counts == {"flip": 1}
```

为避免注册门被相对路径中的同名文件替换，注册门后，虚拟文件不能使用注册路径，也不能以 `/` 加完整注册路径结尾。例如注册默认库后，传入 `dir/custom.inc` 将引发 `ValueError`。需要保留该文件时，可改用 `library="sdk/gates.inc"` 并相应更新导入语句。普通 `q.analyze` 仍按相对路径优先查找。

注册时检查语法、重复名称和虚拟库大小。导入时执行原生作用域解析、类型检查和参数检查。定义可以调用同一库中先注册的门。虚拟文件仍计入文件数和字节预算。QASM 2 还允许注册 opaque 声明，仿真器不保证能够执行它。不要通过拼接版本头或替换用户源码注册门。

## 用符号 ID 定位违反规则的调用

```python
import qasmkit as q

def deny_flip(program):
    model = program.semantic
    for gate in model.symbols_named("flip"):
        if gate.kind == "gate":
            for ref in model.references_to(gate.id):
                yield q.RuleDiagnostic("SDK001", "此后端不允许 flip", ref.span)

sdk = q.Frontend("3.1")
sdk.register_gate("gate flip a { U(pi,0,pi) a; }")
sdk.register_rule(deny_flip)
result = sdk.analyze('include "custom.inc"; qubit q; reset q; flip q;', filename="app.qasm")
assert not result.ok and result.program is None
try:
    result.require_program()
except q.RuleError as error:
    finding = error.diagnostics[-1]
    assert error.phase == "rule" and finding.code == "SDK001"
    assert finding.primary.filename == "app.qasm"
    assert finding.primary.text() == "flip"
```

规则只在原生验证成功后按注册顺序执行，接收只读 `Program`，返回或逐条产生 `RuleDiagnostic`。用 `severity="warning"` 或 `"note"` 提示用户，默认 `"error"` 会阻止交付程序。位置可省略，提供时必须属于本次分析。规则产生超过 1024 条结果时，最后一条换为 `RULE_LIMIT`，结果标记截断并阻止交付。规则是调用方提供的 Python 代码，运行时间和副作用由调用方管理，回调抛出的异常原样传播。

`ExtensionAnalysis.require_program()` 在原生或扩展检查失败时均抛 `RuleError`。即使规则阻止返回程序，仍可访问 `result.semantic` 检查原生语义表。通过异常的 `phase` 区分版本分派、原生验证和规则失败。自定义规则可以收紧验证条件，不能改变词法、文法或绕过原生验证。
