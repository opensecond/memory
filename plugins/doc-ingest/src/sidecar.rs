//! Wire contract for the optional `sidecars/docreader` parser service.
//!
//! Used for scanned PDFs, heavy OCR (PaddleOCR-VL, `MinerU`, `OpenDataLoader`), and sandboxed
//! `LibreOffice` conversion of legacy `.doc`/`.xls`/`.ppt`/`.wps` documents.

use opensecond_memory_sdk::enterprise::SourceLocator;
use serde::{Deserialize, Serialize};

/// Request envelope sent to `POST {sidecar_url}/v1/parse`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarParseRequest {
    /// Original filename (used for format hints).
    pub filename: String,
    /// Base64-encoded document bytes.
    pub content_base64: String,
    /// Optional preferred backend (`"auto"`, `"mineru"`, `"paddleocr"`, `"libreoffice"`).
    #[serde(default = "default_auto")]
    pub engine: String,
    /// Force OCR even if embedded text streams are present.
    #[serde(default)]
    pub force_ocr: bool,
}

fn default_auto() -> String {
    "auto".into()
}

/// Extracted image artifact returned by the sidecar alongside text blocks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidecarImageArtifact {
    /// Stable image reference identifier within the parsed document.
    pub image_id: String,
    /// MIME type (`"image/png"`, `"image/jpeg"`, etc.).
    pub mime_type: String,
    /// Pixel width.
    pub width: u32,
    /// Pixel height.
    pub height: u32,
    /// Optional OCR text extracted by the sidecar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ocr_text: Option<String>,
    /// Optional page number (1-based).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
}

/// Single parsed block emitted by `sidecars/docreader`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SidecarParsedBlock {
    /// Extracted Markdown/text content.
    pub text: String,
    /// Heading breadcrumb.
    #[serde(default)]
    pub heading: String,
    /// Exact source locator.
    pub locator: SourceLocator,
}

/// Response returned by `POST {sidecar_url}/v1/parse`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SidecarParseResponse {
    /// Engine that handled the parse (e.g. `"mineru"`, `"libreoffice"`, `"paddleocr"`).
    pub engine_used: String,
    /// Ordered parsed blocks.
    pub blocks: Vec<SidecarParsedBlock>,
    /// Optional extracted images for downstream multimodal enrichment.
    #[serde(default)]
    pub images: Vec<SidecarImageArtifact>,
}
