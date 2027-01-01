#!/usr/bin/env python3
"""Render Homebrew formula with prebuilt release tarball URLs and SHA-256 checksums."""

from __future__ import annotations

import argparse
import os
import pathlib
import re
import sys
import tempfile
import urllib.request

SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
VERSION_RE = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.-]+)?$")

HOMEBREW_TARGETS = (
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
    "aarch64-unknown-linux-gnu",
    "x86_64-unknown-linux-gnu",
)


def normalize_version(raw: str) -> str:
    clean = raw.strip().removeprefix("v")
    if not VERSION_RE.match(clean):
        raise ValueError(f"Invalid version '{raw}'; expected semantic version like 0.1.0 or v0.1.0")
    return clean


def load_checksums(source: str) -> str:
    if source.startswith(("http://", "https://")):
        req = urllib.request.Request(source, headers={"User-Agent": "opensecond-memory-formula-updater"})
        with urllib.request.urlopen(req, timeout=30) as resp:
            return resp.read().decode("utf-8")
    return pathlib.Path(source).read_text(encoding="utf-8")


def parse_checksums(text: str) -> dict[str, str]:
    checksums: dict[str, str] = {}
    for raw_line in text.splitlines():
        line = raw_line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split(None, 1)
        if len(parts) != 2:
            continue
        digest = parts[0].lower()
        filename = parts[1].lstrip("*").strip()
        if SHA256_RE.match(digest):
            checksums[filename] = digest
    return checksums


def render_formula(repo: str, version: str, checksums: dict[str, str]) -> str:
    tag = f"v{version}"
    hashes: dict[str, str] = {}
    missing: list[str] = []

    for target in HOMEBREW_TARGETS:
        filename = f"opensecond-memory-{tag}-{target}.tar.gz"
        digest = checksums.get(filename)
        if not digest or not SHA256_RE.match(digest):
            missing.append(filename)
        else:
            hashes[target] = digest

    if missing:
        raise ValueError(f"Missing or invalid SHA-256 entries in SHA256SUMS.txt: {', '.join(missing)}")

    base_url = f"https://github.com/{repo}/releases/download/{tag}"

    return f'''class OpensecondMemory < Formula
  desc "One memory for all your AI apps. Tell one once, and the others know it"
  homepage "https://github.com/{repo}"
  version "{version}"
  license any_of: ["MIT", "Apache-2.0"]

  on_macos do
    on_arm do
      url "{base_url}/opensecond-memory-{tag}-aarch64-apple-darwin.tar.gz"
      sha256 "{hashes["aarch64-apple-darwin"]}"
    end

    on_intel do
      url "{base_url}/opensecond-memory-{tag}-x86_64-apple-darwin.tar.gz"
      sha256 "{hashes["x86_64-apple-darwin"]}"
    end
  end

  on_linux do
    on_arm do
      url "{base_url}/opensecond-memory-{tag}-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "{hashes["aarch64-unknown-linux-gnu"]}"
    end

    on_intel do
      url "{base_url}/opensecond-memory-{tag}-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "{hashes["x86_64-unknown-linux-gnu"]}"
    end
  end

  def install
    bin.install "opensecond-memory"
  end

  test do
    assert_match version.to_s, shell_output("#{{bin}}/opensecond-memory --version")
  end
end
'''


def atomic_write(path: pathlib.Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, tmp_name = tempfile.mkstemp(prefix=f".{path.name}.", dir=str(path.parent))
    try:
        with os.fdopen(fd, "w", encoding="utf-8", newline="\n") as handle:
            handle.write(content)
        os.chmod(tmp_name, 0o644)
        os.replace(tmp_name, path)
    except Exception:
        if os.path.exists(tmp_name):
            os.unlink(tmp_name)
        raise


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True, help="Release version (e.g. 0.1.0 or v0.1.0)")
    parser.add_argument(
        "--checksums",
        help="Path or URL to SHA256SUMS.txt (defaults to the GitHub Release URL for --version)",
    )
    parser.add_argument(
        "--output",
        default="../homebrew-tap/Formula/opensecond-memory.rb",
        help="Destination formula path, or '-' to print to stdout",
    )
    parser.add_argument("--repo", default="opensecond/memory", help="GitHub owner/repo slug")
    args = parser.parse_args()

    try:
        version = normalize_version(args.version)
        tag = f"v{version}"
        source = args.checksums or f"https://github.com/{args.repo}/releases/download/{tag}/SHA256SUMS.txt"
        checksums = parse_checksums(load_checksums(source))
        formula = render_formula(args.repo, version, checksums)
    except Exception as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 1

    if args.output == "-":
        sys.stdout.write(formula)
    else:
        out_path = pathlib.Path(args.output)
        atomic_write(out_path, formula)
        print(f"Updated {out_path} for {args.repo} {tag}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
