# 诊断码与错误速查表

OpenQASM 2 词法、语法、展开与语义诊断码导出在 `qasmkit::qasm2::diagnostic` 中，遵循 `Q2<阶段><三位编号>` 的稳定命名规则：

- **`Q2L`**（Lexing）：词法阶段
- **`Q2P`**（Parsing）：语法阶段
- **`Q2I`**（Include）：展开阶段
- **`Q2S`**（Semantic）：语义阶段

---

## 一、词法诊断（`Q2L001`–`Q2L010`）

| 诊断码 | 触发原因 | 相关开关 / 处理建议 |
| :---: | :--- | :--- |
| `Q2L001` | 标识符以非法的 ASCII 大写字母或 `_` 开头（OpenQASM 2 要求 `[a-z][A-Za-z0-9_]*`） | 改用小写字母开头的标识符（注意内置门仅 `U`、`CX` 大写） |
| `Q2L002` | 整数字面量含非法前导零（如 `01`、`00`） | 去掉前导零，写为 `1` 或 `0` |
| `Q2L003` | 科学计数法缺少小数点（如 `1e-5`） | 补写小数点 `1.0e-5`，或在 `ParseOptions` 开启 `allow_exponent_without_decimal` |
| `Q2L004` | 浮点字面量指数部分缺少数字（如 `1.0e`、`1.0e+`） | 补全指数数字（如 `1.0e0`） |
| `Q2L005` | 使用了单引号字符串字面量（如 `'qelib1.inc'`） | 改为双引号 `"qelib1.inc"`，或开启 `allow_single_quoted_include` |
| `Q2L006` | 字符串字面量未闭合（到达换行或 EOF） | 补齐闭合引号并确保路径不跨行 |
| `Q2L007` | 出现 OpenQASM 2 不支持的块注释 `/* ... */` | 改用行注释 `// ...` |
| `Q2L008` | 无法识别的字符（含 BOM `\u{FEFF}`、NBSP `\u{00A0}`、非 ASCII 符号）或 OpenQASM 3 数字写法（如 `0x10`、`1_000`） | 删除非法字符或改写为 OpenQASM 2 十进制字面量 |
| `Q2L009` | 单个源码文件大小超过 `u32::MAX` 字节 | 拆分超大文件 |
| `Q2L010` | 扫描下一个 token 时 `ParseOptions::max_tokens` 已耗尽，当前文件未进入语法分析 | 检查报错位置及此前扫描的文件和注释，按需调整[扫描预算](./options-reference.md#1-parseoptions) |

---

## 二、语法诊断（`Q2P001`–`Q2P015`）

| 诊断码 | 触发原因 | 相关开关 / 处理建议 |
| :---: | :--- | :--- |
| `Q2P001` | 主程序缺少首行 `OPENQASM 2.0;` 版本头 | 在文件开头补充 `OPENQASM 2.0;`，或开启 `allow_missing_version` |
| `Q2P002` | 版本号为整数形式 `OPENQASM 2;` | 改为 `OPENQASM 2.0;`，或开启 `allow_integer_version` |
| `Q2P003` | 不支持或格式非法的版本号（如 `OPENQASM 3.0;`、`2.0e0`、`2.`、`.0`、`02.0` 或整数溢出） | 改为 `OPENQASM 2.0;`（OpenQASM 3 将由 `qasmkit::qasm3` 处理） |
| `Q2P004` | 版本头重复出现、未位于主程序首条语句，或出现在被 `include` 的文件中 | 仅在主程序第一条语句保留唯一的 `OPENQASM 2.0;` |
| `Q2P005` | 主程序不含任何语句 | 添加语句，或开启 `allow_empty_program` |
| `Q2P006` | 顶层出现多余的空语句 `;` | 删除多余 `;`，或开启 `allow_empty_statements` |
| `Q2P007` | 参数、实参或量子比特列表末尾出现尾随逗号 | 去掉多余逗号，或开启 `allow_trailing_commas` |
| `Q2P008` | 出现不带参数的 `barrier;`（顶层或门体内） | 显式写出目标寄存器，或开启 `allow_empty_barrier` |
| `Q2P009` | 通用语法不匹配（意外 token、缺失分隔符/括号/分号，或给 `CX` 写了参数列表） | 按诊断标注位置修复语法 |
| `Q2P010` | `gate` 体内出现了带下标的量子比特操作数（如 `q[0]`） | `gate` 体内只能使用裸量子形参名 |
| `Q2P011` | `gate` 体内出现了非法语句（`measure`、`reset`、`if` 或声明语句） | 将经典测量、条件或声明移至顶层 |
| `Q2P012` | 非法的 `if` 条件（如下标寄存器、缺少 `==` 或整数）或非法的 `if` 语句体（仅允许单条 `qop`，不可嵌套 `if` 或接 `barrier` / 声明） | 按 `if (creg == uint) qop` 语法改写 |
| `Q2P013` | 幂运算写成了 `**`（OpenQASM 3 / Python 风格） | OpenQASM 2 中幂运算符为 `^` |
| `Q2P014` | 单个表达式超过 `max_expr_depth` 或 `max_expr_nodes` 预算 | 简化表达式，或对可信输入适当调大 `ParseOptions` 预算 |
| `Q2P015` | 表达式中出现前缀一元加号 `+expr` | 去掉 `+`，或开启 `allow_unary_plus` |

---

## 三、Include 展开诊断（`Q2I001`–`Q2I005`）

| 诊断码 | 触发原因 | 相关开关 / 处理建议 |
| :---: | :--- | :--- |
| `Q2I001` | `IncludeResolver` 解析失败（文件不存在、权限拒绝、I/O 错误），或路径为空串 / 含 NUL (`\0`) 字节 | 检查路径、注册对应文件到 `IncludeResolver`，或检查 `Qelib1` 配置 |
| `Q2I002` | 检测到循环 `include`（按 `ResolvedInclude.id` 判定活跃展开栈） | 打破循环依赖；配合 `MemoryIncludeResolver` 时传入规范化根名 |
| `Q2I003` | `include` 嵌套深度超过 `ExpandOptions::max_depth` | 降低嵌套深度或调大 `max_depth` |
| `Q2I004` | 超出 `max_included_files`、`max_include_directives`、`max_resolved_bytes` 或 `max_expanded_statements` 预算 | 排查重复引入和文件大小，去重后仍计指令与解析字节 |
| `Q2I005` | 相同规范 ID 对应的文件内容或来源不一致 | 为不同资源分配不同 ID，确保同一 ID 的内容和来源稳定 |

---

## 四、语义诊断（`Q2S001`–`Q2S021`）

| 诊断码 | 触发原因 | 相关开关 / 处理建议 |
| :---: | :--- | :--- |
| `Q2S001` | `SemanticOptions::custom_gates` 中存在非法门名、重复门名或 `num_qubits == 0` 的签名 | 修正外部传入的 `CustomGateSig` 列表 |
| `Q2S002` | 全局命名空间重复声明同名符号（`qreg` / `creg` / `gate` / `opaque` 共用全局命名空间） | 重命名冲突符号；若是多文件重复 `include "qelib1.inc";`，可开启 `deduplicate_includes` |
| `Q2S003` | 引用未声明的寄存器、门或门形参 | 补充声明或引入对应头文件（如 `swap` 等扩展门需开启 `Qelib1::QiskitLegacy`） |
| `Q2S004` | 符号类别不匹配（例如把 `creg` 当作量子操作数，或把 `qreg` 当作门调用） | 检查操作数与调用位置 |
| `Q2S005` | 寄存器声明宽度溢出 `usize` | 缩小寄存器宽度 |
| `Q2S006` | 声明了零长度寄存器（`qreg q[0];` / `creg c[0];`） | 使用正整数宽度，或在 `SemanticOptions` 开启 `allow_zero_length_register` |
| `Q2S007` | 寄存器下标越界（`index >= size`）或下标溢出 `usize` | 确保下标在 `0..size` 范围内 |
| `Q2S008` | `gate` / `opaque` 头部中出现重复的形参名（经典形参与量子形参共用局部命名空间） | 为形参使用互不相同的名字 |
| `Q2S009` | 门形参名遮蔽了先前已声明的全局门名 | 仅当 `allow_gate_param_shadowing == false` 时触发，可改名避免歧义 |
| `Q2S010` | `gate` 体内递归调用自身 | OpenQASM 2 不支持递归门定义 |
| `Q2S011` | 门调用（含内置 `U`）的经典角度参数数量与声明不匹配 | 核对参数个数（`U` 固定为 3 个参数） |
| `Q2S012` | 门调用的量子操作数数量与声明不匹配 | 核对量子比特参数个数 |
| `Q2S013` | 广播调用中多个整寄存器操作数的长度不一致 | 保证参与同一条广播调用的所有量子寄存器长度相同 |
| `Q2S014` | 单次门调用（含 `CX`）中出现重复或重叠的量子比特（如 `CX q[0], q[0];` 或 `cx q, q[0];`） | 确保目标量子比特互不重叠 |
| `Q2S015` | `measure` 两侧操作数形状不兼容（单比特配整寄存器）或寄存器长度不等 | 保持单比特配单比特，或等长量子/经典寄存器配对 |
| `Q2S016` | `barrier` 中出现重复或重叠的量子比特 | 去重，或通过 `SemanticOptions::duplicate_barrier_qubit` 调整策略 |
| `Q2S017` | 顶层常量角度表达式中引用了标识符（仅允许字面量与 `pi`） | 顶层角度必须是常量表达式 |
| `Q2S018` | `if (c == n)` 中的常量 `n >= 2^len(c)`（条件永远不可能为真） | 核对常量值与经典寄存器宽度，或通过 `impossible_if_condition` 调整策略 |
| `Q2S019` | 顶层常量角度表达式求值出现 `NaN` 或 `±inf`（如 `1/0`、`ln(-1)`、`sqrt(-1)`） | 修正数学表达式，或通过 `non_finite_expr` 调整策略 |
| `Q2S020` | 直接调用 `analyze_program` 时遇到了尚未展开的 `include` 语句 | 先调用 `expand()` 展开，或直接使用一站式 `analyze` / `analyze_with_options` |
| `Q2S021` | 条件常量位宽检查耗尽累计工作预算 | 检查报错位置的字面量及之前的宽条件，按需调整 `max_condition_bit_work` |

---

## 五、源码生成错误（`EmitError`）

`emit` / `emit_program` / `emit_resolved` 在无法生成合法严格 OpenQASM 2.0 时返回 `Err(EmitError)`。调用 `err.span()` 可取回关联的 `Option<Span>`（`InvalidIndent` 与 `OutputTooLarge` 返回 `None`）。

| `EmitError` 变体 | 含义 |
| :--- | :--- |
| `ContainsErrorNode` | AST 含错误恢复占位节点（或内部无效句柄） |
| `EmptyProgram` | 去除空语句后没有任何可输出的 OpenQASM 2.0 语句 |
| `EmptyBarrier` | `emit_program` 遇到了未展开的无参 `barrier;`（严格 2.0 语法要求至少一个目标） |
| `EmptyArgumentList` | 门/opaque 声明、门调用或 `U` 操作缺少必需参数或量子操作数 |
| `InvalidIdentifier` | 合成 AST 中的标识符不符合 `[a-z][A-Za-z0-9_]*` 或使用了保留关键字 |
| `InvalidIntLiteral` | 合成 AST 中的整数字面量不符合 `0 \| [1-9][0-9]*` |
| `InvalidRealLiteral` | 合成 AST 中的实数字面量格式非法 |
| `InvalidIncludePath` | `include` 路径包含 `"`、`\r` 或 `\n`，无法写入无转义双引号字面量 |
| `InvalidGateOperand` | `gate` 体内包含带下标的量子比特操作数 |
| `InvalidVersion` | 显式 `VersionHeader` 不受支持、格式非法，或 `raw` 与 `version` 字段不一致 |
| `InvalidIndent` | `EmitOptions::indent` 包含 ASCII 空格和 `\t` 之外的字符 |
| `OutputTooLarge` | 输出大小超过 `EmitOptions::max_output_bytes` 或触发内存预留失败 |
| `UnemittableCustomBuiltin` | `emit_resolved` 在 `CustomBuiltinEmit::Reject` 模式下遇到了自定义内建门引用 |

---

## 六、IR 转换错误与相位警告

`to_ir` 返回 `ToIrError`，`from_ir` 返回 `FromIrError`；两者通过 `to_diagnostics()` 生成诊断。这些转换码不属于 `qasm2::diagnostic` 中的 `Q2...` 常量。

| 诊断码 | 对应错误 | 含义 |
| :--- | :--- | :--- |
| `LQ2001` | `ToIrError::ResourceLimit` | 转换或输出 IR 的某项预算耗尽，`ConversionLimitKind` 指明类别 |
| `LQ2002` | `ToIrError::NonFiniteConstant` | 默认有限性策略拒绝非有限顶层角度 |
| `LQ2003` | `ToIrError::AllocationFailed` | 转换工作区或输出的可失败分配失败 |
| `LQ2004` | `ToIrError::RepresentationOverflow` | 宽度、位池或句柄超出 IR 的 `u32` 表示范围 |
| `LQ2005` | `ToIrError::InternalInvariant` | 已验证输入或内部映射违反转换不变量 |
| 透传 `IR...` | `ToIrError::Verification` | 原样返回 IR 校验错误，不另配 `LQ2` 错误码 |
| `LQ2101` | `FromIrError::UnsupportedFeature` | IR 特性无法无损表示为 QASM 2，见 `feature` |
| `LQ2102` | `FromIrError::UnrepresentableGlobalPhase` | 同作用域仍有不可表示的全局相位 |
| `LQ2103` | `FromIrError::UncoveredQubit` | 被引用逻辑位未被任何已声明 `QubitReg` 覆盖 |
| `LQ2104` | `FromIrError::InvalidIdentifier` | 名称不满足 QASM 2 标识符规则 |
| `LQ2105` | `FromIrError::NameConflict` | 寄存器、用户门或标准门规范名在全局命名空间冲突 |
| `LQ2106` | `FromIrError::UnsupportedMultiOpIf` | 多操作条件写回条件寄存器，且无法精确回折为整寄存器测量 |
| `LQ2107` | `FromIrError::NonFiniteConstant` | 非有限值或非法整数运算无法输出 |
| `LQ2108` | `FromIrError::ResourceLimit` | 输出语句、工作或屏障预算耗尽 |
| `LQ2109` | `FromIrError::AllocationFailed` | 导出工作区或 AST 的可失败分配失败 |
| `LQ2110` | `FromIrError::InternalInvariant` | 已验证 IR 违反导出器依赖的内部不变量 |
| `LQ2W001` | `FromIrOutput::phase_loss_diagnostics()` | 显式 `drop_uncontrolled_gphase` 模式记录的相位损失警告 |

详细触发条件和处理建议见 [QASM 2 与 IR 双向转换](./ir-conversion.md#9-转换错误与相位警告)。

---

## 相关文档

- 调整各阶段开关与策略：[配置项速查表](./options-reference.md)
- 美化输出与集成 IDE：[诊断渲染与工具链集成](./diagnostics-and-tooling.md)
