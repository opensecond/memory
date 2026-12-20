import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

export const DEFAULT_BASE_URL = "https://github.com/opensecond/memory/releases/download";
export const BIN_BASENAME = "opensecond-memory";

const TARGET_MAP = new Map([
  ["darwin:arm64", { target: "aarch64-apple-darwin", ext: "tar.gz", binName: BIN_BASENAME }],
  ["darwin:x64", { target: "x86_64-apple-darwin", ext: "tar.gz", binName: BIN_BASENAME }],
  ["linux:x64", { target: "x86_64-unknown-linux-gnu", ext: "tar.gz", binName: BIN_BASENAME }],
  ["linux:arm64", { target: "aarch64-unknown-linux-gnu", ext: "tar.gz", binName: BIN_BASENAME }],
  ["win32:x64", { target: "x86_64-pc-windows-msvc", ext: "zip", binName: `${BIN_BASENAME}.exe` }],
]);

/**
 * Maps a Node.js `(platform, arch)` pair to the release target descriptor.
 */
export function resolveTarget(platform = process.platform, arch = process.arch) {
  const key = `${platform}:${arch}`;
  const info = TARGET_MAP.get(key);
  if (!info) {
    throw new Error(
      `Unsupported platform/architecture for ${BIN_BASENAME}: ${platform}/${arch}. Supported: ${Array.from(TARGET_MAP.keys()).join(", ")}.`,
    );
  }
  return { ...info };
}

/**
 * Strips any leading `v` prefix and validates basic semver-like characters.
 */
export function normalizeVersion(version) {
  const clean = String(version ?? "").trim().replace(/^v/, "");
  if (!clean || !/^[0-9A-Za-z.+-]+$/.test(clean)) {
    throw new Error(`Invalid version: "${version}"`);
  }
  return clean;
}

/**
 * Returns the canonical GitHub Release archive name for a version and target.
 */
export function archiveName(version, targetInfo) {
  const clean = normalizeVersion(version);
  return `${BIN_BASENAME}-v${clean}-${targetInfo.target}.${targetInfo.ext}`;
}

/**
 * Computes the binary cache directory (`~/.cache/opensecond-memory/bin/<version>` by default).
 */
export function resolveCacheDir(version, options = {}) {
  const clean = normalizeVersion(version);
  const envRoot = process.env.OPENSECOND_MEMORY_CACHE_DIR;
  const cacheRoot =
    options.cacheRoot ||
    (envRoot && envRoot.trim() ? envRoot.trim() : null) ||
    path.join(options.homeDir || os.homedir(), ".cache", BIN_BASENAME);
  return path.join(cacheRoot, "bin", clean);
}

/**
 * Parses a standard `SHA256SUMS.txt` payload into a `Map<filename, lowercaseHex>`.
 */
export function parseSha256Sums(content) {
  const sums = new Map();
  for (const rawLine of String(content ?? "").split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith("#")) {
      continue;
    }
    const match = line.match(/^([0-9a-fA-F]{64})\s+\*?(.+)$/);
    if (match) {
      sums.set(match[2].trim(), match[1].toLowerCase());
    }
  }
  return sums;
}

/**
 * Streams a file and returns its lowercase hex SHA-256 digest.
 */
export async function computeFileSha256(filePath) {
  const hash = createHash("sha256");
  const stream = fs.createReadStream(filePath);
  for await (const chunk of stream) {
    hash.update(chunk);
  }
  return hash.digest("hex").toLowerCase();
}

/**
 * Verifies a file's SHA-256 digest against `expectedHex`, throwing on mismatch.
 */
export async function verifyFileSha256(filePath, expectedHex, label = path.basename(filePath)) {
  const expected = String(expectedHex ?? "").trim().toLowerCase();
  if (!/^[0-9a-f]{64}$/.test(expected)) {
    throw new Error(`Invalid expected SHA-256 checksum for ${label}: "${expectedHex}"`);
  }
  const actual = await computeFileSha256(filePath);
  if (actual !== expected) {
    throw new Error(`SHA-256 mismatch for ${label}: expected ${expected}, got ${actual}`);
  }
  return actual;
}

/**
 * Extracts a `.tar.gz` or `.zip` archive into `extractDir`.
 */
export function extractArchive(archivePath, extractDir, targetInfo) {
  fs.mkdirSync(extractDir, { recursive: true });
  if (targetInfo.ext === "tar.gz") {
    const res = spawnSync("tar", ["-xzf", archivePath, "-C", extractDir], {
      stdio: ["ignore", "ignore", "pipe"],
      encoding: "utf8",
    });
    if (res.status !== 0) {
      throw new Error(`Failed to extract ${archivePath}: ${res.stderr || res.error?.message || res.status}`);
    }
    return;
  }

  // Windows zip archive: prefer built-in bsdtar, fall back to PowerShell Expand-Archive.
  const tarRes = spawnSync("tar", ["-xf", archivePath, "-C", extractDir], {
    stdio: ["ignore", "ignore", "pipe"],
    encoding: "utf8",
  });
  if (tarRes.status === 0) {
    return;
  }

  const quotePs = (value) => `'${value.replaceAll("'", "''")}'`;
  const psScript = `Expand-Archive -LiteralPath ${quotePs(archivePath)} -DestinationPath ${quotePs(extractDir)} -Force`;
  const psRes = spawnSync("powershell", ["-NoProfile", "-NonInteractive", "-Command", psScript], {
    stdio: ["ignore", "ignore", "pipe"],
    encoding: "utf8",
  });
  if (psRes.status !== 0) {
    throw new Error(
      `Failed to extract ${archivePath}: ${psRes.stderr || psRes.error?.message || tarRes.stderr || psRes.status}`,
    );
  }
}

function isUsableBinary(filePath, platform) {
  try {
    const stat = fs.statSync(filePath);
    if (!stat.isFile()) {
      return false;
    }
    if (platform !== "win32") {
      fs.accessSync(filePath, fs.constants.X_OK);
    }
    return true;
  } catch {
    return false;
  }
}

async function downloadToBuffer(url, fetchImpl) {
  const res = await fetchImpl(url, { redirect: "follow" });
  if (!res.ok) {
    throw new Error(`Download failed (${res.status} ${res.statusText}) for ${url}`);
  }
  return Buffer.from(await res.arrayBuffer());
}

/**
 * Ensures the matching precompiled binary is present in the local cache and returns its path.
 * All diagnostics go to `stderr` to preserve MCP stdio framing on `stdout`.
 */
export async function ensureBinary(options) {
  const {
    version,
    platform = process.platform,
    arch = process.arch,
    cacheRoot,
    homeDir,
    baseUrl = process.env.OPENSECOND_MEMORY_BASE_URL || DEFAULT_BASE_URL,
    fetchImpl = globalThis.fetch,
    stderr = process.stderr,
    overrideBin = process.env.OPENSECOND_MEMORY_BIN,
  } = options;

  if (overrideBin && overrideBin.trim()) {
    return overrideBin.trim();
  }

  if (typeof fetchImpl !== "function") {
    throw new Error("Global fetch API is unavailable; Node.js >= 18 is required.");
  }

  const cleanVersion = normalizeVersion(version);
  const tag = `v${cleanVersion}`;
  const targetInfo = resolveTarget(platform, arch);
  const cacheDir = resolveCacheDir(cleanVersion, { cacheRoot, homeDir });
  const cachedBin = path.join(cacheDir, targetInfo.binName);

  if (isUsableBinary(cachedBin, platform)) {
    return cachedBin;
  }

  const file = archiveName(cleanVersion, targetInfo);
  const stem = `${BIN_BASENAME}-${tag}-${targetInfo.target}`;
  const releaseBase = `${baseUrl.replace(/\/+$/, "")}/${tag}`;
  const sumsUrl = `${releaseBase}/SHA256SUMS.txt`;
  const archiveUrl = `${releaseBase}/${file}`;

  const log = (msg) => {
    if (stderr && typeof stderr.write === "function") {
      stderr.write(`[opensecond-memory] ${msg}\n`);
    }
  };

  log(`Downloading ${BIN_BASENAME} ${tag} (${targetInfo.target})...`);

  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), `${BIN_BASENAME}-npx-`));
  try {
    const sumsBuf = await downloadToBuffer(sumsUrl, fetchImpl);
    const sums = parseSha256Sums(sumsBuf.toString("utf8"));
    const expectedSha = sums.get(file);
    if (!expectedSha) {
      throw new Error(`Checksum for ${file} not found in ${sumsUrl}`);
    }

    const archiveBuf = await downloadToBuffer(archiveUrl, fetchImpl);
    const archivePath = path.join(tmpDir, file);
    fs.writeFileSync(archivePath, archiveBuf);

    await verifyFileSha256(archivePath, expectedSha, file);

    const extractDir = path.join(tmpDir, "extract");
    extractArchive(archivePath, extractDir, targetInfo);

    const nestedBin = path.join(extractDir, stem, targetInfo.binName);
    const topBin = path.join(extractDir, targetInfo.binName);
    const sourceBin = fs.existsSync(nestedBin) ? nestedBin : fs.existsSync(topBin) ? topBin : null;
    if (!sourceBin) {
      throw new Error(`Archive ${file} did not contain ${targetInfo.binName}`);
    }

    fs.mkdirSync(cacheDir, { recursive: true });
    const stagedBin = path.join(cacheDir, `.${targetInfo.binName}.${process.pid}.${Date.now()}.tmp`);
    fs.copyFileSync(sourceBin, stagedBin);
    if (platform !== "win32") {
      fs.chmodSync(stagedBin, 0o755);
    }
    fs.renameSync(stagedBin, cachedBin);

    log(`Cached ${BIN_BASENAME} ${tag} at ${cachedBin}`);
    return cachedBin;
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
}

/**
 * Spawns the resolved binary with inherited stdio and forwards CLI arguments and exit code.
 */
export function spawnBinary(binaryPath, args = [], options = {}) {
  const spawnImpl = options.spawnImpl || spawn;
  return new Promise((resolve, reject) => {
    const child = spawnImpl(binaryPath, args, { stdio: "inherit" });

    const signalHandlers = [];
    for (const sig of ["SIGINT", "SIGTERM"]) {
      const handler = () => {
        if (!child.killed) {
          try {
            child.kill(sig);
          } catch {
            // Child may have already exited.
          }
        }
      };
      process.on(sig, handler);
      signalHandlers.push([sig, handler]);
    }

    const cleanup = () => {
      for (const [sig, handler] of signalHandlers) {
        process.off(sig, handler);
      }
    };

    child.once("error", (err) => {
      cleanup();
      reject(err);
    });

    child.once("close", (code, signal) => {
      cleanup();
      if (typeof code === "number") {
        resolve(code);
        return;
      }
      if (signal) {
        const sigNum = os.constants.signals[signal];
        resolve(typeof sigNum === "number" ? 128 + sigNum : 1);
        return;
      }
      resolve(1);
    });
  });
}

/**
 * Ensures the binary is cached, then spawns it forwarding all arguments and its exit code.
 */
export async function run(argv, options) {
  const binaryPath = await ensureBinary(options);
  return spawnBinary(binaryPath, argv, options);
}
