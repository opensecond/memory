import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import http from "node:http";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  archiveName,
  ensureBinary,
  parseSha256Sums,
  resolveTarget,
  spawnBinary,
  verifyFileSha256,
} from "../lib/launcher.mjs";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const BIN_SCRIPT = path.join(__dirname, "..", "bin", "opensecond-memory.mjs");

function sha256Hex(buffer) {
  return createHash("sha256").update(buffer).digest("hex");
}

function makeMockTarball(tmpDir, version, targetInfo, scriptBody) {
  const stem = `opensecond-memory-v${version}-${targetInfo.target}`;
  const stageDir = path.join(tmpDir, "stage", stem);
  fs.mkdirSync(stageDir, { recursive: true });
  const binPath = path.join(stageDir, targetInfo.binName);
  fs.writeFileSync(binPath, scriptBody, { mode: 0o755 });
  const archivePath = path.join(tmpDir, `${stem}.tar.gz`);
  const tarRes = spawnSync("tar", ["-C", path.join(tmpDir, "stage"), "-czf", archivePath, stem], {
    encoding: "utf8",
  });
  assert.equal(tarRes.status, 0, `tar failed: ${tarRes.stderr}`);
  return {
    fileName: `${stem}.tar.gz`,
    archivePath,
    bytes: fs.readFileSync(archivePath),
  };
}

function startStaticServer(files) {
  const requests = [];
  const server = http.createServer((req, res) => {
    requests.push(req.url);
    const body = files.get(req.url);
    if (!body) {
      res.writeHead(404, { "Content-Type": "text/plain" });
      res.end("not found");
      return;
    }
    res.writeHead(200, { "Content-Type": "application/octet-stream" });
    res.end(body);
  });
  return new Promise((resolve) => {
    server.listen(0, "127.0.0.1", () => {
      const addr = server.address();
      resolve({
        baseUrl: `http://127.0.0.1:${addr.port}`,
        requests,
        close: () => new Promise((done) => server.close(done)),
      });
    });
  });
}

test("resolveTarget maps all 5 supported targets and rejects unsupported ones", () => {
  assert.deepEqual(resolveTarget("darwin", "arm64"), {
    target: "aarch64-apple-darwin",
    ext: "tar.gz",
    binName: "opensecond-memory",
  });
  assert.deepEqual(resolveTarget("darwin", "x64"), {
    target: "x86_64-apple-darwin",
    ext: "tar.gz",
    binName: "opensecond-memory",
  });
  assert.deepEqual(resolveTarget("linux", "x64"), {
    target: "x86_64-unknown-linux-gnu",
    ext: "tar.gz",
    binName: "opensecond-memory",
  });
  assert.deepEqual(resolveTarget("linux", "arm64"), {
    target: "aarch64-unknown-linux-gnu",
    ext: "tar.gz",
    binName: "opensecond-memory",
  });
  assert.deepEqual(resolveTarget("win32", "x64"), {
    target: "x86_64-pc-windows-msvc",
    ext: "zip",
    binName: "opensecond-memory.exe",
  });

  assert.throws(() => resolveTarget("freebsd", "x64"), /Unsupported platform\/architecture/);
  assert.throws(() => resolveTarget("linux", "ia32"), /Unsupported platform\/architecture/);
  assert.equal(
    archiveName("v0.1.0", resolveTarget("linux", "x64")),
    "opensecond-memory-v0.1.0-x86_64-unknown-linux-gnu.tar.gz",
  );
  assert.equal(
    archiveName("0.1.0", resolveTarget("win32", "x64")),
    "opensecond-memory-v0.1.0-x86_64-pc-windows-msvc.zip",
  );
});

test("parseSha256Sums and verifyFileSha256 accept valid digests and reject mismatches", async () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "om-sha-"));
  try {
    const filePath = path.join(tmpDir, "sample.bin");
    const content = Buffer.from("opensecond-memory-checksum-test");
    fs.writeFileSync(filePath, content);
    const valid = sha256Hex(content);
    const sums = parseSha256Sums(`${valid.toUpperCase()}  sample.bin\n${"0".repeat(64)} *other.tar.gz\n`);
    assert.equal(sums.get("sample.bin"), valid);
    assert.equal(sums.get("other.tar.gz"), "0".repeat(64));

    await verifyFileSha256(filePath, valid, "sample.bin");
    await assert.rejects(
      () => verifyFileSha256(filePath, "f".repeat(64), "sample.bin"),
      /SHA-256 mismatch/,
    );
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test("ensureBinary rejects SHA-256 mismatch without populating cache", async () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "om-mismatch-"));
  const cacheRoot = path.join(tmpDir, "cache");
  const targetInfo = resolveTarget("linux", "x64");
  const mock = makeMockTarball(tmpDir, "0.1.0", targetInfo, "#!/bin/sh\necho ok\n");
  const wrongSha = "a".repeat(64);
  const server = await startStaticServer(
    new Map([
      ["/v0.1.0/SHA256SUMS.txt", Buffer.from(`${wrongSha}  ${mock.fileName}\n`)],
      [`/v0.1.0/${mock.fileName}`, mock.bytes],
    ]),
  );

  try {
    const stderrChunks = [];
    await assert.rejects(
      () =>
        ensureBinary({
          version: "0.1.0",
          platform: "linux",
          arch: "x64",
          cacheRoot,
          baseUrl: server.baseUrl,
          overrideBin: "",
          stderr: { write: (s) => stderrChunks.push(s) },
        }),
      /SHA-256 mismatch/,
    );

    const expectedCacheBin = path.join(cacheRoot, "bin", "0.1.0", targetInfo.binName);
    assert.equal(fs.existsSync(expectedCacheBin), false);
    assert.equal(fs.existsSync(cacheRoot), false);
  } finally {
    await server.close();
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test("ensureBinary downloads, verifies, caches, and reuses cached binary without re-fetching", async () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "om-cache-"));
  const cacheRoot = path.join(tmpDir, "cache");
  const targetInfo = resolveTarget("linux", "x64");
  const mock = makeMockTarball(tmpDir, "0.1.0", targetInfo, "#!/bin/sh\necho cached-ok\n");
  const realSha = sha256Hex(mock.bytes);
  const server = await startStaticServer(
    new Map([
      ["/v0.1.0/SHA256SUMS.txt", Buffer.from(`${realSha}  ${mock.fileName}\n`)],
      [`/v0.1.0/${mock.fileName}`, mock.bytes],
    ]),
  );

  try {
    const stderrChunks = [];
    const stderr = { write: (s) => stderrChunks.push(s) };

    const firstPath = await ensureBinary({
      version: "0.1.0",
      platform: "linux",
      arch: "x64",
      cacheRoot,
      baseUrl: server.baseUrl,
      overrideBin: "",
      stderr,
    });
    assert.equal(firstPath, path.join(cacheRoot, "bin", "0.1.0", targetInfo.binName));
    assert.equal(fs.existsSync(firstPath), true);
    assert.equal(server.requests.length, 2);
    assert.ok(stderrChunks.join("").includes("Downloading"));

    const secondPath = await ensureBinary({
      version: "0.1.0",
      platform: "linux",
      arch: "x64",
      cacheRoot,
      baseUrl: server.baseUrl,
      overrideBin: "",
      stderr,
    });
    assert.equal(secondPath, firstPath);
    assert.equal(server.requests.length, 2);
  } finally {
    await server.close();
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test("spawnBinary and CLI entrypoint forward arguments, exit codes, and keep stdout clean", async () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "om-spawn-"));
  const mockBin = path.join(tmpDir, "mock-opensecond-memory");
  fs.writeFileSync(
    mockBin,
    [
      "#!/usr/bin/env node",
      "const args = process.argv.slice(2);",
      "const codeArg = args.find((a) => a.startsWith('--exit='));",
      "process.stdout.write(JSON.stringify({ args }));",
      "process.exit(codeArg ? Number(codeArg.split('=')[1]) : 0);",
      "",
    ].join("\n"),
    { mode: 0o755 },
  );

  try {
    const codeZero = await spawnBinary(mockBin, ["mcp", "--space", "personal"]);
    assert.equal(codeZero, 0);

    const okRes = spawnSync(
      process.execPath,
      [BIN_SCRIPT, "mcp", "--space", "personal", "--readonly"],
      {
        env: { ...process.env, OPENSECOND_MEMORY_BIN: mockBin },
        encoding: "utf8",
      },
    );
    assert.equal(okRes.status, 0);
    assert.deepEqual(JSON.parse(okRes.stdout), {
      args: ["mcp", "--space", "personal", "--readonly"],
    });
    assert.equal(okRes.stderr, "");

    const exitRes = spawnSync(process.execPath, [BIN_SCRIPT, "mcp", "--exit=42"], {
      env: { ...process.env, OPENSECOND_MEMORY_BIN: mockBin },
      encoding: "utf8",
    });
    assert.equal(exitRes.status, 42);
    assert.deepEqual(JSON.parse(exitRes.stdout), { args: ["mcp", "--exit=42"] });
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});
