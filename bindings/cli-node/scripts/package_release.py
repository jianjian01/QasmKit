#!/usr/bin/env python3

import argparse
import json
import shutil
import tarfile
import tomllib
import zipfile
from pathlib import Path

PACKAGE_ROOT = Path(__file__).resolve().parents[1]
REPOSITORY_ROOT = PACKAGE_ROOT.parents[1]
TARGETS = {
    "darwin-arm64": ("aarch64-apple-darwin", "qasmkit", "tar.gz"),
    "darwin-x64": ("x86_64-apple-darwin", "qasmkit", "tar.gz"),
    "linux-arm64": ("aarch64-unknown-linux-gnu", "qasmkit", "tar.gz"),
    "linux-x64": ("x86_64-unknown-linux-gnu", "qasmkit", "tar.gz"),
    "win32-x64": ("x86_64-pc-windows-msvc", "qasmkit.exe", "zip"),
}


class PackageError(RuntimeError):
    pass


def load_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def require(condition, message):
    if not condition:
        raise PackageError(message)


def read_members(archive_path, expected):
    if archive_path.name.endswith(".tar.gz"):
        with tarfile.open(archive_path, "r:gz") as archive:
            members = {}
            for name in expected:
                extracted = archive.extractfile(name)
                require(
                    extracted is not None,
                    f"Archive member is not a regular file: {name}",
                )
                members[name] = extracted.read()
            return members
    with zipfile.ZipFile(archive_path) as archive:
        return {name: archive.read(name) for name in expected}


def stage_main(version, output):
    destination = output / "main"
    destination.mkdir()
    for directory in ("bin", "lib"):
        shutil.copytree(PACKAGE_ROOT / directory, destination / directory)
    for name in ("package.json", "README.md"):
        shutil.copy2(PACKAGE_ROOT / name, destination / name)
    copy_licenses(destination)

    metadata = load_json(destination / "package.json")
    require(metadata["name"] == "@qasmkit/cli", "Unexpected Node CLI package name")
    require(metadata["version"] == version, "Node CLI package version does not match the tag")
    expected_dependencies = {
        f"@qasmkit/cli-{platform}": version for platform in TARGETS
    }
    require(
        metadata["optionalDependencies"] == expected_dependencies,
        "Node CLI optional dependencies do not match the platform packages",
    )


def copy_licenses(destination):
    shutil.copy2(REPOSITORY_ROOT / "LICENSE", destination / "LICENSE")
    shutil.copy2(
        REPOSITORY_ROOT / "LICENSE-UNICODE",
        destination / "LICENSE-UNICODE",
    )


def stage_platform(version, platform, specification, artifacts, output):
    target, executable, archive_extension = specification
    source = PACKAGE_ROOT / "platforms" / platform
    metadata = load_json(source / "package.json")
    require(
        metadata["name"] == f"@qasmkit/cli-{platform}",
        f"Unexpected package name for {platform}",
    )
    require(
        metadata["version"] == version,
        f"Package version for {platform} does not match the tag",
    )
    os_name, cpu_name = platform.split("-")
    require(metadata["os"] == [os_name], f"Invalid os for {platform}")
    require(metadata["cpu"] == [cpu_name], f"Invalid cpu for {platform}")
    if os_name == "linux":
        require(metadata.get("libc") == ["glibc"], f"Invalid libc for {platform}")

    prefix = f"qasmkit-cli-v{version}-{target}"
    archive_path = artifacts / f"{prefix}.{archive_extension}"
    require(archive_path.is_file(), f"Missing CLI archive: {archive_path}")
    names = {
        "executable": f"{prefix}/{executable}",
        "LICENSE": f"{prefix}/LICENSE",
        "LICENSE-UNICODE": f"{prefix}/LICENSE-UNICODE",
    }
    members = read_members(archive_path, names.values())

    destination = output / platform
    (destination / "bin").mkdir(parents=True)
    shutil.copy2(source / "package.json", destination / "package.json")
    binary = destination / "bin" / executable
    binary.write_bytes(members[names["executable"]])
    binary.chmod(0o755)
    for name in ("LICENSE", "LICENSE-UNICODE"):
        (destination / name).write_bytes(members[names[name]])


def package_release(version, artifacts, output):
    require(version, "Version must not be empty")
    require(not output.exists(), f"Output directory already exists: {output}")
    output.mkdir(parents=True)
    stage_main(version, output)
    for platform, specification in TARGETS.items():
        stage_platform(version, platform, specification, artifacts, output)


def main():
    with (REPOSITORY_ROOT / "Cargo.toml").open("rb") as source:
        default_version = tomllib.load(source)["workspace"]["package"]["version"]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", default=default_version)
    parser.add_argument("--artifacts", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    arguments = parser.parse_args()
    try:
        package_release(arguments.version, arguments.artifacts, arguments.output)
    except (
        PackageError,
        OSError,
        KeyError,
        tarfile.TarError,
        zipfile.BadZipFile,
    ) as error:
        raise SystemExit(f"Node CLI packaging failed: {error}") from error


if __name__ == "__main__":
    main()
