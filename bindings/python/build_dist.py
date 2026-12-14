"""Run maturin build or sdist from a Git checkout, even with core.symlinks=false."""

from contextlib import ExitStack
from pathlib import Path
import subprocess
import sys


BINDING = Path(__file__).resolve().parent
ROOT = BINDING.parents[1]


def main(args: list[str]) -> int:
    if not args or args[0] not in {"build", "sdist"}:
        raise SystemExit("Usage: python build_dist.py {build|sdist} [maturin options]")

    # Git without symlinks checks out the relative link target as plain text.
    # Only materialize known links and restore the exact bytes even on failure.
    sources = {
        BINDING / "LICENSE": ROOT / "LICENSE",
        BINDING / "LICENSE-UNICODE": ROOT / "crates/qasm3/src/lexer/LICENSE-UNICODE",
        BINDING / "python.md": ROOT / "docs/python.md",
    }
    for guide in (BINDING / "python/qasmkit/guides").glob("*.md"):
        sources[guide] = ROOT / "docs" / guide.name

    with ExitStack() as restore:
        for path, source in sources.items():
            if path.is_symlink():
                continue
            original = path.read_bytes()
            link = "../" * len(path.parent.relative_to(ROOT).parts)
            link += source.relative_to(ROOT).as_posix()
            if original != link.encode():
                raise SystemExit(f"Unexpected file in place of Git symlink: {path}")
            restore.callback(path.write_bytes, original)
            path.write_bytes(source.read_bytes())
        return subprocess.call(["maturin", *args], cwd=BINDING)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
