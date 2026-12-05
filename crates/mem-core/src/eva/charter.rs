//! Eva 核心文件集合（只读宪法编译期内嵌指纹 + 受控规程 v1 种子）

use crate::domain::CharterTarget;
use sha2::{Digest, Sha256};

pub const SEED_BASELINE_MD: &str = include_str!("../../../../docs/eva/BASELINE.md");
pub const SEED_ANTI_CORRUPTION_MD: &str = include_str!("../../../../docs/eva/ANTI_CORRUPTION.md");
pub const SEED_AGENT_MD: &str = include_str!("../../../../docs/eva/AGENT.md");
pub const SEED_REDACTION_MD: &str = include_str!("../../../../docs/eva/REDACTION.md");
pub const SEED_FORGETTING_CURVE_MD: &str = include_str!("../../../../docs/eva/FORGETTING_CURVE.md");

/// 人类审阅并确认过的宪法指纹（`BL-13` 的"人类主权"绊线）。
///
/// 这两份文件是只读宪法：修改它们必须经过仓库 PR 审阅，审阅后由人更新此处的 pin。
/// 下面的测试会比对内嵌正文的 SHA-256——改了宪法却忘了改 pin，测试立刻失败。
///
/// 历史教训：此前 `verify_read_only_integrity` 是"内嵌文本和自己比"，恒真、零信息量；
/// pin 的意义是让"人类确认过的版本"成为一个**可被机器检查的外部事实**。
pub const BASELINE_SHA256_PIN: &str =
    "35725d29054c2aec55aeb21141c5e652d55d04be6c151b6083b723065b538721";
pub const ANTI_CORRUPTION_SHA256_PIN: &str =
    "2f8e2712313c9b3623e60197bc6668fea65eb037e16843088f02b6b19933065f";

/// 当前二进制内嵌宪法集合的指纹（用于账户确认与变更检测）
pub fn constitution_fingerprint() -> String {
    format!(
        "{}:{}",
        sha256_hex(SEED_BASELINE_MD),
        sha256_hex(SEED_ANTI_CORRUPTION_MD)
    )
}

/// 引导响应中的摘要 token 预算上限（`ARCHITECTURE.md` 附录 A：`BOOTSTRAP_MAX_TOKENS`）
pub const BOOTSTRAP_MAX_TOKENS: usize = 2000;

/// 计算文本 SHA-256 十六进制指纹
pub fn sha256_hex(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hex::encode(hasher.finalize())
}

/// 读取编译期内嵌的种子文本
pub fn seed_content(target: CharterTarget) -> &'static str {
    match target {
        CharterTarget::Baseline => SEED_BASELINE_MD,
        CharterTarget::AntiCorruption => SEED_ANTI_CORRUPTION_MD,
        CharterTarget::Agent => SEED_AGENT_MD,
        CharterTarget::Redaction => SEED_REDACTION_MD,
        CharterTarget::ForgettingCurve => SEED_FORGETTING_CURVE_MD,
    }
}

/// 校验只读宪法（《准线》与《防腐》）内容是否与编译期内嵌指纹一致（`BL-13`）
pub fn verify_read_only_integrity(
    baseline_content: &str,
    anti_corruption_content: &str,
) -> std::result::Result<(String, String), String> {
    let expected_bl = sha256_hex(SEED_BASELINE_MD);
    let actual_bl = sha256_hex(baseline_content);
    if actual_bl != expected_bl {
        return Err(format!(
            "只读宪法 BASELINE.md 指纹不匹配: expected={expected_bl}, actual={actual_bl}"
        ));
    }

    let expected_ac = sha256_hex(SEED_ANTI_CORRUPTION_MD);
    let actual_ac = sha256_hex(anti_corruption_content);
    if actual_ac != expected_ac {
        return Err(format!(
            "只读宪法 ANTI_CORRUPTION.md 指纹不匹配: expected={expected_ac}, actual={actual_ac}"
        ));
    }

    Ok((actual_bl, actual_ac))
}

/// 抽取引导摘要（控制长度以适配 `BOOTSTRAP_MAX_TOKENS`）
pub fn summarize_for_bootstrap(content: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('#') || trimmed.starts_with("> **") || trimmed.starts_with("- **") {
            if out.chars().count() + trimmed.chars().count() + 1 > max_chars {
                break;
            }
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(trimmed);
        }
    }
    if out.is_empty() {
        out = content.chars().take(max_chars).collect();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `BL-13`：内嵌宪法必须与人类确认过的 pin 一致。
    /// 改 `docs/eva/{BASELINE,ANTI_CORRUPTION}.md` 而不改 pin，这里会红。
    #[test]
    fn test_embedded_constitution_matches_human_pin() {
        assert_eq!(
            sha256_hex(SEED_BASELINE_MD),
            BASELINE_SHA256_PIN,
            "《准线》已变更：请人工审阅后更新 BASELINE_SHA256_PIN"
        );
        assert_eq!(
            sha256_hex(SEED_ANTI_CORRUPTION_MD),
            ANTI_CORRUPTION_SHA256_PIN,
            "《防腐》已变更：请人工审阅后更新 ANTI_CORRUPTION_SHA256_PIN"
        );
    }

    #[test]
    fn test_read_only_integrity_passes_for_embedded_seeds() {
        let res = verify_read_only_integrity(SEED_BASELINE_MD, SEED_ANTI_CORRUPTION_MD);
        assert!(res.is_ok());
    }

    #[test]
    fn test_read_only_integrity_fails_closed_on_tamper() {
        let tampered = format!("{SEED_BASELINE_MD}\n<!-- tampered -->");
        let res = verify_read_only_integrity(&tampered, SEED_ANTI_CORRUPTION_MD);
        assert!(res.is_err());
    }
}
