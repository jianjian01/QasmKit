# OpenQASM 3.0 / 3.1 规范兼容性与实现边界

本页说明 `qasmkit::qasm3` 对 **OpenQASM 3.0 与 3.1** 规范的支持范围、两个小版本之间的显式行为差异、确定的数值/位宽实现上限，以及与 OpenQASM 2 的兼容边界。

---

## 1. OpenQASM 3.0 与 3.1 的显式差异

`qasm3` 支持版本头 `OPENQASM 3;`（归一为 `3.0`）、`OPENQASM 3.0;` 与 `OPENQASM 3.1;`。以下行为会随有效版本号自动切换：

| 特性 | OpenQASM 3.0 | OpenQASM 3.1 |
| :--- | :--- | :--- |
| **`switch` / `case` / `default`** | 视为普通标识符；写 `switch (...) { ... }` 触发 `Q3V001` | 词法层识别为关键字，可解析并检查 `switch` 语句 |
| **独立作用域块 `{ ... }`** | 触发 `Q3V001` | 允许作为独立语句并引入新词法作用域 |
| **虚数字面量空白** | `im` 前仅允许 ASCII 空格 `' '` | `im` 前允许 `' '` 与 `'\t'` |
| **时长字面量空白** | 数值与单位（`dt`/`ns`/`us`/`µs`/`ms`/`s`）间不允许空白 | 数值与单位间允许 `' '` 与 `'\t'` |
| **内置 `stdgates.inc` 的 `cu`** | `cu(t, p, l, g)` 相对 $U_{Q3}$ 相位为 $g - t/2$（直接映射 `StandardGate::Cu`） | `cu(t, p, l, g)` 相对 $U_{Q3}$ 相位为 $g$（下沉 IR 时通过 `q3_cu31` 保持相位） |

> **说明**：数组空切片范围在语义层统一放行（符合 OpenQASM 3.1 数组切片语义）；量子与经典 `bit[N]` 寄存器切片仍禁止空选区。

---

## 2. 语言特性支持矩阵

### 前端解析与语义检查（`analyze*`）

| 领域 | 支持内容 |
| :--- | :--- |
| **词法与标识符** | 行注释 `//`、非嵌套块注释 `/* */`；支持 **Unicode 17.0.0** 字母/字母数字标识符（`Lu`/`Ll`/`Lt`/`Lm`/`Lo`/`Nl` + `_`）；`0b`/`0o`/`0x`/十进制与数字间 `_`；比特串、虚数、时长与 `$N` 硬件位 |
| **经典标量与常量** | `bool`、`int`/`int[N]`、`uint`/`uint[N]`、`float`/`float[N]`、`angle`/`angle[N]`、`complex[float[N]]`、`bit`/`bit[N]`、`duration`、`stretch`；`const` 编译期求值；内置常量 `pi`/`π`、`tau`/`τ`、`euler`/`ℇ`；内置数学函数 `sin`/`cos`/`tan`/`arcsin`/`arccos`/`arctan`/`exp`/`log`/`sqrt`/`ceiling`/`floor`/`real`/`imag`/`popcount`/`mod`/`pow`/`rotl`/`rotr`/`sizeof` |
| **数组与切片** | 全局 `array[Scalar, d1, ..., dk]`（最多 7 维）、嵌套初始化、`++` 沿第 0 维拼接、多维下标与切片；`bit[N]` 与整数/角度的位级索引 |
| **量子存储与门** | 全局 `qubit`/`qubit[N]`、`$N` 物理量子位、`let` 量子别名、内置 `U`/`gphase`、内置 32 门 `stdgates.inc`、用户 `gate`、修饰符 `ctrl`/`negctrl`/`inv`/`pow`、寄存器广播、`measure`/`reset`/`barrier` |
| **控制流** | `if`/`else`、`while`、`for`（集合、闭区间范围、1D 数组或 `bit[N]`）、`switch`（3.1）、`break`/`continue`/`end`、独立块（3.1） |
| **子程序与外部函数** | 全局 `def`（量子、标量、`readonly`/`mutable` 固定形状或 `#dim = N` 数组引用参数、直接递归跟踪、副作用与必达返回检查 `Q3S005`）与 `extern`（仅经典参数） |
| **时序系统** | `duration`（精确有理数 `i128/i128` 运算，`dt` 与 SI 单位混合记录 `DeviceCycle`）、`stretch`（线性约束记录 `TimingSchedule`）、`delay`、`box`、`durationof` |
| **校准与指令** | `defcalgrammar`、`cal`、`defcal`（校验头部参数、物理/形式量子位与返回类型，校准体按括号配平扫描为不透明块）；`pragma`/`#pragma` 与 `@annotation` |
| **I/O 变量** | 全局 `input`（不可变）与 `output` 声明；未显式声明 `output` 时 `VerifiedProgram::outputs()` 按规范回退到所有可变全局经典变量 |

### 与 OpenQASM 2 的旧语法兼容边界

- **支持**：旧式寄存器声明 `qreg` / `creg` 以及 `stdgates.inc` 中的 `CX`（按规范正文语义作为标准 CNOT）。
- **不支持**：`opaque` 门声明（OpenQASM 3 已由 `defcal` 替代，IR 提升遇到 `opaque` 门会返回 `Q3C001`）；已废弃的 `~=` 赋值运算符（在 OpenQASM 3.1 勘误中移除，解析器直接报 `Q3P008`）。

### IR 转换边界

取得 `VerifiedProgram` 表示源码通过了前端检查。IR 双向转换仅支持可执行电路子集。下沉时，3.1 独立块中的操作按顺序写入当前块，`if` 仅支持基于标量 `bit` 或整个比特寄存器的受限反馈条件。子程序、循环、`switch`、时序、校准、指令、动态索引与非 `bit` 运行时存储等超出子集的构造会触发 `Q3C001`。无法证明初始化时返回 `Q3C002`。详见 [QASM 3 与 IR 双向转换](./ir-conversion.md)。

---

## 3. 明确的实现上限

以下是 `qasm3` 在类型系统、常量求值与内部数据结构中明确约定的边界：

| 类别 | 实现上限 |
| :--- | :--- |
| `float[N]` / `complex[float[N]]` 精度 | 仅支持 IEEE 754 `32` 位与 `64` 位（未指定位宽时默认 `64` 位） |
| `int[N]` / `uint[N]` 位宽 | `1..=128` 位；编译期常量求值域为 `i128` / `u128`（移位量 `< 128`） |
| 未指定位宽 `int` / `uint` / `angle` 位索引 | 视作 `64` 位 |
| 定宽 `angle[N]` 精度 | `1..=53` 位（模 $2\pi$ 并按 `round_ties_even` 量化） |
| 比特串字面量 | 至多 128 位折叠为 `Value::BitString`，可用作 `const` 初始化值。更宽的字面量以精确的 `UnsignedInt` 保存，可通过 `VerifiedProgram::wide_bitstring` 查询。总宽度受 `AnalyzeOptions::max_width` 限制 |
| 数组维度与总元素数 | `1..=7` 维；各维乘积不超过 `AnalyzeOptions::max_width`（默认 `1_000_000`） |
| 硬件量子比特 `$N` | 前端解析与语义表支持 `u64`（`0..=u64::MAX`）；下沉到 IR 时要求 `<= u32::MAX` |
| `duration` 常量有理数 | `i128` 分子 / 正 `i128` 分母（浮点转有理数最多尝试 $10^{12}$，回退分母 $10^9$） |
| 门体 / 转换整数幂与参数 | 下沉 `pow(n)` 或提升整数门参要求 $|n| \le 2^{53}$ |
| 嵌套与递归深度 | 表达式树高度受 `ParseOptions::max_depth` 限制（默认 `48`，可调高），解析器递归深度另受 `min(max_depth, 48)` 限制；语义求值/视图选择/`lvalue` 链 `<= 48`；校准块花括号嵌套上限为 `max_depth.clamp(1, 256)`；IR 角度表达式折叠 `<= 40` |

---

## 4. 防耗尽预算与平台安全

- **输入要求**：整个 crate 启用 `#![forbid(unsafe_code)]`。词法和解析入口接收 `&str`，调用方需先将原始字节解码为有效 UTF-8。遇到语法错误时，解析器会报告诊断并尽量保留可恢复的结构。
- **可失败分配**：前端与转换器在多处使用 `try_reserve` / `try_reserve_exact`，可将部分分配失败报告为 `Q3R001` 或 `EmitError`。各阶段的预算限制具体资源用量，无法保证进程在系统内存耗尽时仍能恢复。
- **无文件系统耦合**：与 `qasm2` 一致，不直接调用 `std::fs`，由宿主提供 `IncludeResolver`，便于在 WASM 与受限沙箱环境中使用。

---

## 相关文档

- 查看全部预算与默认阈值：[配置项速查表](./options-reference.md)
- 查看全部 36 个诊断码：[诊断码与错误速查表](./diagnostics-reference.md)
- 返回文档总索引：[QasmKit 文档](../README.md)
