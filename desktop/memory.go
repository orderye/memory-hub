package main

import (
	"context"
	"encoding/json"
	"errors"
	"time"

	"github.com/orderye/memory-hub/desktop/internal/mcpclient"
)

// Memory is one entry as the server returns it.
type Memory struct {
	ID          string          `json:"id"`
	Namespace   string          `json:"namespace"`
	Key         string          `json:"key,omitempty"`
	Kind        string          `json:"kind"`
	Content     string          `json:"content"`
	Tags        []string        `json:"tags"`
	Metadata    json.RawMessage `json:"metadata,omitempty"`
	SourceAgent string          `json:"source_agent"`
	Confidence  float64         `json:"confidence"`
	Status      string          `json:"status"`
	Version     int64           `json:"version"`
	CreatedAt   string          `json:"created_at,omitempty"`
	UpdatedAt   string          `json:"updated_at,omitempty"`
}

// SearchHit is one result of a search.
type SearchHit struct {
	Score           float64 `json:"score"`
	Memory          Memory  `json:"memory"`
	HasOpenConflict bool    `json:"has_open_conflict,omitempty"`
}

// SearchResult is what memory_search returns, reduced to what the page
// shows.
type SearchResult struct {
	Results         []SearchHit `json:"results"`
	NoReliableMatch bool        `json:"no_reliable_match"`
	Reason          string      `json:"reason"`
	KeywordOnly     bool        `json:"keyword_only"`
}

// ListResult is one page of memory_list.
type ListResult struct {
	Items      []Memory `json:"items"`
	NextCursor string   `json:"nextCursor,omitempty"`
}

// Namespaces lists namespaces visible to the local MCP session.
func (h *Hub) Namespaces() ([]string, error) {
	session, err := h.session()
	if err != nil {
		return nil, err
	}
	ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
	defer cancel()
	var infos []struct {
		Namespace string `json:"namespace"`
	}
	if err := session.CallTool(ctx, "memory_namespaces_list", map[string]any{}, &infos); err != nil {
		return nil, err
	}
	namespaces := make([]string, 0, len(infos))
	for _, info := range infos {
		namespaces = append(namespaces, info.Namespace)
	}
	return namespaces, nil
}

// Backups lists snapshots visible to the local MCP session.
func (h *Hub) Backups(namespace string) (string, error) {
	session, err := h.session()
	if err != nil {
		return "", err
	}
	args := map[string]any{}
	if namespace != "" {
		args["namespace"] = namespace
	}
	var raw json.RawMessage
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	if err := session.CallTool(ctx, "memory_backup_list", args, &raw); err != nil {
		return "", err
	}
	return string(raw), nil
}

// CreateBackup creates a snapshot through the authoritative backup service.
func (h *Hub) CreateBackup(namespace, note string) (string, error) {
	args := map[string]any{"namespace": namespace}
	if note != "" {
		args["note"] = note
	}
	var raw json.RawMessage
	ctx, cancel := context.WithTimeout(context.Background(), 40*time.Second)
	defer cancel()
	if err := h.write(ctx, "memory_backup_create", args, &raw); err != nil {
		return "", err
	}
	return string(raw), nil
}

// RestoreBackup performs dry-run, merge, or replace-request through MCP.
// replace only queues human approval; it does not execute in the desktop.
func (h *Hub) RestoreBackup(backupID, mode string) (string, error) {
	args := map[string]any{"backup_id": backupID}
	if mode != "" {
		args["mode"] = mode
	}
	var raw json.RawMessage
	ctx, cancel := context.WithTimeout(context.Background(), 60*time.Second)
	defer cancel()
	if err := h.write(ctx, "memory_restore", args, &raw); err != nil {
		return "", err
	}
	return string(raw), nil
}

// Search runs memory_search in one namespace.
func (h *Hub) Search(query, namespace string, topK int) (SearchResult, error) {
	session, err := h.session()
	if err != nil {
		return SearchResult{}, err
	}
	if topK <= 0 {
		topK = 20
	}
	var raw struct {
		Results         []SearchHit `json:"results"`
		NoReliableMatch bool        `json:"no_reliable_match"`
		Reason          string      `json:"reason"`
		Capabilities    struct {
			KeywordOnly bool `json:"keyword_only"`
		} `json:"capabilities"`
	}
	args := map[string]any{"namespace": namespace, "query_text": query, "top_k": topK}
	ctx, cancel := context.WithTimeout(context.Background(), 40*time.Second)
	defer cancel()
	if err := session.CallTool(ctx, "memory_search", args, &raw); err != nil {
		return SearchResult{}, err
	}
	return SearchResult{
		Results:         raw.Results,
		NoReliableMatch: raw.NoReliableMatch,
		Reason:          raw.Reason,
		KeywordOnly:     raw.Capabilities.KeywordOnly,
	}, nil
}

// List returns one page of the memories in a namespace, newest first.
func (h *Hub) List(namespace string, limit int, cursor string) (ListResult, error) {
	session, err := h.session()
	if err != nil {
		return ListResult{}, err
	}
	if limit <= 0 {
		limit = 50
	}
	args := map[string]any{"namespace": namespace, "limit": limit}
	if cursor != "" {
		args["cursor"] = cursor
	}
	var result ListResult
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	if err := session.CallTool(ctx, "memory_list", args, &result); err != nil {
		return ListResult{}, err
	}
	return result, nil
}

// Get returns one memory by id.
func (h *Hub) Get(namespace, id string) (Memory, error) {
	session, err := h.session()
	if err != nil {
		return Memory{}, err
	}
	var result struct {
		Memory Memory `json:"memory"`
	}
	ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
	defer cancel()
	if err := session.CallTool(ctx, "memory_get", map[string]any{"namespace": namespace, "id": id}, &result); err != nil {
		return Memory{}, err
	}
	return result.Memory, nil
}

// Put writes one memory. With a key it is an upsert: an existing entry
// with that key is revised and its version goes up by one.
func (h *Hub) Put(namespace, key, kind, content string, tags []string) (Memory, error) {
	args := map[string]any{
		"namespace": namespace,
		"kind":      kind,
		"content":   content,
	}
	if key != "" {
		args["key"] = key
	}
	if len(tags) > 0 {
		args["tags"] = tags
	}
	var result struct {
		Memory Memory `json:"memory"`
	}
	ctx, cancel := context.WithTimeout(context.Background(), 40*time.Second)
	defer cancel()
	if err := h.write(ctx, "memory_put", args, &result); err != nil {
		return Memory{}, err
	}
	return result.Memory, nil
}

// Update revises one memory's content, kind and tags. Every revision
// raises its version and leaves a row in the server's version history.
func (h *Hub) Update(namespace, id, kind, content string, tags []string) (Memory, error) {
	args := map[string]any{
		"namespace": namespace,
		"id":        id,
		"content":   content,
		"kind":      kind,
		"tags":      tags,
	}
	var result struct {
		Memory Memory `json:"memory"`
	}
	ctx, cancel := context.WithTimeout(context.Background(), 40*time.Second)
	defer cancel()
	if err := h.write(ctx, "memory_update", args, &result); err != nil {
		return Memory{}, err
	}
	return result.Memory, nil
}

// Archive stops using one memory. The server archives it rather than
// deleting it, so its history and its place in backups stay.
func (h *Hub) Archive(namespace, id string) error {
	ctx, cancel := context.WithTimeout(context.Background(), 40*time.Second)
	defer cancel()
	return h.write(ctx, "memory_delete", map[string]any{"namespace": namespace, "id": id}, nil)
}

func (h *Hub) session() (*mcpclient.Session, error) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.local == nil {
		return nil, errors.New("本地会话未启动：记忆浏览需要 lite 档位")
	}
	return h.local, nil
}
