# qasmkit-cli

`qasmkit-cli` 构建 `qasmkit` 命令行工具，用于在终端或 CI 中检查 OpenQASM 2.0 / 3.0 / 3.1 源码、查看电路统计、运行采样，以及进行规范化、展开、门分解和方言转换。

## 安装

### 通过 Cargo 安装

```sh
# 源码编译安装
cargo install qasmkit-cli

# 或使用 cargo-binstall 直接下载预编译二进制
cargo binstall qasmkit-cli
```

### 通过 Node.js / npx 运行

需要 Node.js 18 或更新版本：

```sh
npx --yes @qasmkit/cli --help
# 预发布版本
npx --yes @qasmkit/cli@next --help
```

## 常用子命令

| 命令 | 用途 |
| :--- | :--- |
| `qasmkit check` | 解析根文件与 `include` 并做语义检查，支持 `--strict`、`--deny-warnings`、`--format json` |
| `qasmkit stats` | 统计量子位、经典位、门分布与逻辑深度，支持 `--inline` 与 `--basis u,cx` |
| `qasmkit sample` | 在 CPU 上运行理想采样，支持 `--shots`、`--seed`、`--method statevector\|stabilizer` |
| `qasmkit normalize` | 规范化根文件源码并保留 `include` 指令 |
| `qasmkit expand` | 展开自定义 `include` 文件并输出完整源码 |
| `qasmkit decompose` | 内联或分解到目标基集（`--basis u,cx`），并支持 `--target qasm2\|qasm3` 方言转换 |

## 基础用法

```sh
# 1. 严格模式检查 OpenQASM 文件（支持从标准输入 `-` 读取）
qasmkit check --strict bell.qasm

# 2. 查看电路统计（支持 JSON 输出便于 CI 集成）
qasmkit stats bell.qasm --format json

# 3. 固定种子运行采样
qasmkit sample bell.qasm --shots 4096 --seed 42

# 4. 分解为 {U, CX} 基集并输出到文件
qasmkit decompose bell.qasm --basis u,cx -o basis.qasm

# 5. 将 OpenQASM 2 转换为 OpenQASM 3 并通过管道校验
qasmkit decompose bell.qasm --target qasm3 | qasmkit check --strict -
```

自定义本地 `include` 目录可通过 `-I DIR`（`--include-dir DIR`）多次传入；标准库 `qelib1.inc` 与 `stdgates.inc` 已内嵌。

## 文档

- [命令行指南](https://github.com/jianjian01/QasmKit/blob/main/docs/cli.md)
- [QasmKit 文档索引](https://github.com/jianjian01/QasmKit/blob/main/docs/README.md)

## 许可证

Apache-2.0，详见 [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE)。

---

# qasmkit-cli (English)

`qasmkit-cli` builds the `qasmkit` command-line tool for checking OpenQASM 2.0 / 3.0 / 3.1 source files in terminals or CI, inspecting circuit statistics, running ideal sampling, and performing normalization, include expansion, basis decomposition, and dialect conversion.

## Installation

### Via Cargo

```sh
# Build and install from source
cargo install qasmkit-cli

# Or install a prebuilt binary via cargo-binstall
cargo binstall qasmkit-cli
```

### Via Node.js / npx

Requires Node.js 18 or newer:

```sh
npx --yes @qasmkit/cli --help
# Pre-release
npx --yes @qasmkit/cli@next --help
```

## Subcommands

| Command | Description |
| :--- | :--- |
| `qasmkit check` | Parse root files and includes with semantic checking (`--strict`, `--deny-warnings`, `--format json`) |
| `qasmkit stats` | Report qubit/clbit counts, gate counts, and logical depth (`--inline`, `--basis u,cx`) |
| `qasmkit sample` | Run ideal CPU sampling (`--shots`, `--seed`, `--method statevector\|stabilizer`) |
| `qasmkit normalize` | Canonicalize root source while preserving `include` directives |
| `qasmkit expand` | Expand custom `include` files into a self-contained source file |
| `qasmkit decompose` | Inline or decompose into a target basis (`--basis u,cx`) and convert dialects (`--target qasm2\|qasm3`) |

## Basic Usage

```sh
# 1. Check an OpenQASM file in strict mode (use `-` for stdin)
qasmkit check --strict bell.qasm

# 2. Print circuit statistics as JSON for CI pipelines
qasmkit stats bell.qasm --format json

# 3. Run reproducible sampling with a fixed seed
qasmkit sample bell.qasm --shots 4096 --seed 42

# 4. Decompose into the {U, CX} basis and write to a file
qasmkit decompose bell.qasm --basis u,cx -o basis.qasm

# 5. Convert OpenQASM 2 to OpenQASM 3 and verify via pipe
qasmkit decompose bell.qasm --target qasm3 | qasmkit check --strict -
```

Pass repeatable `-I DIR` (`--include-dir DIR`) flags for local include search paths; `qelib1.inc` and `stdgates.inc` are embedded.

## Documentation

- [CLI Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/cli.md)
- [QasmKit Documentation Index](https://github.com/jianjian01/QasmKit/blob/main/docs/README.md)

## License

Apache-2.0. See [LICENSE](https://github.com/jianjian01/QasmKit/blob/main/LICENSE).
