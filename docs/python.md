# Python 教程：复用 OpenQASM 前端与运行电路

使用启用 GIL 的 CPython 3.11 及以上版本，可以检查、规范化和采样 OpenQASM 2.0、3.0、3.1。安装匹配平台的 wheel 后无需 Rust、NumPy 或量子 SDK。尚未验证 free-threaded Python。

本教程先介绍如何给自己的 SDK 和编辑器接入前端，再演示 Bell 态、多文件项目和诊断定位。每段 Python 示例都能单独运行。根据手头的输入选择入口。

| 场景 | 调用 | 成功时得到 | 源码有错时 |
| --- | --- | --- | --- |
| 分词、语法高亮 | `q.lex(text)` | `SyntaxResult.tokens` | 检查诊断与部分 token |
| 自定义 SDK 导入、语法检查 | `q.parse(text)` | `SyntaxResult.root` 和 token | 可遍历恢复出的节点 |
| 语义检查、批量收集错误 | `q.analyze(text)` | 含 `program` 的 `Analysis` | 检查 `ok` 和 `diagnostics` |
| 脚本中直接使用源码字符串 | `q.loads(text)` | `Program` | 抛出 `QasmError` |
| 读取磁盘上的 UTF-8 根文件 | `q.load(path)` | `Program` | 抛出 `QasmError` |

`Program` 保存通过验证的程序。要规范化源码，用 `program.to_source()`。要统计或采样，先用 `program.to_ir()` 转换到语言无关的中间表示（IR），得到 `Circuit`。

## 安装 Python 包

### 从 PyPI 安装

```sh
python -m pip install qasmkit
```

预发布版本使用 `python -m pip install --pre qasmkit`。安装完成后，可以运行 `python -I -c "import qasmkit; print(qasmkit.__version__, qasmkit.__file__)"` 检查安装的解释器和版本。

### 从本地 wheel 安装

在已激活的虚拟环境中执行以下命令，把 `wheelhouse` 换成存放当前平台 wheel 的目录。包名中的 `cp311-abi3` 表示扩展使用从 CPython 3.11 开始的稳定 ABI。操作系统和 CPU 架构仍需匹配。

```sh
python -m pip install --no-index --find-links wheelhouse --only-binary=:all: qasmkit
python -I -c "import qasmkit; print(qasmkit.__version__, qasmkit.__file__)"
```

安装完成后，把任一 Python 示例保存为 `demo.py`，运行 `python demo.py`。如果遇到 `ModuleNotFoundError`，用 `python -m pip show qasmkit` 检查该解释器中的安装位置，避免把脚本命名为 `qasmkit.py`。

在交互式环境里导入 `qasmkit` 后，可以用 `help(qasmkit.analyze)` 或 `help(qasmkit.Circuit.sample)` 查看参数、返回值与异常。安装包还附带语法、编辑、扩展和编辑器指南，可以离线查阅。

### 从 Git 源码构建 wheel

准备 Rust 1.91 或更高版本和 CPython 3.11。以下命令与 CI 使用相同的构建脚本。先从仓库根目录创建并激活虚拟环境。macOS 和 Linux 使用以下命令。

```sh
work=$(mktemp -d)
python3.11 -m venv "$work/env"
. "$work/env/bin/activate"
```

Windows PowerShell 使用以下命令。

```powershell
$work = Join-Path $env:TEMP ([guid]::NewGuid().ToString())
py -3.11 -m venv "$work/env"
& "$work/env/Scripts/Activate.ps1"
```

接下来的命令适用于两种环境。将 wheel 输出到新目录，避免安装时选中旧版本。

```sh
cd bindings/python
python -m pip install maturin==1.13.3
python build_dist.py build --release --locked -i python --out "$work/wheels"
python -m pip install --no-index --find-links "$work/wheels" --only-binary=:all: qasmkit
python -I -c "import qasmkit; print(qasmkit.__version__, qasmkit.__file__)"
```

Git 检出通过符号链接复用教程和许可证。若 Git 把链接检出为普通文本，`build_dist.py` 会在打包时临时展开这些文件，结束时恢复原文。同一检出中的构建请串行执行。安装 wheel 或解包的源码包（sdist）无需创建链接。

### 维护者验证

在上一步的 `bindings/python` 目录和虚拟环境中运行以下命令。`-I` 让 Python 从安装环境导入包，避免误用当前目录的源码。

```sh
cargo test --locked -p qasmkit-python
python -I -m unittest discover -s tests
python -m pip install mypy==1.18.2
python -I -m mypy --strict tests/typed_usage.py
python -I -m mypy --strict python/qasmkit
```

Rust 包 `qasmkit-python` 与工作区共用版本和 Cargo.lock，PyO3 使用 `abi3-py311`。扩展链接由 maturin 处理。根库的普通依赖图不引入 PyO3，工作区的 fetch 和 vendor 会包含它。

要验证源码包是否自包含，在 macOS 或 Linux 上接着运行以下命令。CI 在 Linux 上执行这项检查。打包时 maturin 只收录绑定依赖的成员。解包后 Cargo 需要从锁文件移除无关成员，因此在仓库中用 `--locked` 构建，在解包目录中用离线模式重建，复用已缓存的 Rust 依赖和当前环境中的 maturin。

```sh
python build_dist.py sdist --out "$work/dist"
mkdir "$work/src"
tar -xzf "$work"/dist/*.tar.gz -C "$work/src"
cd "$work"/src/qasmkit-*/
CARGO_NET_OFFLINE=true python -m pip wheel --no-index --no-build-isolation --no-deps --wheel-dir rebuilt .
python -m pip install --no-index --force-reinstall rebuilt/*.whl
python -I -m unittest discover -s bindings/python/tests
```

## 在自己的 SDK 或编辑器里复用前端

库作者可以在任一步拿到结果。高亮只需 `lex`。导入自己的数据结构时直接调用 `parse`，它在一次扫描中同时返回 token 和语法树，无需先调用 `lex`。需要 QasmKit 解析 include、查找符号和检查类型时再选 `analyze`。三个入口各自接收源码，分别调用会重新处理输入。

### 给编辑器提供 token

```python
import qasmkit as q

text = "// 量子位 😀\r\nqubit λ;"
r = q.lex(text, version="3.1", filename="editor.qasm")
assert r.ok
assert "".join(t.text for t in r.tokens) == text
names = [
    (t.text, r.source.utf16_position(t.span.start))
    for t in r.tokens if t.kind == "Identifier"
]
assert names == [("λ", (1, 6))]
```

`TokenStream` 支持迭代、`len()` 和整数下标，按需创建 Python 对象。两版都保留注释和空白，不含 EOF。用 `t.is_trivia` 跳过空白、换行和注释。QASM 2 的 `qreg`、标识符和分号分别是 `KwQReg`、`Ident`、`Semi`，QASM 3 的 `qubit`、标识符和分号分别是 `Keyword`、`Identifier`、`Symbol`。分类来自各自的 Rust 词法器。QASM 2 还会从源码间隙恢复空白和块注释，非法块注释仍有诊断。

### 将两种方言的自定义门导入自己的库

下面的导入器只接受顶层的 include 和命名门调用。门由下游 SDK 提供，导入时无需提供 vendor.inc。遇到其他语句直接报错，以免把条件、循环或门定义里的调用当成无条件执行的操作。

```python
from dataclasses import dataclass
import qasmkit as q

@dataclass(frozen=True)
class Operation:
    name: str
    args: tuple[str, ...]
    operands: tuple[str, ...]

def import_ops(text):
    result = q.parse(text)
    if not result.ok or result.root is None:
        raise ValueError([str(d) for d in result.diagnostics])
    ops = []
    for stmt in result.root.children:
        if stmt.kind in {"VersionHeader", "Include"}:
            continue
        if stmt.kind != "Call" or any(
            c.role in {"modifier", "duration"} for c in stmt.children
        ):
            raise ValueError(f"Unsupported operation at {stmt.span.text()}")
        args = tuple(c.span.text() for c in stmt.children if c.role == "arg")
        operands = tuple(c.span.text() for c in stmt.children if c.role == "operand")
        ops.append(Operation(stmt.child("name").value, args, operands))
    return ops

for version in ("2.0", "3.0", "3.1"):
    src = f'OPENQASM {version}; include "vendor.inc"; custom(1+2) q[0], q[1];'
    assert import_ops(src) == [Operation("custom", ("1+2",), ("q[0]", "q[1]"))]
    assert not q.analyze(src).ok
```

`SyntaxNode.kind` 表示节点类型，`role` 表示它在父节点中的字段。用 `child("name")` 取首个匹配项，缺失时返回 `None`。重复字段请遍历 `children`。标量 `value` 是字符串或 `None`，整数保留拼写，避免超宽数丢失。原文用 `span.text()` 读取。合成字段的 `span` 可能为 `None`，类型和修饰符的位置只覆盖名称。根节点覆盖完整输入。

| 需要读取的结构 | QASM 2 | QASM 3 |
| --- | --- | --- |
| 寄存器和变量 | `QReg`、`CReg` 下的 `name` 和 `size` | `Declare` 下的 `name`、`type` 和可选 `init`，宽度在类型的 `width` 下 |
| 命名门调用 | `Call` 下的 `name`、`arg`、`operand`，内建 U、CX 分别为 `UGate`、`CxGate` | `Call` 还可带 `modifier`、`duration`，表达式调用为 `CallExpr` |
| 门定义 | `Gate` 下重复的 `body` 操作 | `Gate` 的 `body` 为 `Block`，内含 `statement` |
| 二元表达式 | `Binary.value` 为运算符，子字段为 `left` 和 `right` | 同左 |
| 文件引用 | `Include.value` 是路径，另有 `path` 子节点 | `Include.value` 是路径 |

### 在有错误的源码里继续查找语句

```python
import qasmkit as q

for version, invalid in [("2.0", "qreg q[];"), ("3.1", "qubit ;")]:
    r = q.parse(invalid + "\nreset q;", version=version, filename="draft.qasm")
    assert not r.ok and r.root is not None
    assert r.diagnostics[0].primary.line == 1
    resets = [node for node in q.walk(r.root) if node.kind == "Reset"]
    assert resets[0].span.line == 2
    assert resets[0].span.text() == "reset q;"
```

`walk(root)` 按字段顺序深度优先遍历，包含起点和恢复出的 `Error` 节点。它适合索引、检查和统计。要保留控制流或作用域，请按父子关系处理各个块。原生树只读。用 `EditableAst` 暂存改写，再解析得到新树。需要类型和引用时读取 `Analysis.semantic`。当前不支持在 Python 里替换文法或注册新的语法规则。

自动识别失败或有效版本头与指定版本冲突时，`version` 和 `root` 为 `None`，token 流为空。编辑残缺版本头时可显式指定方言继续扫描和恢复，结果保留 `PY001`，`ok` 为假。语法阶段的诊断包含词法错误，`phase` 标记调用的阶段。资源限制导致的部分结果以 `truncated` 标记，遇到截断不要将结果作为完整输入使用。QASM 3 默认限制 250,000 个 token，绑定对 QASM 2 输出限制 500,000 个 token，两版投影树最多 500,000 个节点。超过绑定限制抛出 `ValueError`。QASM 2 在构建语法树前也检查 500,000 个词法项的预算，含注释，不含空白和 EOF。分析时根文件和首次扫描的包含文件共享这一预算，超限报告 `Q2L010`。这些限制不能约束整个进程的内存。

### 查询声明、类型和引用

`analyze` 完成名字解析后，可以按符号 ID 查找引用。下例的门参数和全局寄存器都叫 a。只比较名字会把它们混在一起。

```python
import qasmkit as q

for version, decl in [("2.0", "qreg a[2];"), ("3.1", "qubit[2] a;")]:
    src = f"OPENQASM {version}; gate rot(t) a {{ U(t,0,0) a; }} {decl} rot(pi) a;"
    model = q.loads(src).semantic
    symbols = model.symbols
    for symbol in model.symbols_named("a"):
        uses = model.references_to(symbol.id)
        assert len(uses) == 1 and symbols[uses[0].symbol_id].name == "a"
        assert symbol.type.width == (1 if symbol.type.scalar else 2)
        print(symbol.kind, symbol.type.name, symbol.type.width, uses[0].span.column)
```

每次访问 `semantic` 都从已有的原生分析表生成一个只读视图，查询多个名字时建议保存在局部变量里。ID 只在同一次分析中有效。数组可查询 `type.shape`，门可查询 `type.parameters` 和 `type.qubits`。QASM 2 的门形参用 `parent_id` 指向所属门，内建 U 和 CX 是关键字，不产生名称引用。QASM 3 的 `instance` 标识文件展开实例。分析有错时，`result.semantic` 仍可提供已成功绑定的子集，版本分派失败则为 `None`。缺失的符号不能视为已验证。

### 从 AST 查询每一个表达式的类型

同一个标识符在不同作用域里可能有不同的类型。编写 SDK 访问器时，对当前节点调用 `model.type_of(node)`。查询会验证方言和整份源文件的内容，并按精确的 UTF-8 字节范围查表。传入修改前的节点会抛出 `ValueError`。首次查询按需建立索引，后续访问同一棵树时复用。

```python
import qasmkit as q

text = "OPENQASM 3.1; uint[8] n = 1; bool flag = n > 0; qubit[2] q; bit c = measure q[1];"
model = q.loads(text).semantic
tree = q.parse(text).require_root()
types = {}
for node in q.walk(tree):
    ty = model.type_of(node)
    if ty is not None:
        types[node.span.text()] = (ty.name, ty.width, ty.scalar)
assert types["n"] == ("uint", 8, True)
assert types["n > 0"] == ("bool", None, True)
assert types["q"] == ("qubit", 2, False)
assert types["q[1]"] == ("qubit", 1, True)
assert types["measure q[1]"] == ("bit", 1, True)
```

只需要类型表时，无需另行调用 `parse`。遍历 `model.expressions` 可取得 `Expression.span`、`instance` 和 `type`。结果依次按源文件编号、起点、终点、展开实例排列。类型是表达式本身的语义类型，赋值时的隐式转换可能改变目标类型。例如 `uint[8] n = 1;` 中字面量 `1` 的类型为 `int`。数组的 `name` 和 `width` 描述元素，`shape` 给出各维长度。仅指定 `#dim` 的形参以 0 表示未知维长。类型对象支持值比较和用作字典键。

QASM 2 的门参数表达式使用实数角度运算，包括整数、函数、括号和嵌套子表达式。寄存器宽度和固定下标在这套文法中属于整数字段。QASM 3 还包含类型宽度、索引选择、数组初始化、函数、测量、时长和量子操作数等表达式。没有对应表达式或未能推导时，查询返回 `None`。错误恢复和预算耗尽时条目可能缺失，使用前检查分析结果。

```python
import qasmkit as q

model = q.loads("OPENQASM 2.0; qreg q[1]; U(-sin(pi/2),0,0) q;").semantic
angles = [e.span.text() for e in model.expressions if e.type and e.type.name == "angle"]
assert "pi/2" in angles and "-sin(pi/2)" in angles
```

同一个 QASM 3 文件多次展开时，每次可见的声明可能不同。传入 `source_id` 时使用 `SourceFile.id` 数字编号。它与分析入口用作虚拟路径的字符串 `source_id` 用途不同。多个实例的结果不一致时，省略 `instance` 会抛出 `ValueError`，不存在的实例会抛出 `IndexError`。

```python
import qasmkit as q

result = q.analyze('OPENQASM 3.1; include "a"; int v; include "a";', includes={"a": "v;"})
assert not result.ok
model = result.semantic
first, second = model.expressions
assert first.type is None
assert model.type_at(0, 1, source_id=second.span.source_id, instance=second.instance).name == "int"
```

### 区分静态类型和后端检查

`analyze`、`loads`、`load` 和 `Frontend.analyze` 默认要求量子索引在编译期确定。能处理动态索引的 QASM 3 后端可显式设置 `dynamic_qubit_indices=True`。QASM 2 使用该选项会抛出 `ValueError`。只要 `program.semantic.runtime_checks` 非空，当前的 `program.to_ir()` 就会抛出 `CircuitError`。即使检查列表为空，转换仍可能因其他 IR 限制失败。

```python
import qasmkit as q

text = "OPENQASM 3.1; int i; qubit[3] q; reset q[i];"
assert not q.analyze(text).ok
program = q.loads(text, dynamic_qubit_indices=True)
check, = program.semantic.runtime_checks
assert (check.kind, check.span.text(), check.width) == ("bounds", "i", 3)

try:
    program.to_ir()
except q.CircuitError as exc:
    assert exc.phase == "lower"
else:
    raise AssertionError("expected the IR conversion to reject a dynamic index")
```

`runtime_checks` 中的 `bounds` 要求归一化负下标并检查维长，`nonzero_step` 要求步长非零，`distinct` 要求同一操作的量子位互异。时序后端还可能需要处理 `device_cycle` 和 `timing_schedule`。后端不能落实这些检查时应拒绝执行。

通过 `program.opaque_calibrations` 可以取得根文件和包含文件中所有未检查内部语言的 `cal` 与 `defcal` 语句位置。单独的 `defcalgrammar` 指令不计入其中。

### 扩展前端和接入编辑器

| 开发任务 | 详细教程 |
| --- | --- |
| 根据语法契约生成适配器 | [查询 Token 和 AST 字段表](python-syntax.md) |
| 编写访问器和改写器 | [继承 NodeVisitor 和 NodeTransformer，批量编辑源码](python-editing.md) |
| 扩展 SDK | [注册门库、编写检查规则、定位违规调用](python-extensions.md) |
| 连续更新源码 | [UTF-16 坐标、增量解析范围和完整回退](python-editor.md) |

这些教程随 wheel 安装。用以下代码可离线查看任意一篇。

```python
from importlib.resources import files

guide = files("qasmkit") / "guides" / "python-editing.md"
print(guide.read_text(encoding="utf-8"))
```

### 选择恢复模式或严格模式

编辑器通常直接使用 `parse` 或 `analyze` 的返回值。编译流水线可用 `require_root()` 拒绝不完整的语法树，用 `require_program()` 拒绝未通过语义验证的程序。两者都复用已有结果。

```python
import json
import qasmkit as q

try:
    q.parse("OPENQASM 3; qubit ; reset q;", filename="draft.qasm").require_root()
except q.QasmSyntaxError as exc:
    assert exc.result.root is not None and exc.phase == "parse"
    report = [q.diagnostic_to_dict(d) for d in exc.diagnostics]
    assert report[0]["primary"]["filename"] == "draft.qasm"
    print(json.dumps(report, ensure_ascii=False))
```

| 失败场景 | 捕获类型 | 可检查的信息 |
| --- | --- | --- |
| 提取完整语法树失败 | `QasmSyntaxError` | `result` 包含恢复结果 |
| 加载或验证失败 | `QasmError` | `analysis` 保留多文件快照 |
| 注册规则后的验证失败 | `RuleError` | `analysis` 包含原生和扩展诊断 |
| 转换 IR、统计或采样失败 | `CircuitError` | `phase` 为 lower、stats 或 sample |
| 规范源码输出失败 | `EmitError` | `str(exc)` 描述原因 |

以上类型都继承 `QasmKitError` 和 `ValueError`。前四类都有 `phase`、`diagnostics` 和 `diagnostics_truncated`。参数类型、选项、索引和整数范围错误分别使用 Python 的 `TypeError`、`ValueError`、`IndexError` 和 `OverflowError`。文件错误和用户回调异常原样传播。进程池中请在工作进程内捕获异常，返回上例的普通字典列表。持有 Rust 快照的异常和节点不能直接 pickle，字典不包含完整源文件，消息与文件名仍可能包含用户输入。

## 1. 用 OpenQASM 2.0 制备 Bell 态

先让第一个量子位进入叠加态，再用受控非门把两个量子位关联起来。最后把两个量子位分别测量到经典寄存器 `c`。一次运行称为一个 shot，重复运行可以观察不同结果出现的频率。

```python
import qasmkit as q

program = q.loads("""
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2]; creg c[2];
h q[0]; cx q[0],q[1]; measure q -> c;
""")
assert 'include "qelib1.inc";' in program.to_source()
circuit = program.to_ir()
stats = circuit.stats()
assert stats.depth == 3
assert stats.standard_gate_counts == {"h": 1, "cx": 1}
assert circuit.qregs == (("q", 0, 2),)
assert circuit.requirements() == ("measure",)
counts = circuit.sample(shots=1024, seed=42)
assert set(counts) == {"00", "11"} and sum(counts.values()) == 1024

print(stats.total_ops, stats.depth)
print(counts)
print("两个测量值相同的频率", (counts["00"] + counts["11"]) / 1024)
```

第一行输出 `4 3`。共执行一个 H 门、一个 CX 门和两次单比特测量。两次测量可以并行，所以电路深度只有 3。第二行只有 `00` 和 `11`，两者理论概率各为一半，有限次采样的次数会有波动。最后一行的频率为 `1.0`。这里检验了两个测量值的关联性，单凭这一组测量还不能证明纠缠。

## 2. 用 OpenQASM 3.0 和 3.1 运行同一电路

两个版本都可以使用 `stdgates.inc`、`qubit` 和 `bit`，并把测量结果赋给经典寄存器。这里要从全零态开始，所以在调用门之前显式执行 `reset q;`。

```python
import qasmkit as q

for version in ("3.0", "3.1"):
    program = q.loads(f"""OPENQASM {version};
include "stdgates.inc";
qubit[2] q;
bit[2] c;
reset q;
h q[0];
cx q[0], q[1];
c = measure q;
""")
    circuit = program.to_ir()
    counts = circuit.sample(shots=2048, seed=42)
    assert counts == circuit.sample(shots=2048, seed=42)
    assert set(counts) == {"00", "11"} and sum(counts.values()) == 2048
    print(program.version, counts)
```

输出两行，分别以 `3.0` 和 `3.1` 开头。固定种子便于重现同一电路的结果。若要验证代码能处理不同随机样本，可改变种子并检查总次数及可能出现的位串。

### 没有版本头时怎么处理

如果上游只传来一段代码，且已经知道方言，可以显式选择版本。选择版本不会转换不同方言的语法。

```python
import qasmkit as q

fragment = "qubit q; reset q;"
result = q.analyze(fragment)
assert not result.ok and result.version is None
assert result.diagnostics[0].code == "PY001"
program = q.loads(fragment, version="3.1")
print(program.version)  # 3.1
```

### 入口参数与版本规则

- `analyze(source, *, version="auto", filename="<input>", source_id="main.qasm", includes=None, dynamic_qubit_indices=False)` 返回只读 `Analysis`。语法、语义、版本路由和 include 错误可通过 `diagnostics` 检查。原生验证成功时 `ok` 为真，允许存在警告。失败时 `program` 为 `None`。
- `loads(source, *, version="auto", filename="<input>", source_id="main.qasm", includes=None, dynamic_qubit_indices=False)` 的参数与 `analyze` 相同，等价于 `analyze(...).require_program()`。该方法复用已有结果，失败抛 `QasmError`，可通过异常的 `analysis` 和 `diagnostics` 继续检查。
- `load(path, *, version="auto", source_id="main.qasm", includes=None, dynamic_qubit_indices=False)` 只读一个 UTF-8 根文件，保留换行，绝对路径用于显示。例如 `q.load("prj/main.qasm", source_id="prj/main.qasm", includes=files)`。同目录文件也需要显式传入。文件系统异常和 `UnicodeDecodeError` 直接向上传递。
- 三个入口都默认使用 `dynamic_qubit_indices=False`。只有 OpenQASM 3.0 和 3.1 可以设为 `True`，OpenQASM 2.0 会抛出 `ValueError`。请先确认后端能处理[运行时检查](#区分静态类型和后端检查)。
- `version` 可显式指定 `"2.0"`、`"3.0"`、`"3.1"`，允许无头输入。默认自动模式跳过前导空白和注释，要求版本头。QASM 2 采用严格语法，允许 `2.00`，拒绝 `2` 和 `02.0`。QASM 3 的 `3`、`03`、`3.00` 归一为 `3.0`，`03.01` 归一为 `3.1`。BOM、未闭合前导块注释、版本冲突、非法或不支持的版本头产生 `PY001`，有效版本为 `None`。识别方言后仍执行原生语法检查。

## 3. 读取多文件项目并保存规范源码

假设项目中有 `main.qasm` 和 `lib/gates.inc`。下面在临时目录创建这两个文件，先观察缺失依赖的错误，再传入允许访问的文件内容。实际使用时可把 `project` 换成项目目录，跳过创建文件的步骤。

```python
from pathlib import Path
from tempfile import TemporaryDirectory
import qasmkit as q

with TemporaryDirectory() as tmp:
    project = Path(tmp)
    root = project / "main.qasm"
    gates = project / "lib" / "gates.inc"
    gates.parent.mkdir()
    gates.write_text("gate flip a { U(pi,0,pi) a; }", encoding="utf-8")
    root.write_text(
        'OPENQASM 3.1; include "lib/gates.inc"; qubit q; reset q; flip q;',
        encoding="utf-8",
    )

    try:
        q.load(root)
    except q.QasmError as exc:
        assert any(d.code == "Q3I002" for d in exc.diagnostics)
        print("需要提供 lib/gates.inc")

    files = {"prj/lib/gates.inc": gates.read_text(encoding="utf-8")}
    program = q.load(root, source_id="prj/main.qasm", includes=files)
    rendered = program.to_source()
    assert 'include "lib/gates.inc";' in rendered and "gate flip" not in rendered
    output = project / "formatted.qasm"
    output.write_text(rendered, encoding="utf-8")
    again = q.load(output, source_id="prj/formatted.qasm", includes=files)
    assert again.to_source() == rendered
    print(again.to_ir().stats().user_gate_counts)  # {'flip': 1}
```

`q.load` 只读取指定的根文件。第一次加载时，即使依赖已在磁盘上，仍会报告 `Q3I002`。第二次加载时，解析器从虚拟目录 `prj/` 查找 `lib/gates.inc`，得到字典中的键 `prj/lib/gates.inc`。保存后再加载验证了格式化结果稳定。若要交付这个项目，还需一并提供依赖文件，临时目录会在示例结束时删除。

### 路径解析规则

`source_id` 与 `includes` 的键使用相对 POSIX 虚拟文件路径。根源码自动注册，`filename` 只用于显示。允许内部 `.`、`..` 和重复斜线，拒绝越过虚拟根目录、绝对路径、反斜杠、冒号、NUL、目录形式及规范化后重名。裸名 `qelib1.inc` 和 `stdgates.inc` 分别优先使用对应方言的内置库。`./stdgates.inc` 等显式相对路径走虚拟文件。先从引用文件所在目录查找，不带点路径段的请求还可回退到虚拟根。

## 4. 把错误标到正确的文件和位置

先在终端检查主标签及关联位置。这里的 `bad` 未定义，问题出在被引用的 `g.inc` 中。

```python
import qasmkit as q

result = q.analyze('OPENQASM 3.1; include "g.inc";',
                   includes={"g.inc": "gate g a { bad a; }"})
for diagnostic in result.diagnostics:
    print(diagnostic)
    if diagnostic.primary:
        print(diagnostic.primary.text())
    for label in diagnostic.labels:
        if label.style == "secondary" and label.span:
            print(label.span.filename, label.span.line, label.span.text())
```

诊断保留原生 code、severity、message、labels 和 notes。phase 为合并后的 `analysis` 或版本路由的 `dispatch`。只保留前端提供的标签，缺少有效位置时 `primary` 或 `label.span` 为 `None`。

`Span.start/end` 是从零开始的 UTF-8 字节半开区间。用 `span.text()` 读取原快照。`span.source_id` 仅在同一结果的 `sources` 元组内有效，与入口的逻辑路径不同。`SourceFile.line_col(offset)` 返回从 1 开始的行和 Unicode 标量列，`utf16_position(offset)` 返回从 0 开始的行和 UTF-16 列。EOF 有效，CRLF 中间计为上一行末尾。越界及非字符边界触发 `ValueError`。

### 转换为编辑器的 UTF-16 范围

下面故意让子文件再次引用根文件，触发循环引用。子文件的第一行含有表情字符，直接拿 UTF-8 字节偏移去切 Python 字符串会使标记错位。

```python
import qasmkit as q

result = q.analyze(
    'OPENQASM 3; include "a.inc";',
    filename="editor.qasm",
    source_id="prj/main.qasm",
    includes={"prj/a.inc": '// 😀\n  include "main.qasm";'},
)
assert not result.ok and result.program is None
for diagnostic in result.diagnostics:
    span = diagnostic.primary
    if span is None:
        print(diagnostic.message)
        continue
    file = result.sources[span.source_id]
    start = file.utf16_position(span.start)
    end = file.utf16_position(span.end)
    print(diagnostic.code, file.name, start, end, span.text())
    if diagnostic.code == "Q3I001":
        assert file.line_col(span.start) == (2, 3)
        assert (start, end) == ((1, 2), (1, 22))
```

编辑器应在 `prj/a.inc` 的第二行标出整个 `include "main.qasm";`。修复时删除子文件对根文件的引用，再分析更新后的文本。如果用户在分析期间继续编辑，先核对文档版本，避免把旧快照的位置应用到新内容。

## 5. 排查电路转换和采样问题

### 为什么验证通过后还会报错

以下 OpenQASM 3 程序语法和语义有效，但转换到 IR 时需要知道量子位的初始状态。如果程序意图是从零态开始，可以在门前添加 `reset`。

```python
import qasmkit as q

try:
    q.loads("OPENQASM 3; qubit q; U(0,0,0) q;").to_ir()
except q.CircuitError as exc:
    assert exc.phase == "lower" and exc.diagnostics[0].code == "Q3C002"
    print(exc.phase, exc.diagnostics[0].code)  # lower Q3C002

fixed = q.loads("OPENQASM 3; qubit q; reset q; U(0,0,0) q;")
assert fixed.to_ir().sample(shots=8) == {"": 8}
```

这里没有声明经典位，因此空字符串汇总了所有 8 次运行。要得到可读的测量结果，需要声明经典位并写入测量值。

### 怎样判断位串左右顺序

Bell 态的两个测量值总是相同，无法用来判断位序。改用一个确定性的测试，把第 0 位翻转，第 1 位保持为零。

```python
import qasmkit as q

circuit = q.loads("""
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2]; creg c[2];
x q[0];
measure q -> c;
""").to_ir()
counts = circuit.sample(shots=32)
assert counts == {"01": 32}
print(counts)
```

输出的 `01` 从左到右依次对应 `c[1]`、`c[0]`。若实际项目中第 0 位出现在左侧，先核对测量写入的经典位索引，以及后续显示代码是否反转了字符串。

### 程序与电路接口参考

- `Program.to_source()` 生成同方言的规范根文件，保留 include 指令。输出上限在 QASM 2 下为 8 MiB，在 QASM 3 下为 4 MiB。重新加载时传入原来的 `source_id` 和 `includes`。只需原文时用 `program.sources[0].text`。QASM 2 按需重解析根文件，QASM 3 复用已验证结果。生成失败抛 `EmitError`。
- `Program.to_ir()` 返回只读 `Circuit`。QASM 2 沿用 Rust 默认 U 相位约定（当前为 Qiskit），只对可信的内置 qelib1 做标准门识别。QASM 3 的分析通过后仍可能无法下沉，例如未初始化的逻辑位需要在 U 前显式写 `reset q;`。绑定不会插入初始化操作，也会拒绝门体中的时长限定符。
- `circuit.num_qubits` 为逻辑位总数。`qregs` 每项依次为名称、逻辑起点和长度。物理位可能没有命名寄存器。`physical_qubit(i)` 查询逻辑位对应的物理编号，未绑定时返回 `None`，编号 0 有效，越界抛 `IndexError`。
- `profile` 给出执行类别，`requirements()` 返回可达指令所需的能力名称。`stats()` 按可达块统计静态调用次数，不展开用户门，不按运行分支概率加权。动态深度无法确定时 `depth` 为 `None`。标准门和用户门的计数字典均为独立副本。
- `sample(*, shots=1024, seed=0)` 使用单线程双精度 CPU 仿真并返回经典位串计数。同一电路和种子可复现，种子为无符号 64 位整数。经典寄存器按声明顺序由低位向高位排列，显示时高位在左，保留前导零。不会自动测量，没有经典位时返回 `{"": shots}`。
- 下沉、统计和采样失败抛 `CircuitError`，可读取 `phase`（`lower`、`stats`、`sample`）、`diagnostics` 和 `diagnostics_truncated`。参数无法转换为 Rust 无符号整数时可能先抛 `OverflowError`。

## 限制

- 根文件和每个虚拟文件各限 8 MiB，最多 256 个虚拟文件，虚拟文件内容共限 16 MiB。文件名和路径各限 4096 UTF-8 字节。入口超限或配置错误抛 `ValueError`，类型错误抛 `TypeError`。文件读取至多 8 MiB 加 1 字节。
- 虚拟解析累计读取预算 64 MiB，重复读取重复计费。原生前端的其他预算仍有效，例如 QASM 3 最多 128 个不同文件、共 8 MiB、展开 16 MiB。分析阶段超限通过诊断报告。
- Python 最多展示 1024 条诊断。原生 QASM 3 默认最多 100 条。`diagnostics_truncated` 表示已知截断。绑定为 QASM 2 的根文件词法与语法分析、include 展开、语义分析分别设置 1025 条采集上限，多保留的一条用于判断截断。诊断数量限制无法约束整个进程的内存或运行时间。处理外部不可信输入时，建议在独立进程中设置内存、并发和超时限制。
- 校准体仍可能按不透明文本处理，验证成功不保证 OpenPulse 体合法。未开放可编辑 IR、跨版本导出、Builder、态向量和期望值接口。
- 统计使用 IR 默认工作量上限 1000 万。采样限制为 1 至 100 万次，仿真托管内存上限 256 MiB，执行工作量上限 2³⁰，压缩结果和展开字典估算各限 64 MiB。字典按每个唯一结果 `2 × 位宽 + 256` 字节估算，实际 Python 内存可能不同。
