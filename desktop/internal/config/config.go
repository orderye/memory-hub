// Package config keeps the app's settings in a JSON file under the app's
// user data directory, and its secrets in the system credential store.
package config

import (
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"sync"

	"github.com/egoist/mygo"
)

// Config is what the user can change from the settings screen.
type Config struct {
	Profile string `json:"profile"`
	MCPBind string `json:"mcpBind"`
	// AuthBind is where the authorization server listens. It defaults to
	// the loopback interface: the app is local, and the agents that use
	// it run on the same machine, so the authorization endpoints are not
	// exposed to the network.
	AuthBind      string `json:"authBind"`
	PGPort        int    `json:"pgPort"`
	DBName        string `json:"dbName"`
	DBUser        string `json:"dbUser"`
	EmbedProvider string `json:"embedProvider"`
	EmbedEndpoint string `json:"embedEndpoint"`
	EmbedModel    string `json:"embedModel"`
	EmbedDim      int    `json:"embedDim"`
	AutoStart     bool   `json:"autoStart"`
	// DualMCP enables the single supervised mcp-server dual mode for lite.
	// Default false: two separate MCP child processes keep running.
	DualMCP bool `json:"dualMcp"`
}

// Default is the configuration of a fresh install: the lite profile, an
// app-managed PostgreSQL on its own port, and no embedding service.
func Default() Config {
	return Config{
		Profile:       "lite",
		MCPBind:       "127.0.0.1:3000",
		AuthBind:      "127.0.0.1:8080",
		PGPort:        5433,
		DBName:        "memory_hub",
		DBUser:        "hub_app",
		EmbedProvider: "off",
		EmbedModel:    "bge-m3",
		EmbedDim:      1024,
		AutoStart:     true,
	}
}

// Secret keys in the credential store.
const (
	SecretToken       = "token-secret"
	SecretDBPassword  = "db-password"
	SecretEmbedAPIKey = "embed-api-key"
	// SecretConsolePassword is the bootstrap account's password. The
	// account console is where a human confirms charter changes and
	// manages agents, so it needs one; without it the console cannot be
	// signed into at all.
	SecretConsolePassword = "console-password"
	SecretPGSuperUser     = "pg-superuser"
	tokenSecretBytes      = 32
	minimumSecretBytes    = 32
)

// Path is the file the configuration is kept in.
func Path() (string, error) {
	dir, err := mygo.App.Path(mygo.PathUserData)
	if err != nil {
		return "", err
	}
	return filepath.Join(dir, "hub.json"), nil
}

// Load reads the configuration, or returns the default one when there is
// no file yet.
func Load() (Config, error) {
	path, err := Path()
	if err != nil {
		return Config{}, err
	}
	data, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return Default(), nil
	}
	if err != nil {
		return Config{}, err
	}
	cfg := Default()
	if err := json.Unmarshal(data, &cfg); err != nil {
		return Config{}, fmt.Errorf("%s: %w", path, err)
	}
	return cfg, nil
}

// Save writes the configuration.
func Save(cfg Config) error {
	path, err := Path()
	if err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return err
	}
	data, err := json.MarshalIndent(cfg, "", "  ")
	if err != nil {
		return err
	}
	return os.WriteFile(path, append(data, '\n'), 0o600)
}

// Secret reads a secret, or "" when it is not stored.
//
// Development builds use the private file store. Production builds use only
// the Keychain: a Keychain error is returned instead of silently exposing a
// production secret in secrets.json.
func Secret(key string) (string, error) {
	secretMu.Lock()
	defer secretMu.Unlock()
	if useKeychain() {
		value, err := mygo.Secrets.Get(key)
		if err == nil {
			return string(value), nil
		}
		if errors.Is(err, mygo.ErrSecretNotFound) {
			return "", nil
		}
		return "", fmt.Errorf("读取系统钥匙串失败: %w", err)
	}
	secrets, ferr := fileSecrets()
	if ferr != nil {
		return "", ferr
	}
	return secrets[key], nil
}

// SetSecret stores a secret, or removes it when value is empty.
func SetSecret(key, value string) error {
	secretMu.Lock()
	defer secretMu.Unlock()
	if value == "" {
		if useKeychain() {
			if err := mygo.Secrets.Delete(key); err != nil && !errors.Is(err, mygo.ErrSecretNotFound) {
				return fmt.Errorf("删除系统钥匙串密钥失败: %w", err)
			}
			return nil
		}
		secrets, err := fileSecrets()
		if err != nil {
			return err
		}
		delete(secrets, key)
		return writeFileSecrets(secrets)
	}
	if useKeychain() {
		err := mygo.Secrets.Set(key, []byte(value))
		if err == nil {
			return nil
		}
		return fmt.Errorf("写入系统钥匙串失败: %w", err)
	}
	secrets, err := fileSecrets()
	if err != nil {
		return err
	}
	secrets[key] = value
	return writeFileSecrets(secrets)
}

// SecretStore names where the secrets are kept, for the settings screen.
func SecretStore() string {
	secretMu.Lock()
	defer secretMu.Unlock()
	if useKeychain() {
		return "keychain"
	}
	return "file"
}

var (
	secretMu sync.Mutex
	// keychain is whether the credential store is used.
	keychain    bool
	keychainSet bool
)

// useKeychain decides once whether the credential store is used. It asks
// for permission again on every rebuild of an ad-hoc signed development
// app, which blocks startup until someone answers, so a development build
// keeps its secrets in a file only the user can read. A production build
// has a stable identity and uses the Keychain.
func useKeychain() bool {
	if !keychainSet {
		keychain = !mygo.IsDev()
		keychainSet = true
	}
	return keychain
}

func secretsPath() (string, error) {
	dir, err := mygo.App.Path(mygo.PathUserData)
	if err != nil {
		return "", err
	}
	return filepath.Join(dir, "secrets.json"), nil
}

func fileSecrets() (map[string]string, error) {
	path, err := secretsPath()
	if err != nil {
		return nil, err
	}
	data, err := os.ReadFile(path)
	if errors.Is(err, os.ErrNotExist) {
		return map[string]string{}, nil
	}
	if err != nil {
		return nil, err
	}
	secrets := map[string]string{}
	if err := json.Unmarshal(data, &secrets); err != nil {
		return nil, fmt.Errorf("%s: %w", path, err)
	}
	return secrets, nil
}

func writeFileSecrets(secrets map[string]string) error {
	path, err := secretsPath()
	if err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(path), 0o700); err != nil {
		return err
	}
	data, err := json.MarshalIndent(secrets, "", "  ")
	if err != nil {
		return err
	}
	return os.WriteFile(path, append(data, '\n'), 0o600)
}

// TokenSecret returns the signing root shared by mcp-server and
// auth-server, creating it on first use. The server refuses to start
// without at least 32 bytes, so this is the one secret the app must own.
func TokenSecret() (string, error) {
	secret, err := Secret(SecretToken)
	if err != nil {
		return "", err
	}
	if len(secret) >= minimumSecretBytes {
		return secret, nil
	}
	buf := make([]byte, tokenSecretBytes)
	if _, err := rand.Read(buf); err != nil {
		return "", err
	}
	secret = hex.EncodeToString(buf)
	if err := SetSecret(SecretToken, secret); err != nil {
		return "", err
	}
	return secret, nil
}

// RandomSecret returns a new random secret, hex encoded so that it needs
// no escaping in a PostgreSQL connection string.
func RandomSecret() (string, error) {
	buf := make([]byte, tokenSecretBytes)
	if _, err := rand.Read(buf); err != nil {
		return "", err
	}
	return hex.EncodeToString(buf), nil
}

// ConsolePassword returns the bootstrap account's password, creating it
// on first use.
//
// The account console is where a human confirms charter changes and
// manages agents; without a password the bootstrap account cannot be
// signed into, so the app makes one rather than leave the console
// unreachable. It is never shown in the app: the console is signed into
// by the user in a browser, and a password on screen would leak it.
func ConsolePassword() (string, error) {
	password, err := Secret(SecretConsolePassword)
	if err != nil {
		return "", err
	}
	if len(password) >= minimumSecretBytes {
		return password, nil
	}
	password, err = RandomSecret()
	if err != nil {
		return "", err
	}
	if err := SetSecret(SecretConsolePassword, password); err != nil {
		return "", fmt.Errorf("保存控制台口令失败: %w", err)
	}
	return password, nil
}
