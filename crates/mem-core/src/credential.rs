//! 凭证形态的**唯一**定义。
//!
//! 这个模块回答一个问题：**什么文本看起来像真实凭证？**
//!
//! 仓库里有两个消费方，语义不同但必须对"哪些形态算凭证"保持一致：
//!
//! 1. **写入闸门**（[`crate::domain::contains_sensitive_credentials`]）：
//!    候选记忆、经验、代码 diff 入库前整条拒绝；
//! 2. **证据脱敏**（[`crate::redaction::redact`]）：把命中的片段替换为
//!    `[已脱敏:凭证]` 后落库。
//!
//! 此前两边各维护一份厂商正则：脱敏侧有 Google API Key / JWT / 连接串口令，
//! 写入闸门没有——同一段内容会被"脱敏后保存"却不会在写入时被拒绝。
//! 本模块把**厂商形态**收敛为一处；两侧的策略性规则（赋值类阈值、Bearer
//! 长度）仍各自保留，因为"拒绝写入"与"脱敏后保留"本就是不同决策。
//!
//! 修改规则时只改这里；`tests` 会逐条验证写入闸门与脱敏都能识别。

use regex::RegexSet;
use std::sync::OnceLock;

/// 规则类别（脱敏占位符与统计用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialKind {
    /// API Token / 口令等
    Credential,
    /// PEM 私钥块
    PrivateKey,
}

/// 一条凭证形态规则。
#[derive(Debug, Clone, Copy)]
pub struct CredentialPattern {
    /// 人类可读名称（用于文档与失败信息，不含密钥样本）
    pub name: &'static str,
    /// 正则；捕获组 1（或 `group` 指定的组）是**值本身**，供脱敏只替换值
    pub pattern: &'static str,
    /// 脱敏时替换哪个捕获组；`None` 表示替换整个匹配
    pub group: Option<usize>,
    /// 规则类别
    pub kind: CredentialKind,
}

/// 厂商形态凭证的唯一清单。
///
/// 约束：
/// - 左侧一律用 `(?:^|[^A-Za-z0-9_])` 而不是 `\b`：CJK 文本里 `\b` 不可靠，
///   且 `task-1` 这类普通词的 `sk-` 子串不得被误判；
/// - 长度下界取"足以被当成真凭证"的保守值，宁可少拦也不误伤正常业务文本；
/// - 模式文本本身不得包含可被 secret scanning 命中的连续密钥字面量。
pub const CREDENTIAL_PATTERNS: &[CredentialPattern] = &[
    // ===== 私钥块（整块替换，含 BEGIN/END 之间的全部内容）=====
    CredentialPattern {
        name: "PEM private key",
        pattern: r"(?is)-----BEGIN[A-Z ]*PRIVATE KEY-----.*?-----END[A-Z ]*PRIVATE KEY-----",
        group: None,
        kind: CredentialKind::PrivateKey,
    },
    // ===== 厂商令牌 =====
    // OpenAI 及兼容厂商：sk- / rk- / pk-，含 sk-proj-、sk_live_、sk_test_
    CredentialPattern {
        name: "OpenAI-compatible key",
        pattern: r"(?:^|[^A-Za-z0-9_])((?:sk|rk|pk)[-_](?:live[-_]|test[-_]|proj[-_])?[A-Za-z0-9_\-]{16,})",
        group: Some(1),
        kind: CredentialKind::Credential,
    },
    // GitHub token 全家族（classic / OAuth / user / server / refresh）
    CredentialPattern {
        name: "GitHub token",
        pattern: r"(?:^|[^A-Za-z0-9_])((?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{16,})",
        group: Some(1),
        kind: CredentialKind::Credential,
    },
    // GitHub fine-grained PAT
    CredentialPattern {
        name: "GitHub fine-grained PAT",
        pattern: r"(?:^|[^A-Za-z0-9_])(github_pat_[A-Za-z0-9_]{16,})",
        group: Some(1),
        kind: CredentialKind::Credential,
    },
    // GitLab PAT
    CredentialPattern {
        name: "GitLab PAT",
        pattern: r"(?:^|[^A-Za-z0-9_])(glpat-[A-Za-z0-9_\-]{16,})",
        group: Some(1),
        kind: CredentialKind::Credential,
    },
    // Slack token。长度下界取 16：真实 Slack token 远长于此；
    // 10–15 位的短串更像示例占位符，不作为凭证拦截。
    CredentialPattern {
        name: "Slack token",
        pattern: r"(?:^|[^A-Za-z0-9_])(xox[baprse]-[A-Za-z0-9\-]{16,})",
        group: Some(1),
        kind: CredentialKind::Credential,
    },
    // AWS Access Key ID
    CredentialPattern {
        name: "AWS access key id",
        pattern: r"(?:^|[^A-Za-z0-9_])((?:AKIA|ASIA)[0-9A-Z]{16})",
        group: Some(1),
        kind: CredentialKind::Credential,
    },
    // Google API Key
    CredentialPattern {
        name: "Google API key",
        pattern: r"(?:^|[^A-Za-z0-9_])(AIza[0-9A-Za-z_\-]{35})",
        group: Some(1),
        kind: CredentialKind::Credential,
    },
    // JWT（三段 base64url）
    CredentialPattern {
        name: "JSON Web Token",
        pattern: r"(?:^|[^A-Za-z0-9_])(eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]*)",
        group: Some(1),
        kind: CredentialKind::Credential,
    },
    // 带口令的连接串：只替换口令部分，保留 scheme://user 与 @host
    CredentialPattern {
        name: "connection string password",
        pattern: r"([A-Za-z][A-Za-z0-9+.\-]*://[^\s:/@]+:)([^\s:/@]+)(@[^\s]+)",
        group: Some(2),
        kind: CredentialKind::Credential,
    },
];

/// 是否包含厂商形态凭证（写入闸门）。
pub fn contains_credential(text: &str) -> bool {
    static SET: OnceLock<RegexSet> = OnceLock::new();
    SET.get_or_init(|| {
        let patterns: Vec<&str> = CREDENTIAL_PATTERNS.iter().map(|p| p.pattern).collect();
        RegexSet::new(patterns).expect("凭证形态正则必须可编译")
    })
    .is_match(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::redaction::redact;

    /// 每个样本都必须同时被写入闸门与脱敏识别。
    /// 样本用 `concat!` 拆分：本仓库公开，源码中不得出现连续凭证字面量。
    fn samples() -> Vec<(&'static str, String)> {
        vec![
            (
                "OpenAI key",
                concat!("sk-", "1234567890abcdefgz").to_string(),
            ),
            (
                "OpenAI project key",
                concat!("sk-proj-", "1234567890abcdefgz").to_string(),
            ),
            (
                "GitHub token",
                concat!("ghp_", "1234567890abcdefgz").to_string(),
            ),
            (
                "GitHub PAT",
                concat!("github_pat_", "11ABCDEFG0abcdefghijklmnop").to_string(),
            ),
            (
                "GitLab PAT",
                concat!("glpat-", "abcdefghij1234567890").to_string(),
            ),
            (
                "Slack token",
                concat!("xoxb-", "123456789012abcdefghijkl").to_string(),
            ),
            ("AWS key", concat!("AKIA", "IOSFODNN7EXAMPLE").to_string()),
            (
                "Google key",
                concat!("AIza", "SyA1234567890abcdefghijklmnopqrstuv").to_string(),
            ),
            (
                "JWT",
                concat!(
                    "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9",
                    ".eyJzdWIiOiIxMjM0NTY3ODkwIn0",
                    ".dBjftJeZ4CVPmB92K27uhbUJU1p1r"
                )
                .to_string(),
            ),
            (
                "connection string",
                "postgres://app:sup3rs3cret@db.internal:5432/memory_hub".to_string(),
            ),
            (
                "PEM private key",
                "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA1234\nabcdef+/=\n-----END RSA PRIVATE KEY-----"
                    .to_string(),
            ),
        ]
    }

    #[test]
    fn every_vendor_pattern_is_blocked_and_redacted() {
        for (name, sample) in samples() {
            assert!(
                contains_credential(&sample),
                "{name} 必须被写入闸门识别: {sample}"
            );
            let out = redact(&sample);
            assert!(out.has_findings(), "{name} 必须被脱敏: {sample}");
            assert!(
                out.text.contains("[已脱敏"),
                "{name} 必须生成脱敏占位符: {}",
                out.text
            );
            match name {
                "PEM private key" => {
                    assert!(!out.text.contains("MIIEowIBAAKCAQEA1234"));
                    assert!(!out.text.contains("abcdef+/="));
                }
                "connection string" => {
                    assert!(
                        !out.text.contains("sup3rs3cret"),
                        "连接串口令不得残留: {}",
                        out.text
                    );
                }
                _ => assert!(
                    !out.text.contains(&sample),
                    "{name} 脱敏后不得保留原文: {}",
                    out.text
                ),
            }
        }
    }

    #[test]
    fn ordinary_business_text_is_not_flagged() {
        for text in [
            "完成 task-1",
            "这个 risk-2 问题已关闭",
            "desk-top 机器已下线",
            "OpenAI-compatible 接口的用法",
            "JWT 由三段 base64url 组成",
            "postgres://app@db.internal:5432/memory_hub",
        ] {
            assert!(!contains_credential(text), "不得误伤正常文本: {text}");
        }
    }
}
