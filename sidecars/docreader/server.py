#!/usr/bin/env python3
"""Minimal reference DocReader sidecar implementing POST /v1/parse & GET /health.

Uses Python's stdlib HTTP server by default and auto-detects optional OCR/LibreOffice
tools (`soffice`, `pdftotext`, `tesseract`) when installed in the container image.
"""

from __future__ import annotations

import base64
import json
import os
import shutil
import subprocess
import tempfile
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


def parse_document(filename: str, raw: bytes, engine: str, force_ocr: bool) -> dict:
    ext = Path(filename).suffix.lower()
    blocks: list[dict] = []
    engine_used = "python-fallback"

    with tempfile.TemporaryDirectory(prefix="osm-docreader-") as tmpdir:
        src = Path(tmpdir) / (Path(filename).name or "upload.bin")
        src.write_bytes(raw)

        if ext in {".doc", ".xls", ".ppt", ".wps", ".et", ".dps"} and shutil.which("soffice"):
            subprocess.run(
                ["soffice", "--headless", "--convert-to", "txt:Text", "--outdir", tmpdir, str(src)],
                check=False,
                timeout=60,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
            )
            txt_file = src.with_suffix(".txt")
            if txt_file.exists():
                text = txt_file.read_text(encoding="utf-8", errors="replace").strip()
                if text:
                    engine_used = "libreoffice"
                    blocks.append(
                        {
                            "text": text,
                            "heading": Path(filename).name,
                            "locator": {"type": "text_span", "start": 0, "end": len(text)},
                        }
                    )
        elif ext == ".pdf" and not force_ocr and shutil.which("pdftotext"):
            proc = subprocess.run(
                ["pdftotext", str(src), "-"],
                check=False,
                timeout=60,
                capture_output=True,
                text=True,
            )
            text = (proc.stdout or "").strip()
            if text:
                engine_used = "pdftotext"
                for idx, page in enumerate(text.split("\f"), start=1):
                    cleaned = page.strip()
                    if cleaned:
                        blocks.append(
                            {
                                "text": cleaned,
                                "heading": f"Page {idx}",
                                "locator": {"type": "pdf", "page": idx, "bbox": [0.0, 0.0, 1.0, 1.0]},
                            }
                        )
        elif ext in {".png", ".jpg", ".jpeg", ".webp", ".tiff"} and shutil.which("tesseract"):
            proc = subprocess.run(
                ["tesseract", str(src), "stdout"],
                check=False,
                timeout=60,
                capture_output=True,
                text=True,
            )
            text = (proc.stdout or "").strip()
            if text:
                engine_used = "tesseract"
                blocks.append(
                    {
                        "text": text,
                        "heading": Path(filename).name,
                        "locator": {"type": "text_span", "start": 0, "end": len(text)},
                    }
                )
        else:
            decoded = raw.decode("utf-8", errors="replace").strip()
            if decoded:
                blocks.append(
                    {
                        "text": decoded,
                        "heading": Path(filename).name,
                        "locator": {"type": "text_span", "start": 0, "end": len(decoded)},
                    }
                )

    return {"engine_used": engine_used if engine == "auto" else engine, "blocks": blocks, "images": []}


class DocReaderHandler(BaseHTTPRequestHandler):
    def _json(self, code: int, payload: dict) -> None:
        body = json.dumps(payload).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self) -> None:  # noqa: N802
        if self.path == "/health":
            self._json(200, {"status": "ok", "service": "opensecond-docreader"})
        else:
            self._json(404, {"error": "not found"})

    def do_POST(self) -> None:  # noqa: N802
        if self.path != "/v1/parse":
            self._json(404, {"error": "not found"})
            return
        length = int(self.headers.get("Content-Length", "0"))
        if length <= 0 or length > 64 * 1024 * 1024:
            self._json(400, {"error": "invalid payload length"})
            return
        try:
            req = json.loads(self.rfile.read(length).decode("utf-8"))
            raw = base64.b64decode(req["content_base64"])
            resp = parse_document(
                req.get("filename", "upload.bin"),
                raw,
                req.get("engine", "auto"),
                bool(req.get("force_ocr", False)),
            )
            self._json(200, resp)
        except Exception as exc:  # noqa: BLE001
            self._json(400, {"error": str(exc)})


def main() -> None:
    host = os.environ.get("DOCREADER_HOST", "127.0.0.1")
    port = int(os.environ.get("DOCREADER_PORT", "18998"))
    ThreadingHTTPServer((host, port), DocReaderHandler).serve_forever()


if __name__ == "__main__":
    main()
