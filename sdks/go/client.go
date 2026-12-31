// Package opensecondmemory provides a zero-dependency Go SDK for the OpenSecond Memory Enterprise API.
package opensecondmemory

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"strings"
	"time"
)

// Client talks to an OpenSecond Memory Lite or Enterprise HTTP server.
type Client struct {
	BaseURL    string
	Token      string
	HTTPClient *http.Client
}

// NewClient constructs a Client with a 15-second default timeout.
func NewClient(baseURL, token string) *Client {
	return &Client{
		BaseURL:    strings.TrimRight(baseURL, "/"),
		Token:      token,
		HTTPClient: &http.Client{Timeout: 15 * time.Second},
	}
}

func (c *Client) doJSON(ctx context.Context, method, path string, body any, out any) error {
	var rdr io.Reader
	if body != nil {
		raw, err := json.Marshal(body)
		if err != nil {
			return err
		}
		rdr = bytes.NewReader(raw)
	}
	req, err := http.NewRequestWithContext(ctx, method, c.BaseURL+path, rdr)
	if err != nil {
		return err
	}
	req.Header.Set("Accept", "application/json")
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	if c.Token != "" {
		req.Header.Set("Authorization", "Bearer "+c.Token)
	}
	resp, err := c.HTTPClient.Do(req)
	if err != nil {
		return err
	}
	defer resp.Body.Close()
	if resp.StatusCode >= 400 {
		msg, _ := io.ReadAll(io.LimitReader(resp.Body, 2048))
		return fmt.Errorf("opensecond-memory HTTP %d: %s", resp.StatusCode, strings.TrimSpace(string(msg)))
	}
	if out == nil {
		return nil
	}
	return json.NewDecoder(resp.Body).Decode(out)
}

// Capabilities probes GET /api/v1/capabilities.
func (c *Client) Capabilities(ctx context.Context) (map[string]any, error) {
	var out map[string]any
	return out, c.doJSON(ctx, http.MethodGet, "/api/v1/capabilities", nil, &out)
}

// ChatCompletion invokes the OpenAI-compatible POST /v1/chat/completions endpoint for a Space.
func (c *Client) ChatCompletion(ctx context.Context, space, query string) (map[string]any, error) {
	payload := map[string]any{
		"model": "space:" + space,
		"messages": []map[string]string{
			{"role": "user", "content": query},
		},
	}
	var out map[string]any
	return out, c.doJSON(ctx, http.MethodPost, "/v1/chat/completions", payload, &out)
}
