# QasmKit 命令行指南

用 `qasmkit` 可以在终端检查 OpenQASM 2.0、3.0 和 3.1 文件，也可以在 CI 中读取诊断、统计信息和采样结果。先用 `check` 确认前端能处理输入，再用需要的命令转换源码或操作电路。

## 通过 npx 运行

使用 Node.js 18 或更新版本，无需单独安装即可运行稳定版：

```sh
npx --yes @qasmkit/cli --help
```

预发布版本使用 `npx --yes @qasmkit/cli@next --help`。也可以在项目中运行 `npm install --save-dev @qasmkit/cli`，再通过 `npx qasmkit --version` 调用。安装时必须保留可选依赖，主包借此选择本机的原生二进制。

该方式支持 macOS ARM64/x64、Linux ARM64/x64（glibc 2.35+，如 Ubuntu 22.04+ / Debian 12+）和 Windows x64。旧版 glibc、musl Linux 或其他平台可从源码安装。

## 从源码安装

使用 Rust 1.91 或更新版本，在仓库根目录运行以下命令。安装后确保 Cargo 的二进制目录在 `PATH` 中。

```sh
cargo install --locked --path crates/cli
qasmkit --version
qasmkit --help
qasmkit sample --help
```

也可以在仓库中直接运行 `cargo run --locked -p qasmkit-cli -- --help`，或者把 `--help` 换成要执行的子命令和参数。

## 用 Bell 电路试跑六个命令

在空目录中将以下内容保存为 `bell.qasm`。标准门库已内嵌。

<!-- verify-cli: bell.qasm -->

```qasm
OPENQASM 2.0;
include "qelib1.inc";
qreg q[2];
creg c[2];
h q[0];
cx q[0],q[1];
measure q -> c;
```

```sh
qasmkit check --strict bell.qasm
qasmkit stats bell.qasm
qasmkit sample bell.qasm --shots 4096 --seed 42
qasmkit normalize bell.qasm -o canonical.qasm
qasmkit expand bell.qasm | qasmkit check --strict -
qasmkit decompose bell.qasm --basis u,cx -o basis.qasm
qasmkit stats basis.qasm --format json
qasmkit decompose bell.qasm --target qasm3 | qasmkit check --strict -
```

检查成功且无警告时终端保持安静。原电路有两个量子位、两个经典位、一个单比特门、一个双比特门和两次测量，逻辑深度为 3。采样结果只会出现 `00` 和 `11`，次数之和为 4096。使用管道时，在支持的 shell 中启用 `set -o pipefail` 可检测上游失败。

## 在 OpenQASM 3 中用测量结果控制后续门

将下面的程序保存为 `feedback.qasm`。第一条 `reset` 给出了转换所需的初始状态。首次测量得到 `1` 时，条件门把量子位翻回 `0`，所以最终只会读到 `0`。

<!-- verify-cli: feedback.qasm -->

```qasm
OPENQASM 3.1;
include "stdgates.inc";
qubit q;
reset q;
h q;
bit c = measure q;
if (c == 1) { x q; }
c = measure q;
```

```sh
qasmkit check --strict feedback.qasm
qasmkit stats --format json feedback.qasm
qasmkit sample feedback.qasm --shots 32 --seed 42
```

这段程序的统计类别是 `dynamic_feedback`。如果删掉开头的 `reset`，`check` 仍可通过，`stats` 和 `sample` 会在转 IR 时报告 `Q3C002`。循环、时序、校准等超出电路子集的构造会由转换阶段报告 `Q3C001`。支持的反馈条件和初始化规则见 [QASM 3 与 IR 双向转换](qasm3/ir-conversion.md)。

## 输入和输出

- 每条命令接受一个 UTF-8 普通文件路径或 `-`（标准输入）。只有 `check` 接受多个输入，按给定顺序独立检查，最多使用一次 `-`。用 `--` 结束选项解析。
- 默认 `--lang auto` 根据文件头选择前端，缺少版本头时按 QASM 2 处理。输入是无版本头的 QASM 3 时，使用 `--lang qasm3`。文件扩展名不参与方言选择。
- QASM 2 的 `--relaxed`（默认）和 `--strict` 使用不同的解析与语义预设。QASM 3 的 `--strict` 要求根文件有版本头。用 `--lang qasm3` 处理无头文本时，默认按 3.0 解析。参阅 [QASM 2 兼容性](qasm2/compatibility.md)和 [QASM 3 配置参考](qasm3/options-reference.md)。
- 做完整分析时，两种方言均优先使用各自的内嵌标准库。QASM 2 可用 `--qelib1 spec`（默认）、`--qelib1 qiskit` 或 `--qelib1 none` 选择论文版、传统扩展版或仅查磁盘。QASM 3 使用内嵌的 `stdgates.inc`。
- 磁盘 include 只接受相对路径。先查发起引用的文件所在目录，再按顺序查找可重复的 `-I DIR`（`--include-dir DIR`）。相对目录基于工作目录。标准输入没有默认搜索目录，可使用 `qasmkit check -I . - < bell.qasm`。规范化后的目标须在根文件目录或显式搜索目录内，包括符号链接指向的目标。目录限制不能替代操作系统沙箱。
- 结果默认写到 stdout，文本诊断写到 stderr。`--color auto|always|never` 控制诊断颜色。`--quiet` 隐藏汇总和辅助提示，保留诊断和命令结果。
- 除 `check` 外，可用 `-o PATH`（`--output PATH`）新建结果文件，`-o -` 指向 stdout。仅对文件输出可指定 `-f`（`--force`）替换已有普通文件。不可原地修改根输入，也不能覆盖符号链接。即使指定了 `-o`，`stats` 和 `sample` 的 JSON 失败报告仍写到 stdout，保留原文件。
- `check`、`stats`、`sample` 支持 `--format text`（默认）和 `--format json`。三个源码命令只输出 QASM，重新生成后可能丢失原排版与注释。

**文件访问边界**　Unix 上，CLI 通过目录文件描述符访问文件，输出创建、替换和清理都相对于已打开的父目录执行。覆盖时临时文件初始权限至多为 `0600`，提交前复制目标的普通读写执行位，不复制 setuid、setgid、ACL 或扩展属性。替换前会复核文件身份，但检查与重命名之间仍有时间窗口。请使用可信的输出目录，避免其他进程并发改动目录项。非 Unix 平台没有同等的描述符保障。

## 选择命令

| 命令 | 行为与选项 |
|---|---|
| `check` | 解析根文件和 include 并进行语义检查。`--deny-warnings` 使警告也导致失败，保留警告级别。 |
| `stats` | 将验证后的程序转为 IR，默认按调用计数（`calls`）。`--inline` 展开复合门并保留标准门与 opaque 门。`--basis u,cx` 分解为 U、CX 和全局相位，拒绝残留 opaque 调用。两种选项互斥。 |
| `sample` | 在 CPU 上进行理想采样，返回经典位串计数和执行信息。 |
| `normalize` | 只解析根文件，保留 include 指令和原相对路径。成功不保证语义有效。移动输出文件后需确保引用仍可解析。 |
| `expand` | 分析完整程序并展开自定义包含文件。QASM 3 保留内嵌标准库的 `include "stdgates.inc";`。处理 QASM 2 宽松语法中的空 `barrier;` 时，由此命令解析作用目标。 |
| `decompose` | 默认 `--inline-only`，保留标准门和 opaque 门，再按目标方言的规则导出。`--basis u,cx` 限定目标基集并拒绝残留 opaque 调用。`--target auto\|qasm2\|qasm3` 选择输出方言，默认跟随输入。 |

`check` 和 `expand` 使用前端分析结果，`normalize` 只需要根文件的 AST。`stats`、`sample` 和 `decompose` 还要转换为 IR，随后分别满足统计、采样后端或目标方言的要求。

`stats` 统计广播展开后的可达操作。无控 `gphase` 计入门计数和操作总数，不计入单、双或多量子位门数。动态深度显示为 `dynamic`。逻辑深度不代表硬件耗时。

用 `decompose bell.qasm --target qasm3` 转换到 OpenQASM 3.0 时，CLI 生成显式复位以维持 QASM 2 的初始状态约定。QASM 3 输入导回 QASM 3 时保留 3.0 或 3.1 版本。目标为 QASM 2 时，无法表示的残余全局相位默认导致失败。若能接受相位损失，可指定 `--allow-phase-loss`。每项被丢弃的无控全局相位都会产生 `LQ2W001`，`--quiet` 也会保留这类警告。给门体加控制时，相位损失可能改变相对相位。见 [QASM 2 转换指南](qasm2/ir-conversion.md)。

### 采样和复现

`-s N` 或 `--shots N` 默认 1024，允许 1 至 1,000,000。`--seed N` 接受十进制无符号 64 位整数，默认 0。`--method statevector` 为默认后端，支持静态采样及动态轨迹。`--method stabilizer` 适用于受支持的 Clifford 电路，遇到不支持的门会报错。CLI 使用单线程和双精度配置，只返回汇总计数。

经典寄存器按声明顺序从低位向高位排列，位串左侧为最高位，保留前导零。未写入的位为 0，重复写入以最后一次为准。CLI 不添加测量。缺少测量时文本模式会给出提示，无经典位时计数键为 `""`。

CLI 启用活跃量子位压缩，并为静态态向量采样启用独立连通分量拆分。动态轨迹和稳定子后端不拆分。实际最大局部执行宽度 `execution_width` 可能小于声明宽度 `num_qubits`。拆分会改变随机流。复现实验时固定版本、电路、后端、shots 和种子，并核对算法和随机流版本。不同采样策略间应比较分布。详见[仿真指南](sim.md)。

## JSON v1 协议

`--format json` 输出单个 UTF-8 对象，末尾有换行。以下为 `qasmkit check --format json bell.qasm` 的结果。

```json
{"schema_version":1,"command":"check","ok":true,"results":[{"input":"bell.qasm","ok":true,"diagnostics":[],"data":null}]}
```

`schema_version` 为整数 1。`command` 为命令名。数组 `results` 按输入顺序排列，单文件也使用数组。每项包含输入显示名 `input`（标准输入为 `<stdin>`）、布尔值 `ok`、诊断数组 `diagnostics` 和 `data`。所有输入均成功时顶层 `ok` 才为真。`check` 和所有失败项的 `data` 均为 `null`。读取时忽略未知字段，不依赖对象键顺序。

诊断项包含 `severity`、`code`（可为 `null`）、`message`、`labels` 和 `notes`。每个标签包含 `file`、`style`（`primary` 或 `secondary`）、`message`（可为 `null`）、`start_byte`、`end_byte`、`line`、`column`。字节范围为从 0 开始的文件内 UTF-8 半开区间。起始行、列从 1 开始，列按 Unicode 标量计数。没有有效位置时可无标签。

| 成功项 | `data` 字段 |
|---|---|
| `stats` 模式 | `mode` 为 `calls`、`inline` 或 `u_cx`。`profile` 为 `pure_unitary`、`static`、`dynamic_feedback` 或 `full_hybrid`。 |
| `stats` 计数 | `num_qubits`、`num_clbits`、`num_qregs`、`num_vars`、`total_ops`、`single_qubit_gates`、`two_qubit_gates`、`multi_qubit_gates`、`measure_count`、`reset_count`、`barrier_count`、`control_flow_ops` 均为整数。 |
| `stats` 门与深度 | `gate_counts` 按 `(kind, name)` 排序，每项包含 `kind`（`composite`、`opaque`、`standard`）、`name` 和整数 `count`。`depth` 形如 `{"kind":"exact","value":3}` 或 `{"kind":"dynamic","value":null}`。 |
| `sample` 执行信息 | `shots`、`threads`、`num_qubits`、`execution_width`、`evolutions` 为整数。`seed` 使用十进制字符串以保留完整精度。`method`、`algorithm`、`rng`、`precision` 为字符串。 |
| `sample` 布局与结果 | `layout` 按声明顺序列出寄存器名 `name`、低位偏移 `offset` 和宽度 `width`。`counts` 将位串映射到整数次数，如 `{"00":2,"11":2}`。 |

已编码的诊断不会重复打印到 stderr。参数错误、结果编码超限或写入失败时，可能没有完整的 JSON。脚本应同时检查进程状态和输出内容。

## 退出码与预算

| 退出码 | 含义 | 示例 |
|---|---|---|
| 0 | 成功 | 检查通过、生成成功、帮助、版本 |
| 1 | 输入内容或处理失败 | 无效 UTF-8、语法或语义错误、QASM 3 字面量超限（`Q3R002`）、include 解析失败、相位无法表示、后端不支持 |
| 2 | 参数错误 | 缺少输入、选项冲突、`--shots 0`、数字超出 u64 |
| 3 | 主机 I/O 失败 | 根文件不存在、输出文件已存在、管道写入失败 |
| 4 | 可识别的资源或分配限制 | 输入过大、展开超限、`--shots 1000001` |

多文件 `check` 在单项失败后继续处理，按 4、3、1、0 的优先级汇总。输出写入失败返回 3。

- 每个根输入最多 64 MiB。磁盘包含文件累计另限 64 MiB，计入解码或读取中途失败时已读的字节。QASM 2 的包含深度上限为 64，QASM 3 为 32。两套前端还分别限制展开规模，QASM 3 也保留单文件 token 等预算。
- IR 转换和内联的指令上限各为 100 万条。采样还受[仿真预算](sim.md)约束。
- CLI 的结果输出上限为 64 MiB。`normalize` 和 `expand` 输出 QASM 3 时，还须满足生成器用于重解析校验的 4 MiB 上限。相关字段见 [QASM 3 配置参考](qasm3/options-reference.md#4-emitoptions)。
