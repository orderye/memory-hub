//! 《遗忘曲线》保持权重与 L0-L3 温冷分层计算（仅用于路由，不叠加到排序打分）

use crate::algorithm::layer_prior;
use crate::domain::{MemoryEntry, MemoryKind, MemoryStatus, RetentionTier};
use crate::eva::policy::ForgettingCurvePolicy;
use chrono::{DateTime, Utc};

/// 按《遗忘曲线》`FC-04` 计算保持强度 $W(t) \in [0.0, 1.0]$ 与温冷分层
pub fn evaluate_retention(
    entry: &MemoryEntry,
    policy: &ForgettingCurvePolicy,
    now: DateTime<Utc>,
) -> (f32, RetentionTier) {
    // 已归档或已合并条目直接沉入 L3
    if matches!(entry.status, MemoryStatus::Archived | MemoryStatus::Merged) {
        return (0.0, RetentionTier::L3);
    }
    // 已过期条目下沉至 L2
    if entry.is_superseded_or_expired(now) {
        return (0.20, RetentionTier::L2);
    }
    // 常驻豁免：pinned 或活跃 Identity/Schema
    if entry.pinned
        || matches!(
            entry.layer,
            Some(crate::domain::CognitiveLayer::Identity)
                | Some(crate::domain::CognitiveLayer::Schema)
        )
    {
        return (1.0, RetentionTier::L0);
    }

    let tau_kind = match entry.kind {
        MemoryKind::Preference => policy.tau_days.preference,
        MemoryKind::Skill => policy.tau_days.skill,
        MemoryKind::Procedure => policy.tau_days.procedure,
        MemoryKind::Fact => policy.tau_days.fact,
        MemoryKind::Episode => policy.tau_days.episode,
        MemoryKind::Note => policy.tau_days.note,
    };

    let boost = 1.0 + policy.spaced_boost_alpha * (1.0 + entry.spaced_access_count as f32).ln();
    let tau_eff = (tau_kind * boost).min(policy.spaced_boost_max_multiplier * tau_kind);

    let ref_time = entry
        .last_accessed_at
        .map(|a| {
            if a > entry.updated_at {
                a
            } else {
                entry.updated_at
            }
        })
        .unwrap_or(entry.updated_at);
    let delta_days = ((now - ref_time).num_seconds().max(0) as f32) / 86_400.0;

    let r_t = (-delta_days / tau_eff.max(1.0)).exp();
    let p_layer = layer_prior(entry.layer);
    let weight = (r_t * (0.5 + 0.5 * p_layer)).clamp(0.0, 1.0);

    let tier = classify_tier(weight, policy);
    (weight, tier)
}

/// 根据阈值划分 L0-L3
pub fn classify_tier(weight: f32, policy: &ForgettingCurvePolicy) -> RetentionTier {
    let th = &policy.tier_thresholds;
    if weight >= th.l0_hot_core {
        RetentionTier::L0
    } else if weight >= th.l1_active_warm {
        RetentionTier::L1
    } else if weight >= th.l2_dormant_cool {
        RetentionTier::L2
    } else {
        RetentionTier::L3
    }
}
