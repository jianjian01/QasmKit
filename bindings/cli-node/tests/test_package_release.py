import io
import json
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

PACKAGE_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(PACKAGE_ROOT / "scripts"))
import package_release  # noqa: E402

VERSION = json.loads((PACKAGE_ROOT / "package.json").read_text(encoding="utf-8"))["version"]


class PackageReleaseTest(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="qasmkit-node-package-")
        self.root = Path(self.temporary.name)
        self.artifacts = self.root / "artifacts"
        self.artifacts.mkdir()
        self.create_archives()

    def tearDown(self):
        self.temporary.cleanup()

    def create_archives(self):
        for name, (target, executable, extension) in package_release.TARGETS.items():
            prefix = f"qasmkit-cli-v{VERSION}-{target}"
            if name.startswith("win32"):
                executable_bytes = b"native Windows fixture"
            else:
                executable_bytes = (
                    "#!/bin/sh\n"
                    "if [ \"$1\" = --version ]; then\n"
                    f"  printf 'qasmkit {VERSION}\\n'\n"
                    "  exit 0\n"
                    "fi\n"
                    "printf '%s\\n' \"$@\"\n"
                    "exit 23\n"
                ).encode()
            files = {
                f"{prefix}/{executable}": executable_bytes,
                f"{prefix}/LICENSE": b"Apache fixture",
                f"{prefix}/LICENSE-UNICODE": b"Unicode fixture",
            }
            archive_path = self.artifacts / f"{prefix}.{extension}"
            if extension == "tar.gz":
                with tarfile.open(archive_path, "w:gz") as archive:
                    for path, content in files.items():
                        info = tarfile.TarInfo(path)
                        info.size = len(content)
                        info.mode = 0o755
                        archive.addfile(info, io.BytesIO(content))
            else:
                with zipfile.ZipFile(archive_path, "w") as archive:
                    for path, content in files.items():
                        archive.writestr(path, content)

    def test_stages_main_and_all_platform_packages(self):
        output = self.root / "staged"
        package_release.package_release(VERSION, self.artifacts, output)
        self.assertEqual(
            {path.name for path in output.iterdir()},
            {"main", *package_release.TARGETS},
        )
        main = json.loads((output / "main" / "package.json").read_text())
        self.assertEqual(len(main["optionalDependencies"]), 5)
        for name, (_, executable, _) in package_release.TARGETS.items():
            binary = output / name / "bin" / executable
            self.assertTrue(binary.is_file())
            self.assertTrue(binary.stat().st_mode & 0o111)
            self.assertEqual((output / name / "LICENSE").read_bytes(), b"Apache fixture")
            self.assertEqual(
                (output / name / "LICENSE-UNICODE").read_bytes(), b"Unicode fixture"
            )

    def test_rejects_missing_archives_and_existing_output(self):
        output = self.root / "staged"
        output.mkdir()
        with self.assertRaisesRegex(package_release.PackageError, "already exists"):
            package_release.package_release(VERSION, self.artifacts, output)
        output.rmdir()
        next(self.artifacts.iterdir()).unlink()
        with self.assertRaisesRegex(package_release.PackageError, "Missing CLI archive"):
            package_release.package_release(VERSION, self.artifacts, output)

    @unittest.skipIf(os.name == "nt", "Unix executable fixture")
    @unittest.skipUnless(shutil.which("npm"), "npm is required")
    def test_packed_packages_install_and_forward_arguments(self):
        output = self.root / "staged"
        package_release.package_release(VERSION, self.artifacts, output)
        host = {
            ("Darwin", "arm64"): "darwin-arm64",
            ("Darwin", "x86_64"): "darwin-x64",
            ("Linux", "aarch64"): "linux-arm64",
            ("Linux", "x86_64"): "linux-x64",
        }.get((platform.system(), platform.machine()))
        if host is None:
            self.skipTest("No fixture for this host")

        tarballs = self.root / "tarballs"
        tarballs.mkdir()
        for name in ("main", *package_release.TARGETS):
            subprocess.run(
                ["npm", "pack", str(output / name), "--pack-destination", str(tarballs)],
                check=True,
                capture_output=True,
                text=True,
            )

        project = self.root / "project"
        project.mkdir()
        (project / "package.json").write_text(
            '{"name":"qasmkit-cli-smoke","version":"1.0.0","private":true}\n'
        )
        package_tarballs = sorted(tarballs.glob("*.tgz"))
        self.assertEqual(len(package_tarballs), 6)
        main_tarball = tarballs / f"qasmkit-cli-{VERSION}.tgz"
        host_tarball = tarballs / f"qasmkit-cli-{host}-{VERSION}.tgz"
        self.assertTrue(main_tarball.is_file(), f"Missing {main_tarball}")
        self.assertTrue(host_tarball.is_file(), f"Missing {host_tarball}")
        installed = subprocess.run(
            [
                "npm",
                "install",
                "--offline",
                "--no-audit",
                "--no-fund",
                str(main_tarball),
                str(host_tarball),
            ],
            cwd=project,
            capture_output=True,
            text=True,
        )
        self.assertEqual(installed.returncode, 0, installed.stdout + installed.stderr)
        version = subprocess.run(
            ["npm", "exec", "--offline", "--", "qasmkit", "--version"],
            cwd=project,
            check=True,
            capture_output=True,
            text=True,
        )
        self.assertEqual(version.stdout, f"qasmkit {VERSION}\n")
        forwarded = subprocess.run(
            ["npm", "exec", "--offline", "--", "qasmkit", "alpha", "two words"],
            cwd=project,
            capture_output=True,
            text=True,
        )
        self.assertEqual(forwarded.returncode, 23)
        self.assertEqual(forwarded.stdout, "alpha\ntwo words\n")


if __name__ == "__main__":
    unittest.main()
