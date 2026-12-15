const packages = new Map([
  ["darwin-arm64", "@qasmkit/cli-darwin-arm64"],
  ["darwin-x64", "@qasmkit/cli-darwin-x64"],
  ["linux-arm64", "@qasmkit/cli-linux-arm64"],
  ["linux-x64", "@qasmkit/cli-linux-x64"],
  ["win32-x64", "@qasmkit/cli-win32-x64"],
]);

const MIN_GLIBC_MAJOR = 2;
const MIN_GLIBC_MINOR = 35;

export const MIN_LINUX_GLIBC = `${MIN_GLIBC_MAJOR}.${MIN_GLIBC_MINOR}`;

function runtimeGlibcVersion() {
  return process.report?.getReport()?.header?.glibcVersionRuntime;
}

function parseGlibcVersion(version) {
  if (typeof version !== "string") {
    return null;
  }
  const match = /^(\d+)\.(\d+)(?:\.\d+)?$/.exec(version.trim());
  if (!match) {
    return null;
  }
  return [Number(match[1]), Number(match[2])];
}

function isSupportedGlibc(version) {
  const parsed = parseGlibcVersion(version);
  if (!parsed) {
    return false;
  }
  const [major, minor] = parsed;
  return major > MIN_GLIBC_MAJOR || (major === MIN_GLIBC_MAJOR && minor >= MIN_GLIBC_MINOR);
}

export function platformPackageName(
  platform = process.platform,
  arch = process.arch,
  glibcVersion,
) {
  if (platform === "linux") {
    const resolvedGlibc =
      arguments.length >= 3 ? glibcVersion : runtimeGlibcVersion();
    if (!resolvedGlibc) {
      throw new Error(
        `The Linux packages require glibc ${MIN_LINUX_GLIBC} or newer. On musl systems, install qasmkit-cli with Cargo.`,
      );
    }
    if (!isSupportedGlibc(resolvedGlibc)) {
      throw new Error(
        `The Linux packages require glibc ${MIN_LINUX_GLIBC} or newer (detected ${resolvedGlibc}). On older glibc or musl systems, install qasmkit-cli with Cargo.`,
      );
    }
  }
  const key = `${platform}-${arch}`;
  const packageName = packages.get(key);
  if (!packageName) {
    throw new Error(`Unsupported platform: ${key}. Install qasmkit-cli with Cargo instead.`);
  }
  return packageName;
}

export function binaryName(platform = process.platform) {
  return platform === "win32" ? "qasmkit.exe" : "qasmkit";
}
