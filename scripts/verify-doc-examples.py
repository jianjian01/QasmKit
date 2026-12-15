"""Run Rust doctests and marked CLI examples from the repository's Markdown."""

import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile


def build():
    result = subprocess.run(
        ["cargo", "build", "--locked", "-p", "qasmkit", "-p", "qasmkit-sim",
         "-p", "qasmkit-cli", "--message-format=json"],
        stdout=subprocess.PIPE, text=True,
    )
    libraries = {}
    cli = None
    for line in result.stdout.splitlines():
        event = json.loads(line)
        if event["reason"] == "compiler-message":
            print(event["message"]["rendered"], file=sys.stderr)
        if event["reason"] != "compiler-artifact":
            continue
        name = event["target"]["name"]
        if name == "qasmkit" and event["executable"]:
            cli = Path(event["executable"])
        if name == "qasmkit" or name.startswith("qasmkit_"):
            for filename in event["filenames"]:
                if filename.endswith(".rlib"):
                    libraries[name] = filename
    result.check_returncode()
    if not cli or not cli.is_file() or not {"qasmkit", "qasmkit_sim"} <= libraries.keys():
        sys.exit("Cargo did not build the expected qasmkit binary and libraries")

    rustdoc = ["rustdoc", "--test", "--edition", "2024", "-L", f"dependency={cli.parent / 'deps'}"]
    for name, filename in libraries.items():
        rustdoc.extend(["--extern", f"{name}={filename}"])
    return rustdoc, cli


def code_block(path, text, offset, language):
    opening = re.compile(rf"\s*```{language}\n").match(text, offset)
    closing = opening and re.compile(r"^```[ \t]*$", re.M).search(text, opening.end())
    if not closing or not text[opening.end():closing.start()].strip():
        line = text.count("\n", 0, offset) + 1
        sys.exit(f"{path}:{line}: expected a nonempty {language} code block")
    return text[opening.end():closing.start()], closing.end()


def verify_cli(path, text, cli):
    required = {"bell.qasm", "feedback.qasm"}
    for marker in re.finditer(r"^<!-- verify-cli: ([\w-]+\.qasm) -->$", text, re.M):
        name = marker[1]
        required.discard(name)
        qasm, offset = code_block(path, text, marker.end(), "qasm")
        commands, end = code_block(path, text, offset, "sh")
        start = text.count("\n", 0, end) - commands.count("\n") + 1
        print(f"{path}:{start}: running CLI example for {name}", flush=True)
        with tempfile.TemporaryDirectory() as work:
            (Path(work) / name).write_text(qasm, encoding="utf-8")
            # Match Markdown line numbers in Bash diagnostics and command traces.
            script = Path(work) / path
            script.parent.mkdir(exist_ok=True)
            script.write_text("\n" * (start - 1) + commands, encoding="utf-8")
            env = dict(os.environ, PATH=str(cli.parent) + os.pathsep + os.environ["PATH"])
            subprocess.run(
                ["bash", "-ex", "-o", "pipefail", path],
                cwd=work, env=env, check=True,
            )
    if required:
        sys.exit(f"{path}: missing verify-cli markers for {', '.join(sorted(required))}")


def main():
    os.chdir(Path(__file__).resolve().parents[1])
    rustdoc, cli = build()
    for path in [
        Path("README.md"),
        *sorted(Path("docs").rglob("*.md")),
        *sorted(Path("crates").glob("*/README.md")),
    ]:
        if re.search(r"^```rust\b", path.read_text(encoding="utf-8"), re.M):
            print(f"Testing {path}", flush=True)
            subprocess.run([*rustdoc, path], check=True)
    path = Path("docs/cli.md")
    verify_cli(path, path.read_text(encoding="utf-8"), cli)


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode)
