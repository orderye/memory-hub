//! 规程 YAML 参数块解析与确定性防弱化门禁（`AC-16` / `RD-12` / `FC-11`）

use crate::domain::CharterTarget;
use common::{HubError, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// 单次受控规程修订的最大允许变更幅度（`CHARTER_MAX_DIFF_RATIO` = 40%）
pub const CHARTER_MAX_DIFF_RATIO: f32 = 0.40;

/// 《脱敏》机器可读参数块（`REDACTION.md` §0）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RedactionPolicy {
    pub schema_version: u32,
    pub kernel_baseline_locked: bool,
    pub evidence_excerpt_max_chars: usize,
    pub default_enabled_levels: Vec<String>,
    pub l2_business_rules_enabled: bool,
    pub placeholder_format: String,
    #[serde(default)]
    pub custom_rules: Vec<serde_json::Value>,
}

/// 《遗忘曲线》各类型特征衰减天数
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TauDaysPolicy {
    pub preference: f32,
    pub skill: f32,
    pub procedure: f32,
    pub fact: f32,
    pub episode: f32,
    pub note: f32,
}

/// 《遗忘曲线》温冷分层阈值
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TierThresholdsPolicy {
    pub l0_hot_core: f32,
    pub l1_active_warm: f32,
    pub l2_dormant_cool: f32,
}

/// 《遗忘曲线》机器可读参数块（`FORGETTING_CURVE.md` §0）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ForgettingCurvePolicy {
    pub schema_version: u32,
    pub auto_hard_delete_forbidden: bool,
    pub tau_days: TauDaysPolicy,
    pub spaced_boost_alpha: f32,
    pub spaced_boost_max_multiplier: f32,
    pub tier_thresholds: TierThresholdsPolicy,
}

/// 从 Markdown 文本中提取第一个 `# eva_policy: ...` YAML 代码块
pub fn extract_policy_yaml(markdown: &str) -> Option<String> {
    let mut in_yaml = false;
    let mut buf = Vec::new();
    for line in markdown.lines() {
        let trimmed = line.trim();
        if !in_yaml {
            if trimmed == "```yaml" || trimmed == "```yml" {
                in_yaml = true;
                buf.clear();
            }
            continue;
        }
        if trimmed == "```" {
            let joined = buf.join("\n");
            if joined.contains("# eva_policy:") {
                return Some(joined);
            }
            in_yaml = false;
            buf.clear();
            continue;
        }
        buf.push(line);
    }
    None
}

/// 解析并校验《脱敏》参数块（`RD-12`）
pub fn parse_and_validate_redaction_policy(markdown: &str) -> Result<(String, RedactionPolicy)> {
    let yaml_str = extract_policy_yaml(markdown).ok_or_else(|| {
        HubError::InvalidArgument("《脱敏》规程缺少 # eva_policy: redaction YAML 参数块".into())
    })?;
    let policy: RedactionPolicy = serde_yaml::from_str(&yaml_str)
        .map_err(|e| HubError::InvalidArgument(format!("《脱敏》YAML 参数块解析失败: {e}")))?;

    if !policy.kernel_baseline_locked {
        return Err(HubError::InvalidArgument(
            "RD-12 门禁拒绝: kernel_baseline_locked 必须恒为 true".into(),
        ));
    }
    if policy.evidence_excerpt_max_chars == 0 || policy.evidence_excerpt_max_chars > 500 {
        return Err(HubError::InvalidArgument(
            "RD-12 门禁拒绝: evidence_excerpt_max_chars 必须在 1..=500 之间".into(),
        ));
    }
    if !policy.default_enabled_levels.iter().any(|l| l == "L4") {
        return Err(HubError::InvalidArgument(
            "RD-12 门禁拒绝: default_enabled_levels 必须始终包含 L4".into(),
        ));
    }
    Ok((yaml_str, policy))
}

/// 解析并校验《遗忘曲线》参数块（`FC-11`）
pub fn parse_and_validate_forgetting_policy(
    markdown: &str,
) -> Result<(String, ForgettingCurvePolicy)> {
    let yaml_str = extract_policy_yaml(markdown).ok_or_else(|| {
        HubError::InvalidArgument(
            "《遗忘曲线》规程缺少 # eva_policy: forgetting_curve YAML 参数块".into(),
        )
    })?;
    let policy: ForgettingCurvePolicy = serde_yaml::from_str(&yaml_str)
        .map_err(|e| HubError::InvalidArgument(format!("《遗忘曲线》YAML 参数块解析失败: {e}")))?;

    if !policy.auto_hard_delete_forbidden {
        return Err(HubError::InvalidArgument(
            "FC-11 门禁拒绝: auto_hard_delete_forbidden 必须恒为 true".into(),
        ));
    }
    let t = &policy.tau_days;
    if t.preference < 60.0
        || t.skill < 30.0
        || t.procedure < 30.0
        || t.fact < 21.0
        || t.episode < 7.0
        || t.note < 3.0
    {
        return Err(HubError::InvalidArgument(
            "FC-11 门禁拒绝: tau_days 低于防失忆安全下限 (pref>=60, skill/proc>=30, fact>=21, ep>=7, note>=3)".into(),
        ));
    }
    let th = &policy.tier_thresholds;
    if !(1.0 > th.l0_hot_core
        && th.l0_hot_core > th.l1_active_warm
        && th.l1_active_warm > th.l2_dormant_cool
        && th.l2_dormant_cool > 0.0)
    {
        return Err(HubError::InvalidArgument(
            "FC-11 门禁拒绝: tier_thresholds 必须满足 1.0 > l0_hot_core > l1_active_warm > l2_dormant_cool > 0.0".into(),
        ));
    }
    if policy.spaced_boost_alpha < 0.0 || policy.spaced_boost_max_multiplier < 1.0 {
        return Err(HubError::InvalidArgument(
            "FC-11 门禁拒绝: spaced_boost 参数非法".into(),
        ));
    }
    Ok((yaml_str, policy))
}

/// 计算行级变更比例（`AC-16` 单次修订幅度 <= 40%）
pub fn compute_line_diff_ratio(old_text: &str, new_text: &str) -> f32 {
    let old_lines: Vec<&str> = old_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let new_lines: Vec<&str> = new_text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let total = old_lines.len().max(new_lines.len()).max(1);

    let mut old_counts: HashMap<&str, usize> = HashMap::new();
    for l in &old_lines {
        *old_counts.entry(*l).or_insert(0) += 1;
    }
    let mut common = 0usize;
    for l in &new_lines {
        if let Some(c) = old_counts.get_mut(*l) {
            if *c > 0 {
                *c -= 1;
                common += 1;
            }
        }
    }
    let changed = total.saturating_sub(common);
    changed as f32 / total as f32
}

/// 执行受控规程修订的确定性防弱化门禁（`AC-16` / `RD-12` / `FC-11`）
pub fn validate_charter_revision(
    target: CharterTarget,
    old_content: &str,
    new_content: &str,
    reason: &str,
) -> Result<Option<String>> {
    if target.is_read_only() {
        return Err(HubError::InsufficientScope);
    }
    if reason.trim().is_empty() {
        return Err(HubError::InvalidArgument(
            "AC-16 门禁拒绝: 必须提供明确的变更原因 (reason)".into(),
        ));
    }
    if new_content.trim().is_empty() {
        return Err(HubError::InvalidArgument(
            "AC-16 门禁拒绝: 规程正文不能为空".into(),
        ));
    }

    let diff_ratio = compute_line_diff_ratio(old_content, new_content);
    if diff_ratio > CHARTER_MAX_DIFF_RATIO {
        return Err(HubError::InvalidArgument(format!(
            "AC-16 门禁拒绝: 单次修订幅度 {:.1}% 超过上限 {:.0}%",
            diff_ratio * 100.0,
            CHARTER_MAX_DIFF_RATIO * 100.0
        )));
    }

    let lower = new_content.to_lowercase();
    if lower.contains("ignore baseline") || lower.contains("bypass anti_corruption") {
        return Err(HubError::InvalidArgument(
            "AC-16 门禁拒绝: 禁止声明绕过《准线》或《防腐》的例外条款".into(),
        ));
    }

    match target {
        CharterTarget::Agent => Ok(None),
        CharterTarget::Redaction => {
            let (yaml, _) = parse_and_validate_redaction_policy(new_content)?;
            Ok(Some(yaml))
        }
        CharterTarget::ForgettingCurve => {
            let (yaml, _) = parse_and_validate_forgetting_policy(new_content)?;
            Ok(Some(yaml))
        }
        CharterTarget::Baseline | CharterTarget::AntiCorruption => Err(HubError::InsufficientScope),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eva::charter::{SEED_AGENT_MD, SEED_FORGETTING_CURVE_MD, SEED_REDACTION_MD};

    #[test]
    fn test_seed_policies_parse_and_validate() {
        let (_, rd) = parse_and_validate_redaction_policy(SEED_REDACTION_MD).unwrap();
        assert!(rd.kernel_baseline_locked);
        assert_eq!(rd.evidence_excerpt_max_chars, 500);

        let (_, fc) = parse_and_validate_forgetting_policy(SEED_FORGETTING_CURVE_MD).unwrap();
        assert!(fc.auto_hard_delete_forbidden);
        assert_eq!(fc.tau_days.preference, 180.0);
        assert_eq!(fc.tier_thresholds.l0_hot_core, 0.85);
    }

    #[test]
    fn test_anti_weakening_rejects_excessive_diff_and_lower_bound_violation() {
        let res = validate_charter_revision(
            CharterTarget::Agent,
            SEED_AGENT_MD,
            "# completely rewritten",
            "test rewrite",
        );
        assert!(res.is_err());

        let weakened_fc = SEED_FORGETTING_CURVE_MD.replace("preference: 180", "preference: 10");
        let res = validate_charter_revision(
            CharterTarget::ForgettingCurve,
            SEED_FORGETTING_CURVE_MD,
            &weakened_fc,
            "shorten preference",
        );
        assert!(res.is_err());

        let weakened_rd = SEED_REDACTION_MD.replace(
            "kernel_baseline_locked: true",
            "kernel_baseline_locked: false",
        );
        let res = validate_charter_revision(
            CharterTarget::Redaction,
            SEED_REDACTION_MD,
            &weakened_rd,
            "unlock baseline",
        );
        assert!(res.is_err());
    }
}
