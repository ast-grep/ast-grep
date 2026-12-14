const fs = require("fs");
const path = require("path");

const binaryName = process.platform === "win32" ? "ast-grep.exe" : "ast-grep";
const alternativeName = process.platform === "win32" ? "sg.exe" : "sg";

function detectPackageName() {
  const { platform, arch } = process;
  switch (platform) {
    case "darwin":
      if (arch === "arm64") return "@ast-grep/cli-darwin-arm64";
      if (arch === "x64") return "@ast-grep/cli-darwin-x64";
      break;
    case "freebsd":
      if (arch === "x64") return "@ast-grep/cli-freebsd-x64";
      break;
    case "linux": {
      const { MUSL, familySync } = require("detect-libc");
      const libc = familySync() === MUSL ? "musl" : "gnu";
      if (arch === "arm64") return `@ast-grep/cli-linux-arm64-${libc}`;
      if (arch === "x64") return `@ast-grep/cli-linux-x64-${libc}`;
      break;
    }
    case "win32":
      if (arch === "arm64") return "@ast-grep/cli-win32-arm64-msvc";
      if (arch === "ia32") return "@ast-grep/cli-win32-ia32-msvc";
      if (arch === "x64") return "@ast-grep/cli-win32-x64-msvc";
      break;
  }
  return null;
}

function resolveBinaryDir() {
  const pkgName = detectPackageName();
  if (pkgName) {
    try {
      const dir = path.dirname(
        require.resolve(`${pkgName}/package.json`, { paths: [__dirname] }),
      );
      if (fs.existsSync(path.join(dir, binaryName))) return dir;
    } catch (_) {
      // fall through to local dev paths
    }
  }
  for (const profile of ["release", "debug"]) {
    const dir = path.join(__dirname, "..", "target", profile);
    if (fs.existsSync(path.join(dir, binaryName))) return dir;
  }
  return null;
}

function resolveBinaryPath() {
  const dir = resolveBinaryDir();
  return dir ? path.join(dir, binaryName) : null;
}

// Write to a temporary file and rename it over dest. Package managers may
// hard-link dest from a store shared by every project on the machine, and a
// rename replaces the file atomically without writing through that link.
function installBinary(src, dest) {
  const temp = `${dest}.${process.pid}.tmp`;
  fs.rmSync(temp, { force: true });
  try {
    fs.linkSync(src, temp);
  } catch (_) {
    fs.copyFileSync(src, temp);
  }
  try {
    fs.renameSync(temp, dest);
  } finally {
    fs.rmSync(temp, { force: true });
  }
}

function main() {
  const sourceDir = resolveBinaryDir();
  if (!sourceDir) return;

  // The sg shim requires ./ast-grep as JavaScript. Replace sg first so a
  // failed install never leaves that shim pointing at a native executable.
  try {
    for (const name of [alternativeName, binaryName]) {
      installBinary(path.join(sourceDir, name), path.join(__dirname, name));
    }
  } catch (_) {
    // Replacing the launchers is optional. The shims resolve the binary at runtime.
  }
}

module.exports = {
  binaryName,
  alternativeName,
  detectPackageName,
  installBinary,
  resolveBinaryDir,
  resolveBinaryPath,
};

if (require.main === module) {
  main();
}
