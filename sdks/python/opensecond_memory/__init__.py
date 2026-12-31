"""Zero-dependency Python SDK for OpenSecond Memory Enterprise API (OpenAPI 3.1)."""

from __future__ import annotations

import json
import urllib.parse
import urllib.request
from dataclasses import dataclass
from typing import Any


@dataclass
class OpenSecondMemoryClient:
    """Thin HTTP client for OpenSecond Memory Lite & Enterprise deployments."""

    base_url: str = "http://127.0.0.1:8742"
    token: str | None = None
    timeout_secs: float = 15.0

    def _request(self, method: str, path: str, body: dict[str, Any] | None = None) -> Any:
        url = f"{self.base_url.rstrip('/')}{path}"
        data = json.dumps(body).encode("utf-8") if body is not None else None
        headers = {"Accept": "application/json"}
        if data is not None:
            headers["Content-Type"] = "application/json"
        if self.token:
            headers["Authorization"] = f"Bearer {self.token}"
        req = urllib.request.Request(url, data=data, headers=headers, method=method)
        with urllib.request.urlopen(req, timeout=self.timeout_secs) as resp:
            raw = resp.read().decode("utf-8")
            return json.loads(raw) if raw else None

    def health(self) -> dict[str, Any]:
        return self._request("GET", "/health")

    def capabilities(self) -> dict[str, Any]:
        return self._request("GET", "/api/v1/capabilities")

    def chat_completion(self, space: str, query: str) -> dict[str, Any]:
        return self._request(
            "POST",
            "/v1/chat/completions",
            {"model": f"space:{space}", "messages": [{"role": "user", "content": query}]},
        )

    def faq_search(self, space: str, query: str, limit: int = 5) -> dict[str, Any]:
        return self._request("POST", "/api/v1/faq/search", {"space": space, "query": query, "limit": limit})

    def wiki_pages(self, space: str) -> dict[str, Any]:
        q = urllib.parse.urlencode({"space": space})
        return self._request("GET", f"/api/v1/wiki/pages?{q}")

    def query_table(self, name: str, csv: str, query: dict[str, Any]) -> dict[str, Any]:
        return self._request("POST", "/api/v1/tables/query", {"name": name, "csv": csv, "query": query})

    def run_evaluation(
        self, space: str, suite_name: str, questions: list[dict[str, Any]], top_k: int = 5
    ) -> dict[str, Any]:
        return self._request(
            "POST",
            "/api/v1/evaluations",
            {"space": space, "suite_name": suite_name, "questions": questions, "top_k": top_k},
        )
