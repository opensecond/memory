//! `OpenAPI` 3.1 contract drift guard verifying `docs/openapi.json` stays valid JSON,
//! declares `OpenAPI` 3.1.0, and documents every Wave 1–5 enterprise endpoint wired in `src/transport/`.

use std::fs;
use std::path::PathBuf;

#[test]
fn openapi_3_1_spec_documents_all_enterprise_routes() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let raw = fs::read_to_string(root.join("docs/openapi.json")).expect("read docs/openapi.json");
    let spec: serde_json::Value = serde_json::from_str(&raw).expect("valid OpenAPI JSON");
    assert_eq!(spec["openapi"], "3.1.0");
    let paths = spec["paths"]
        .as_object()
        .expect("OpenAPI paths must be a JSON object");

    let required_routes = [
        "/health",
        "/metrics",
        "/api/v1/capabilities",
        "/mcp",
        "/mcp/{endpoint_id}",
        "/api/v1/mcp/endpoints",
        "/api/v1/documents/parse-preview",
        "/api/v1/faq",
        "/api/v1/faq/search",
        "/api/v1/faq/import",
        "/api/v1/wiki/pages",
        "/api/v1/wiki/lint",
        "/api/v1/wiki/pages/{id}/revert",
        "/api/v1/tables/profile",
        "/api/v1/tables/query",
        "/api/v1/connectors/catalog",
        "/api/v1/privacy/pending",
        "/api/v1/privacy/pending/{id}/decide",
        "/api/v1/chat/stream",
        "/v1/chat/completions",
        "/api/v1/embed/{channel}/exchange",
        "/api/v1/evaluations",
    ];
    for route in required_routes {
        assert!(
            paths.contains_key(route),
            "docs/openapi.json drift: missing route `{route}`"
        );
    }
}
