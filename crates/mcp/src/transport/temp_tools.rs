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

#[derive(Default)]
pub struct SessionTempToolRegistry {
    sessions: RwLock<HashMap<String, Vec<TempToolEntry>>>,
}

impl SessionTempToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    fn purge_locked(list: &mut Vec<TempToolEntry>, now: DateTime<Utc>) {
        list.retain(|e| e.expires_at > now && e.remaining_calls > 0);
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
        Ok(entry)
    }

    /// 列举当前会话存活的临时工具
    pub fn list(&self, session_key: &str) -> Vec<TempToolEntry> {
        let now = Utc::now();
        let mut guard = self.sessions.write().unwrap();
        let Some(list) = guard.get_mut(session_key) else {
            return Vec::new();
        };
        Self::purge_locked(list, now);
        list.clone()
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
