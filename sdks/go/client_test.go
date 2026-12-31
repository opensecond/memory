package opensecondmemory

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"
)

func TestClientCapabilitiesAndChat(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Header.Get("Authorization") != "Bearer secret-tok" {
			w.WriteHeader(http.StatusUnauthorized)
			return
		}
		switch r.URL.Path {
		case "/api/v1/capabilities":
			_ = json.NewEncoder(w).Encode(map[string]any{"enterprise": true})
		case "/v1/chat/completions":
			_ = json.NewEncoder(w).Encode(map[string]any{"object": "chat.completion"})
		default:
			w.WriteHeader(http.StatusNotFound)
		}
	}))
	defer srv.Close()

	c := NewClient(srv.URL, "secret-tok")
	caps, err := c.Capabilities(context.Background())
	if err != nil || caps["enterprise"] != true {
		t.Fatalf("unexpected capabilities result: %v, err=%v", caps, err)
	}
	chat, err := c.ChatCompletion(context.Background(), "engineering", "What is our SLA?")
	if err != nil || chat["object"] != "chat.completion" {
		t.Fatalf("unexpected chat result: %v, err=%v", chat, err)
	}
}
