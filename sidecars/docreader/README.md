# OpenSecond Memory DocReader Sidecar (Optional)

Optional HTTP sidecar implementing `POST /v1/parse` (`SidecarParseRequest` / `SidecarParseResponse`) for workloads that exceed the pure-Rust zero-dependency core parser in `plugins/doc-ingest`:

- Scanned PDFs & heavy OCR (`PaddleOCR-VL`, `MinerU`, `Tesseract`, `OpenDataLoader`)
- Legacy binary Office formats (`.doc`, `.xls`, `.ppt`, `.wps`, `.et`, `.dps`) via sandboxed offline LibreOffice conversion

Lite and single-binary deployments do **not** require this sidecar.
