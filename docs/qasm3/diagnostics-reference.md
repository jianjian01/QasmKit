# 诊断码与错误速查表

OpenQASM 3 前端与 IR 转换共有 **36 个**稳定的 `Q3<类别><三位编号>` 诊断码（严重级别均为 `Severity::Error`），以及用于 AST 构造和源码生成的 `EmitError`：

- **`Q3L`**（Lexing）：词法阶段（`Q3L001`–`Q3L007`，共 7 个）
- **`Q3V`**（Version）：版本头与版本门控（`Q3V001`–`Q3V005`，共 5 个）
- **`Q3P`**（Parsing）：语法阶段（`Q3P001`–`Q3P009`，共 9 个）
- **`Q3I`**（Include）：展开阶段（`Q3I001`–`Q3I003`，共 3 个）
- **`Q3S`**（Scope / Semantic）：作用域、声明与控制流（`Q3S001`–`Q3S005`，共 5 个）
- **`Q3T`**（Type / Value）：类型、常量求值、形状与时序校验（`Q3T001`，共 1 个）
- **`Q3B`**（Broadcast / Aliasing）：广播宽度与量子/数组重叠（`Q3B001`–`Q3B002`，共 2 个）
- **`Q3C`**（Conversion）：IR 双向转换子集与初始化证明（`Q3C001`–`Q3C002`，共 2 个）
- **`Q3R`**（Resource）：资源预算、深度、宽度与字面量长度上限（`Q3R001`–`Q3R002`，共 2 个）

---

## 一、词法诊断（`Q3L001`–`Q3L007`）

| 诊断码 | 触发原因 | 处理建议 |
| :---: | :--- | :--- |
| `Q3L001` | 数字字面量缺少数字、出现超出进制的数字或非法下划线位置（首尾或连续 `_`） | 按十进制或 `0b`/`0o`/`0x` 规范修正数字字面量 |
| `Q3L002` | 块注释 `/* ...` 到达文件末尾仍未闭合 | 补齐闭合的 `*/` |
| `Q3L003` | 硬件量子比特 `$` 后未紧跟 ASCII 数字 | 写为 `$0`、`$1` 等有效非负整数编号 |
| `Q3L004` | 无法识别的非法字符 | 删除非法字符或检查编码 |
| `Q3L005` | 单引号或双引号字面量在换行或 EOF 前未闭合 | 补齐闭合引号并确保路径/比特串不跨行 |
| `Q3L006` | `include`/`defcalgrammar` 路径为空或含制表符 `\t`；或非路径上下文出现单引号字符串或非法二进制比特串 | 使用合法非空路径，或仅含 `0`/`1`（及数字间 `_`）的双引号比特串 |
| `Q3L007` | `cal { ... }` / `defcal ... { ... }` 校准块在 EOF 前未配平花括号 | 补齐校准块的闭合 `}` |

---

## 二、版本头与版本门控诊断（`Q3V001`–`Q3V005`）

| 诊断码 | 触发原因 | 处理建议 |
| :---: | :--- | :--- |
| `Q3V001` | 在 OpenQASM 3.0 程序中使用了 3.1 专属语法（独立 `{ ... }` 语句块或 `switch` 语句） | 将文件头升级为 `OPENQASM 3.1;`，或改写为 3.0 兼容写法 |
| `Q3V002` | `ParseOptions::default_version` 或 `OPENQASM` 后的版本号无效或不受支持 | 使用 `3`、`3.0` 或 `3.1`（OpenQASM 2.0 请改用 `qasmkit::qasm2`） |
| `Q3V003` | `OPENQASM` 关键字后缺少版本号 | 补充版本号（如 `OPENQASM 3.0;`） |
| `Q3V004` | 开启 `ParseOptions::require_header = true` 时，根文件开头缺少 `OPENQASM` 版本头 | 在文件首条语句添加 `OPENQASM 3.0;` 或 `OPENQASM 3.1;` |
| `Q3V005` | `OPENQASM` 版本头出现在被 `include` 的头文件片段中，或未位于根文件首条非空白语句位置 | 仅在根文件开头保留唯一的版本头 |

---

## 三、语法诊断（`Q3P001`–`Q3P009`）

| 诊断码 | 触发原因 | 处理建议 |
| :---: | :--- | :--- |
| `Q3P001` | 缺少闭合分隔符 `)`、`]` 或 `}`（附带 `"opened here"` 次级标签） | 补齐对应的闭合括号 |
| `Q3P002` | 缺少必需的标点、关键字、语句末尾 `;` 或 `cal`/`defcal` 校准块 | 按诊断位置补全语法元素 |
| `Q3P003` | 在期望标识符的位置遇到了其他词法单元 | 提供合法的 OpenQASM 3 标识符 |
| `Q3P004` | 缺少表达式、空索引集合 `{}`、`::` 切片缺少步长，或 `for ... in [...]` 方括号内不是范围表达式 | 补全合法表达式或 `start:step:stop` 范围 |
| `Q3P005` | 缺少语句体、`pragma`/`#pragma` 缺少内容，或遇到了无效/不支持的语句起始词法单元 | 补充合法语句或 `pragma` 内容 |
| `Q3P006` | `include` 后缺少路径字符串，或 `defcalgrammar` 后缺少文法名字符串 | 补充双引号或单引号字符串字面量 |
| `Q3P007` | 在期望标量类型、参数类型或 `const` 经典类型的位置遇到了非法类型 | 使用合法的标量或参数类型 |
| `Q3P008` | 使用了已废弃的 `~=` 赋值运算符（OpenQASM 3.1 勘误已移除），或标识符/下标语句后不是合法赋值或调用 | 改用标准赋值运算符（`=`、`+=`、`-=` 等）或补全语句 |
| `Q3P009` | `@annotation` 后未跟随语句，或直接附着在 `pragma`/`#pragma` 上 | 将注解附着在合法的可注解语句之前 |

---

## 四、Include 展开诊断（`Q3I001`–`Q3I003`）

| 诊断码 | 触发原因 | 处理建议 |
| :---: | :--- | :--- |
| `Q3I001` | 检测到循环 `include`（按 `ResolvedInclude.id` 判定当前活跃展开栈，附 `"first entered here"` 标签） | 打破循环依赖；配合 `analyze_with_id` 确保根文件 ID 与 resolver 规范一致 |
| `Q3I002` | 宿主 `IncludeResolver` 解析失败（未找到文件、权限拒绝或 I/O 错误） | 检查路径、注册对应文件，或核对 `StdlibPolicy` 配置 |
| `Q3I003` | 同一规范 ID 在多次解析中返回了不同的文件内容 | 确保同一 `ResolvedInclude.id` 对应稳定不变的内容 |

---

## 五、作用域、声明与控制流语义诊断（`Q3S001`–`Q3S005`）

| 诊断码 | 触发原因 | 处理建议 |
| :---: | :--- | :--- |
| `Q3S001` | 重复声明同名符号、重定义保留内置名（`pi`/`π`/`tau`/`τ`/`euler`/`ℇ`/`U`/`gphase`），或 `switch` 出现重复 `case` 常量标签 | 重命名冲突符号或去重 `case` 标签 |
| `Q3S002` | 引用未声明的标识符 | 补充声明或 `include "stdgates.inc";` |
| `Q3S003` | 作用域或语句位置非法：顶层专属声明（`include`/`gate`/`qubit`/`qreg`/`array`/`input`/`output`/`def`/`extern`/`defcalgrammar`/`cal`/`defcal`）出现在非全局作用域；`gate`/`def` 捕获非 `const` 全局变量；`gate` 体内出现非法语句或调用 `def`/`extern`；`return` 出现在子程序外或 `durationof` 内；`break`/`continue` 出现在循环外 | 将声明移至全局作用域、改用参数或 `const` 传递数据，并遵守语句上下文限制 |
| `Q3S004` | `gate` 定义直接递归调用自身 | OpenQASM 3 门定义不支持递归（经典递归请使用 `def`） |
| `Q3S005` | 带返回类型的 `def` 子程序并非在所有控制流路径上都通过 `return` 或 `end` 退出 | 为所有分支补齐 `return` 语句 |

---

## 六、类型、求值与时序语义诊断（`Q3T001`）

| 诊断码 | 触发原因 | 处理建议 |
| :---: | :--- | :--- |
| `Q3T001` | 所有类型检查、常量求值、参数个数、数组/比特形状、可变性、索引切片、时序与 `defcal` 头部语义错误，包括：不支持的位宽/精度（如 `float[16]`、`angle[64]`、`int[256]`）、不兼容的隐式/显式类型转换、除零/溢出/非有限常量/数学定义域错误、向不可变目标（`const`/`input`/`readonly`/`stretch`）赋值、测量与复合赋值混用、越界/量子或比特寄存器空切片/重复索引/零步长、门或子程序参数个数或类型不匹配、非布尔条件、非法 `for`/`switch`、负时长或在 `box` 中使用 `stretch`、`defcal` 头部非法参数或重复物理位等 | 按诊断消息与高亮位置修正类型、位宽、常量值或签名 |

---

## 七、广播与重叠诊断（`Q3B001`–`Q3B002`）

| 诊断码 | 触发原因 | 处理建议 |
| :---: | :--- | :--- |
| `Q3B001` | 门调用的多个寄存器操作数宽度不等；子程序调用传入重叠的量子参数或别名冲突的 `mutable` 数组参数；`delay` 语句重复引用同一量子位 | 统一广播寄存器宽度，并确保量子操作数与可变数组参数互不别名重叠 |
| `Q3B002` | 同一门调用的单条泳道中重复使用了同一量子比特（含经 `let` 别名映射的重叠，附首次使用、别名与底层声明次级标签） | 确保同一门应用的控制位与目标位互不重叠 |

---

## 八、IR 双向转换诊断（`Q3C001`–`Q3C002`）

| 诊断码 | 触发原因 | 处理建议 |
| :---: | :--- | :--- |
| `Q3C001` | 当前构造超出 OpenQASM 3 ↔ IR 可表示子集：如 `input`/`output`、`def`/`extern`、校准、指令、带 `runtime_checks` 的动态索引或时序约束、非 `bit` 经典存储、循环/`switch`、`delay`/`box`/门时长、存在物理位时的隐式 `barrier;`、超出反馈子集的 `if` 条件（如 `b && c` 或寄存器下标比较）、物理位编号超过 `u32::MAX`、导出时遇到 `opaque` 门或未引用物理位、目标版本非 `3.0`/`3.1` 等 | 将程序约束在可执行电路子集，或在前端直接消费 `VerifiedProgram` |
| `Q3C002` | 无法在所有控制流路径上证明初始化：下沉时量子位在使用前或退出时未 `reset`（`!assume_zeroed_qubits`）或经典位在读取前/退出时未初始化；提升时在 `LiftInput::RequireReset` 模式下无法证明量子线已 `reset` | 在首次使用前添加 `reset` / 零初始化，或按需启用 `LowerOptions::assume_zeroed_qubits` / `LiftInput::ResetToZero` / `LiftInput::HostPrepared` |

此外，`to_ir` 与 `from_ir` 在调用底层 IR 校验器失败时会透传 `IR...` 诊断码；`from_ir` 在导出自检重分析失败时会透传前端诊断并附加 `"occurred during IR export self-check analysis"` 注释。

---

## 九、资源与预算诊断（`Q3R001`–`Q3R002`）

| 诊断码 | 触发原因 | 处理建议 |
| :---: | :--- | :--- |
| `Q3R001` | 词法、解析、展开、语义分析或转换阶段超出深度、宽度、工作量、输出字节等预算，或检测到分配失败。转换中的 IR 校验还可能返回 `IR001` | 缩减输入规模，或对可信输入适当调大 `ParseOptions` / `AnalyzeOptions` / `LowerOptions` / `LiftOptions` 对应预算 |
| `Q3R002` | 单个字面量、版本号、硬件位或行内容 token 超过 `ParseOptions::max_literal_bytes`（默认 `16_384` 字节） | 缩短超长字面量或对可信输入调大 `max_literal_bytes` |

---

## 十、源码生成错误（`EmitError`）

`ProgramBuilder` 与 `emit` / `emit_program` / `emit_program_with_options` / `emit_resolved` 返回 `Err(EmitError)`（含 `span`、`path`、`message`，可通过 `is_budget_error()` 判断是否为预算错误），常见类别如下：

| 类别 | 典型 `message` 与触发原因 |
| :--- | :--- |
| **预算与分配** | `"builder node budget exceeded"`、`"output byte budget exceeded"`、`"cycle or syntax budget exceeded"`、`"block nesting depth exceeded"`，以及各类 `"... allocation failed"` |
| **构造器句柄与状态** | `"expression ID does not belong to this builder"`、`"unclosed block"`、`"non-finite float literal"`、`"unknown expression"`、`"unknown statement"` |
| **版本与展开** | `"unsupported OpenQASM version"`、`"empty expansion"`、`"inlining stdgates.inc definitions is not supported"` |
| **词法与结构合法性** | `"token too long"`、`"invalid token spelling"`、`"invalid type"` / `"invalid element type or shape"` / `"missing array element type"`、`"invalid binary operator"` / `"invalid unary operator"` / `"invalid modifier"`、`"unsafe include path"`、`"unsafe calibration grammar name"`、`"unsafe or unbalanced calibration body"`、`"pragma content cannot contain newlines"`、`"annotation content cannot contain newlines"`、`"defcal delay requires one duration argument"`、`"invalid unbraced block"`、`"recovered expression"` / `"recovered statement"` |
| **重解析自检失败** | `"output violates syntax or parser limits"`（生成文本未通过最终 `parse` 复验） |

---

## 相关文档

- 调整各阶段限制与策略：[配置项速查表](./options-reference.md)
- 渲染诊断与集成 LSP：[诊断渲染与工具链集成](./diagnostics-and-tooling.md)
- 了解 IR 转换规则：[QASM 3 与 IR 双向转换](./ir-conversion.md)
