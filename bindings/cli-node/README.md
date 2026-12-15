# @qasmkit/cli

通过 Node.js 运行 QasmKit 的 OpenQASM 2.0 / 3.0 / 3.1 原生命令行工具（`qasmkit`），无需安装 Rust 工具链。

## 安装与运行

无需全局安装，直接通过 `npx` 运行（需要 Node.js 18+）：

```sh
npx --yes @qasmkit/cli --help
# 预发布版本
npx --yes @qasmkit/cli@next --help
```

或在项目中安装为开发依赖：

```sh
npm install --save-dev @qasmkit/cli
npx qasmkit --version
```

## 常用示例

```sh
# 严格模式校验 OpenQASM 文件
npx qasmkit check --strict bell.qasm

# 输出 JSON 格式电路统计
npx qasmkit stats bell.qasm --format json

# 固定种子采样
npx qasmkit sample bell.qasm --shots 4096 --seed 42

# 转换为 OpenQASM 3
npx qasmkit decompose bell.qasm --target qasm3 -o bell_v3.qasm
```

## 平台支持

本包通过 `optionalDependencies` 自动选择对应平台的预编译原生二进制，安装时请保持可选依赖启用。当前支持 macOS ARM64/x64、Linux ARM64/x64（glibc 2.35+，如 Ubuntu 22.04+ / Debian 12+）和 Windows x64；旧版 glibc、musl Linux 或其他平台请通过 `cargo install qasmkit-cli` 安装。

完整子命令与参数说明见 [命令行指南](https://github.com/jianjian01/QasmKit/blob/main/docs/cli.md)。

---

# @qasmkit/cli (English)

Run QasmKit's native OpenQASM 2.0 / 3.0 / 3.1 command-line tool (`qasmkit`) with Node.js, without installing a Rust toolchain.

## Installation & Running

Run directly with `npx` (requires Node.js 18+):

```sh
npx --yes @qasmkit/cli --help
# Pre-release
npx --yes @qasmkit/cli@next --help
```

Or install it as a dev dependency in a project:

```sh
npm install --save-dev @qasmkit/cli
npx qasmkit --version
```

## Basic Usage

```sh
# Check an OpenQASM file in strict mode
npx qasmkit check --strict bell.qasm

# Print circuit statistics as JSON
npx qasmkit stats bell.qasm --format json

# Run reproducible sampling with a fixed seed
npx qasmkit sample bell.qasm --shots 4096 --seed 42

# Convert to OpenQASM 3
npx qasmkit decompose bell.qasm --target qasm3 -o bell_v3.qasm
```

## Platform Support

This package selects a prebuilt native binary through `optionalDependencies`. Keep optional dependencies enabled when installing. Supported targets are macOS ARM64/x64, Linux ARM64/x64 (glibc 2.35+, e.g. Ubuntu 22.04+ / Debian 12+), and Windows x64. For older glibc, musl Linux, or other targets, install `qasmkit-cli` with Cargo.

See the [CLI Guide](https://github.com/jianjian01/QasmKit/blob/main/docs/cli.md) for all subcommands and options.
