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
    // 常驻豁免（`FC-05.1`）：
    // 1. 显式 pinned；
    // 2. 活跃的 Identity / Schema（结构性认知，不该随时间下沉）；
    // 3. 尚未到期且未完成的活跃 Intention——待办事项沉到冷层等于"忘掉要做的事"。
    //    此前只判了前两类，Intention 会按 Episode 级 τ 衰减，几天后退出首跳检索池。
    if entry.pinned
        || matches!(
            entry.layer,
            Some(crate::domain::CognitiveLayer::Identity)
                | Some(crate::domain::CognitiveLayer::Schema)
        )
        || (matches!(entry.layer, Some(crate::domain::CognitiveLayer::Intention))
            && entry.status == MemoryStatus::Active
            && entry.expires_at.is_none_or(|e| e > now))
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

/// 本次访问是否算一次"跨天有效唤醒"（`FC-04`：同一自然日内多次读取只计 1 次）。
///
/// 按 UTC 自然日比较：同一天内的重复命中不再抬高 `spaced_access_count`，
/// 否则刷屏式的重复检索会把 `τ_eff` 无限放大，间隔重复失去意义。
pub fn access_counts_as_new_day(
    last_accessed_at: Option<DateTime<Utc>>,
    at: DateTime<Utc>,
) -> bool {
    match last_accessed_at {
        None => true,
        Some(prev) => prev.date_naive() < at.date_naive(),
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{CognitiveLayer, MemoryEntry, MemoryKind, Provenance, RetentionTier};
    use chrono::Duration;
    use uuid::Uuid;

    fn policy() -> ForgettingCurvePolicy {
        crate::eva::policy::parse_and_validate_forgetting_policy(
            crate::eva::charter::SEED_FORGETTING_CURVE_MD,
        )
        .unwrap()
        .1
    }

    fn entry(kind: MemoryKind, days_old: i64) -> MemoryEntry {
        let now = Utc::now();
        MemoryEntry {
            id: Uuid::new_v4(),
            namespace: "acct/ns".into(),
            key: None,
            kind,
            content: "c".into(),
            tags: vec![],
            metadata: serde_json::json!({}),
            embedding: None,
            embedding_model: None,
            source_agent: "a".into(),
            confidence: 1.0,
            status: MemoryStatus::Active,
            version: 1,
            expires_at: None,
            merged_into: None,
            created_at: now - Duration::days(days_old),
            updated_at: now - Duration::days(days_old),
            scene: None,
            layer: None,
            valid_from: None,
            valid_until: None,
            occurred_at: None,
            provenance: Provenance::UserStated,
            pinned: false,
            last_accessed_at: None,
            spaced_access_count: 0,
            retention_tier: RetentionTier::L1,
        }
    }

    /// `FC-05.1`：活跃 Intention 常驻 L0，不随天数下沉
    #[test]
    fn test_active_intention_stays_in_l0() {
        let p = policy();
        let mut intention = entry(MemoryKind::Episode, 90);
        intention.layer = Some(CognitiveLayer::Intention);
        let (w, tier) = evaluate_retention(&intention, &p, Utc::now());
        assert_eq!(tier, RetentionTier::L0, "活跃 Intention 必须常驻 L0");
        assert!((w - 1.0).abs() < f32::EPSILON);

        // 已过期的 Intention 不再豁免
        let mut expired = intention.clone();
        expired.expires_at = Some(Utc::now() - Duration::days(1));
        let (_, tier) = evaluate_retention(&expired, &p, Utc::now());
        assert_ne!(tier, RetentionTier::L0, "过期 Intention 不再常驻");

        // 同层级的普通 Episode 会随时间下沉
        let episode = entry(MemoryKind::Episode, 90);
        let (_, tier) = evaluate_retention(&episode, &p, Utc::now());
        assert_ne!(tier, RetentionTier::L0);
    }

    /// `FC-04`：跨天命中延长半衰期
    #[test]
    fn test_spaced_access_extends_half_life() {
        let p = policy();
        let base = entry(MemoryKind::Fact, 30);
        let (w0, _) = evaluate_retention(&base, &p, Utc::now());

        let mut accessed = base.clone();
        accessed.spaced_access_count = 10;
        accessed.last_accessed_at = Some(Utc::now());
        let (w1, _) = evaluate_retention(&accessed, &p, Utc::now());
        assert!(w1 > w0, "被反复唤醒的记忆保持强度应更高：{w1} vs {w0}");
    }

    #[test]
    fn test_same_day_access_does_not_count() {
        let now = Utc::now();
        assert!(access_counts_as_new_day(None, now));
        assert!(!access_counts_as_new_day(
            Some(now),
            now + Duration::hours(1)
        ));
        assert!(access_counts_as_new_day(Some(now), now + Duration::days(1)));
    }
}
