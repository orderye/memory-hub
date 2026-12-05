//! 会话级内存临时工具注册表（不落库，TTL/次数耗尽/断开即毁）

use chrono::{DateTime, Duration, Utc};
use common::{HubError, Result};
use mem_core::{
    PipelineDef, TEMP_TOOL_DEFAULT_TTL_MIN, TEMP_TOOL_HARD_TTL_MIN,
    TEMP_TOOL_MAX_ACTIVE_PER_SESSION, TEMP_TOOL_MAX_CALLS,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::RwLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TempToolEntry {
    pub def: PipelineDef,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub remaining_calls: u32,
    pub total_calls: u32,
}

/// 单个进程同时保留的会话数上限（防止"每个 agent 一个会话"无限增长）
pub const MAX_TRACKED_SESSIONS: usize = 4096;

#[derive(Default)]
pub struct SessionTempToolRegistry {
    sessions: RwLock<HashMap<String, Vec<TempToolEntry>>>,
    /// `account:工具名` → 创建次数（`AC-11` 转正提示的唯一输入；仅进程内）
    usage: RwLock<HashMap<String, u32>>,
}

impl SessionTempToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn purge_locked(list: &mut Vec<TempToolEntry>, now: DateTime<Utc>) {
        list.retain(|e| e.expires_at > now && e.remaining_calls > 0);
    }

    /// 全局清扫：丢掉所有已空的会话，避免键只增不删
    fn sweep_locked(sessions: &mut HashMap<String, Vec<TempToolEntry>>, now: DateTime<Utc>) {
        sessions.retain(|_, list| {
            Self::purge_locked(list, now);
            !list.is_empty()
        });
    }

    /// 在当前会话注册一个临时工具
    pub fn create(
        &self,
        session_key: &str,
        def: PipelineDef,
        ttl_minutes: Option<u64>,
        max_calls: Option<u32>,
    ) -> Result<TempToolEntry> {
        let now = Utc::now();
        let ttl = ttl_minutes
            .unwrap_or(TEMP_TOOL_DEFAULT_TTL_MIN)
            .clamp(1, TEMP_TOOL_HARD_TTL_MIN);
        let calls = max_calls
            .unwrap_or(TEMP_TOOL_MAX_CALLS)
            .clamp(1, TEMP_TOOL_MAX_CALLS);

        let mut guard = self.sessions.write().unwrap();
        Self::sweep_locked(&mut guard, now);
        if !guard.contains_key(session_key) && guard.len() >= MAX_TRACKED_SESSIONS {
            return Err(HubError::InvalidArgument(format!(
                "AC-11 拒绝: 本实例跟踪的会话数已达上限 ({MAX_TRACKED_SESSIONS})"
            )));
        }
        let list = guard.entry(session_key.to_string()).or_default();
        Self::purge_locked(list, now);

        if list.len() >= TEMP_TOOL_MAX_ACTIVE_PER_SESSION {
            return Err(HubError::InvalidArgument(format!(
                "AC-11 拒绝: 单会话同时存活的临时工具已达上限 ({TEMP_TOOL_MAX_ACTIVE_PER_SESSION})"
            )));
        }
        if list.iter().any(|e| e.def.name == def.name) {
            return Err(HubError::Conflict);
        }

        let entry = TempToolEntry {
            def,
            created_at: now,
            expires_at: now + Duration::minutes(ttl as i64),
            remaining_calls: calls,
            total_calls: 0,
        };
        list.push(entry.clone());
        let account = session_key.split(':').next().unwrap_or(session_key);
        *self
            .usage
            .write()
            .unwrap()
            .entry(format!("{account}:{}", entry.def.name))
            .or_insert(0) += 1;
        Ok(entry)
    }

    /// `AC-11`：同一账户反复创建同名临时工具时，提示走常态工具提案流程
    pub fn promotion_hint(&self, session_key: &str, name: &str) -> Option<String> {
        let account = session_key.split(':').next().unwrap_or(session_key);
        let count = self
            .usage
            .read()
            .unwrap()
            .get(&format!("{account}:{name}"))
            .copied()
            .unwrap_or(0);
        (count >= 2).then(|| {
            format!(
                "AC-11 转正建议: `{name}` 已在该账户创建 {count} 次；\
                 若跨会话复用，请走 eva_tool_standing_submit 提交常态工具提案"
            )
        })
    }

    /// 列举当前会话存活的临时工具
    pub fn list(&self, session_key: &str) -> Vec<TempToolEntry> {
        let now = Utc::now();
        let mut guard = self.sessions.write().unwrap();
        Self::sweep_locked(&mut guard, now);
        guard.get(session_key).cloned().unwrap_or_default()
    }

    /// 主动销毁指定临时工具
    pub fn dispose(&self, session_key: &str, name: &str) -> bool {
        let now = Utc::now();
        let mut guard = self.sessions.write().unwrap();
        let Some(list) = guard.get_mut(session_key) else {
            return false;
        };
        Self::purge_locked(list, now);
        let before = list.len();
        list.retain(|e| e.def.name != name);
        list.len() < before
    }

    /// 占用一次调用配额并取出定义（若调用次数归零则自动移除）
    pub fn take_call(&self, session_key: &str, name: &str) -> Option<PipelineDef> {
        let now = Utc::now();
        let mut guard = self.sessions.write().unwrap();
        let list = guard.get_mut(session_key)?;
        Self::purge_locked(list, now);
        let idx = list.iter().position(|e| e.def.name == name)?;
        list[idx].remaining_calls = list[idx].remaining_calls.saturating_sub(1);
        list[idx].total_calls += 1;
        let def = list[idx].def.clone();
        if list[idx].remaining_calls == 0 {
            list.remove(idx);
        }
        Some(def)
    }

    /// 断开会话时清除全部临时工具
    pub fn clear_session(&self, session_key: &str) {
        self.sessions.write().unwrap().remove(session_key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn def(name: &str) -> PipelineDef {
        PipelineDef {
            name: name.into(),
            description: "d".into(),
            version: "1.0.0".into(),
            input_schema: json!({"type": "object"}),
            steps: vec![mem_core::PipelineStep::Call {
                id: "s1".into(),
                call: "memory_list".into(),
                args: json!({}),
            }],
            output: json!(null),
        }
    }

    /// `AC-11`：同一账户重复创建同名临时工具时给出转正建议
    #[test]
    fn test_promotion_hint_after_repeat_create() {
        let reg = SessionTempToolRegistry::new();
        reg.create("acct:s1", def("tmp_x"), None, None).unwrap();
        assert!(reg.promotion_hint("acct:s1", "tmp_x").is_none());
        reg.create("acct:s2", def("tmp_x"), None, None).unwrap();
        let hint = reg.promotion_hint("acct:s2", "tmp_x").unwrap();
        assert!(hint.contains("转正建议"));
    }

    /// 会话表有界：过期会话在清扫后不再占位
    #[test]
    fn test_registry_sweeps_expired_sessions() {
        let reg = SessionTempToolRegistry::new();
        reg.create("acct:s1", def("tmp_a"), Some(1), None).unwrap();
        // 手动把条目改成过期
        {
            let mut g = reg.sessions.write().unwrap();
            for list in g.values_mut() {
                for e in list.iter_mut() {
                    e.expires_at = Utc::now() - Duration::minutes(1);
                }
            }
        }
        assert!(reg.list("acct:s1").is_empty());
        assert!(reg.sessions.read().unwrap().is_empty(), "空会话必须被清扫");
    }
}
