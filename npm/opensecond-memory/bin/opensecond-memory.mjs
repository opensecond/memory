#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { run } from "../lib/launcher.mjs";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const pkgPath = path.join(__dirname, "..", "package.json");
const pkg = JSON.parse(fs.readFileSync(pkgPath, "utf8"));

try {
  const exitCode = await run(process.argv.slice(2), { version: pkg.version });
  process.exit(exitCode);
} catch (err) {
  const message = err instanceof Error ? err.message : String(err);
  process.stderr.write(`[opensecond-memory] error: ${message}\n`);
  process.exit(1);
}
