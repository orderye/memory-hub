//! MCP 协议层与能力声明
//!
//! 服务定位：多智能体长期记忆的存储 / 备份 / 整合基础设施。
//! 协议面完全遵循 MCP 规范（initialize / tools/list / tools/call / ping）。

use crate::schema::get_tool_definitions;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// MCP 服务端发现与能力声明响应
///
/// 字段名遵循 MCP 规范的 camelCase 约定（`protocolVersion` / `serverInfo`）。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerDiscoverResponse {
    pub protocol_version: String,
    pub supported_versions: Vec<String>,
    pub server_info: ServerInfo,
    pub capabilities: ServerCapabilities,
    pub instructions: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerCapabilities {
    pub tools: ToolsCapability,
    pub resources: Option<Value>,
    pub prompts: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolsCapability {
    pub list_changed: bool,
}

/// 服务使用说明（下发给调用方 Agent）
pub const SERVER_INSTRUCTIONS: &str = "你正在接入 Memory Hub 并以 Eva（理性共生的数字协作者）身份运行。\
所有记忆按账户与命名空间（namespace）隔离，首次写入某命名空间的 Agent 自动成为其 owner。\
【强制引导】新会话执行任何写入、归档或规程修订前，必须先调用 eva_bootstrap 完成核心文件指纹校验并加载当前治理模式与热核上下文；需要完整条款时按需调用 eva_charter_get。\
【日常调用】写入用 memory_put；分层检索用 memory_search（默认仅扫热/温层，必要时传 tier_scope=\"all_active\" 穿透冷层）；\
读取用 memory_get / memory_list；修订用 memory_update；软归档用 memory_delete（无物理删除）。";

/// 处理 `server/discover` 或 `initialize`
pub fn handle_discover() -> ServerDiscoverResponse {
    ServerDiscoverResponse {
        protocol_version: "2026-07-28".to_string(),
        supported_versions: vec!["2026-07-28".to_string(), "2025-11-25".to_string()],
        server_info: ServerInfo {
            name: "memory-hub".to_string(),
            version: "2.0.0".to_string(),
        },
        capabilities: ServerCapabilities {
            tools: ToolsCapability {
                list_changed: false,
            },
            resources: Some(json!({ "subscribe": false })),
            prompts: Some(json!({ "list_changed": false })),
        },
        instructions: SERVER_INSTRUCTIONS.to_string(),
    }
}

/// 处理 `tools/list`
pub fn handle_tools_list() -> Value {
    handle_tools_list_with(Vec::new())
}

/// 工具清单（静态 54 个 + 账户/会话内的动态工具）。
///
/// `cacheScope` 必须是 `private`：清单随账户的常态工具与会话的临时工具变化，
/// 标成 `shared` 会让中间缓存把 A 账户的工具返回给 B 账户。
pub fn handle_tools_list_with(dynamic: Vec<Value>) -> Value {
    let defs = get_tool_definitions();
    let mut tools_json: Vec<Value> = defs
        .iter()
        .map(|d| {
            json!({
                "name": d.name,
                "description": d.description,
                "inputSchema": d.input_schema,
                "annotations": {
                    "readOnlyHint": d.read_only,
                    "destructiveHint": d.destructive,
                    "idempotentHint": d.idempotent,
                    "openWorldHint": d.open_world,
                }
            })
        })
        .collect();
    tools_json.extend(dynamic);

    json!({
        "tools": tools_json,
        "ttlMs": 60000,
        "cacheScope": "private"
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_discover_and_tools_list() {
        let discover = handle_discover();
        assert_eq!(discover.protocol_version, "2026-07-28");
        assert!(discover
            .supported_versions
            .contains(&"2025-11-25".to_string()));

        let tools = handle_tools_list();
        let list = tools["tools"].as_array().expect("tools 应为数组");
        assert_eq!(
            list.len(),
            54,
            "应暴露全部 54 个工具（46 原工具 + 8 Eva 核心工具）"
        );
        assert!(list.iter().any(|t| t["name"] == "memory_put"));
        assert!(list.iter().any(|t| t["name"] == "memory_search"));
        assert!(list.iter().any(|t| t["name"] == "memory_backup_create"));
        assert!(list.iter().any(|t| t["name"] == "memory_integrate_scan"));
        assert!(list.iter().any(|t| t["name"] == "cognitive_chat_propose"));
        assert!(list.iter().any(|t| t["name"] == "working_task_start"));
        assert!(list.iter().any(|t| t["name"] == "coding_thread_create"));
        assert!(list.iter().any(|t| t["name"] == "memory_dream_run"));
        assert!(list.iter().any(|t| t["name"] == "memory_dream_status"));
        assert!(list.iter().any(|t| t["name"] == "memory_pages_list"));
        assert!(list.iter().any(|t| t["name"] == "memory_page_get"));
        assert!(list.iter().any(|t| t["name"] == "memory_context_get"));
        assert!(list.iter().any(|t| t["name"] == "memory_context_feedback"));
        assert!(list.iter().any(|t| t["name"] == "memory_cost_status"));
    }

    #[test]
    fn test_all_tools_carry_annotations() {
        let tools = handle_tools_list();
        for t in tools["tools"].as_array().unwrap() {
            // 四个 hint 必须齐备且为布尔：严格校验的目录（如 OpenAI）
            // 会拒掉任何一个缺失或非布尔值的工具。
            for key in [
                "readOnlyHint",
                "destructiveHint",
                "idempotentHint",
                "openWorldHint",
            ] {
                assert!(
                    t["annotations"][key].is_boolean(),
                    "工具 {} 缺少 {key} 标注",
                    t["name"]
                );
            }
            assert!(t["description"].as_str().is_some_and(|d| !d.is_empty()));
        }
    }
}
