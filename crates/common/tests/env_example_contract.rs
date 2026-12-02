//! `.env.example` 与 `AppConfig::from_env` 的配置清单一致性。
//!
//! 规则：**每一个会被 `common::config` 读取的环境变量，都必须能在
//! `.env.example` 中找到（生效行或注释掉的示例行）**。否则运维/Agent
//! 只能翻源码才知道有这个开关。
//!
//! 反向不强制：`.env.example` 里还有 docker-compose / auth-server / tokio
//! 等运行时变量，它们不由 `common::config` 读取。

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

fn is_env_name(s: &str) -> bool {
    s.len() >= 3
        && s.starts_with(|c: char| c.is_ascii_uppercase())
        && s.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

/// 提取 Rust 源码中形如 `"HUB_XXX"` 的字符串字面量。
fn quoted_env_names(source: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'"' {
            i += 1;
            continue;
        }
        let start = i + 1;
        let mut end = start;
        while end < bytes.len() && bytes[end] != b'"' {
            // 跳过转义引号
            if bytes[end] == b'\\' {
                end += 1;
            }
            end += 1;
        }
        if end <= bytes.len() {
            let text = &source[start..end];
            // 只收整段就是环境变量名的字面量
            if is_env_name(text) {
                out.insert(text.to_string());
            }
        }
        i = end.saturating_add(1);
    }
    out
}

/// 提取 `.env.example` 的键（允许 `# KEY=...` 注释形式的示例）。
fn example_keys(source: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for raw in source.lines() {
        let line = raw.trim();
        let line = line.strip_prefix('#').unwrap_or(line).trim();
        let Some((key, _)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if is_env_name(key) {
            out.insert(key.to_string());
        }
    }
    out
}

#[test]
fn every_config_env_var_is_discoverable_in_env_example() {
    let root = repo_root();
    let config = std::fs::read_to_string(root.join("crates/common/src/config.rs"))
        .expect("读取 config.rs 失败");
    let example =
        std::fs::read_to_string(root.join(".env.example")).expect("读取 .env.example 失败");

    let documented = example_keys(&example);
    let config_vars = quoted_env_names(&config);

    let missing: Vec<_> = config_vars
        .iter()
        .filter(|k| !documented.contains(*k))
        .cloned()
        .collect();
    assert!(
        missing.is_empty(),
        "以下环境变量会被 config.rs 读取，但 .env.example 中没有生效或注释示例：{missing:?}"
    );
}

#[test]
fn extractor_handles_commented_examples() {
    let keys = example_keys("HUB_A=1\n# HUB_B=2\n  # HUB_C =\n");
    assert!(keys.contains("HUB_A"));
    assert!(keys.contains("HUB_B"));
    assert!(keys.contains("HUB_C"));
}
