//! MCP 工具 JSON Schema 规范定义
//!
//! 54 个工具覆盖**存储**、**备份**、**整合**，认知记忆（Chat/Working/Coding）、
//! Agent 记忆集合治理，以及 Eva 核心引导/规程与动态工具治理。
//! 每个 schema 都关闭 `additionalProperties` 并给出边界约束——
//! 这是与调用方 Agent 的契约：schema 之外的字段一律拒绝。

use serde_json::{json, Value};

/// 从领域枚举生成 JSON Schema 的 `enum` 取值。
///
/// **唯一来源是 `mem-core` 的领域枚举**：新增/删除枚举值时 schema 自动跟随，
/// 不再维护 `KIND_ENUM` 之类的第二份字面量。`get_tool_definitions` 只构建一次，
/// 这里的 `Vec` 分配不会进入请求热路径。
fn domain_values<T>(all: &[T], as_str: fn(&T) -> &'static str) -> Vec<&'static str> {
    all.iter().map(as_str).collect()
}

fn scene_values() -> Vec<&'static str> {
    domain_values(mem_core::MemoryScene::all(), mem_core::MemoryScene::as_str)
}
fn layer_values() -> Vec<&'static str> {
    domain_values(
        mem_core::CognitiveLayer::all(),
        mem_core::CognitiveLayer::as_str,
    )
}
fn kind_values() -> Vec<&'static str> {
    domain_values(mem_core::MemoryKind::all(), mem_core::MemoryKind::as_str)
}
fn memory_status_values() -> Vec<&'static str> {
    domain_values(
        mem_core::MemoryStatus::all(),
        mem_core::MemoryStatus::as_str,
    )
}
fn experience_status_values() -> Vec<&'static str> {
    domain_values(
        mem_core::ExperienceStatus::all(),
        mem_core::ExperienceStatus::as_str,
    )
}
fn cognitive_status_values() -> Vec<&'static str> {
    domain_values(
        mem_core::CognitiveProposalStatus::all(),
        mem_core::CognitiveProposalStatus::as_str,
    )
}
fn restore_mode_values() -> Vec<&'static str> {
    domain_values(mem_core::RestoreMode::all(), mem_core::RestoreMode::as_str)
}
fn transition_values() -> Vec<&'static str> {
    domain_values(
        mem_core::ExperienceTransition::all(),
        mem_core::ExperienceTransition::as_str,
    )
}
fn terminal_task_status_values() -> Vec<&'static str> {
    domain_values(
        mem_core::TaskStatus::terminal(),
        mem_core::TaskStatus::as_str,
    )
}
fn page_status_values() -> Vec<&'static str> {
    domain_values(mem_core::PageStatus::all(), mem_core::PageStatus::as_str)
}
fn code_change_values() -> Vec<&'static str> {
    domain_values(
        mem_core::CodeChangeKind::all(),
        mem_core::CodeChangeKind::as_str,
    )
}
fn provenance_values() -> Vec<&'static str> {
    domain_values(mem_core::Provenance::all(), mem_core::Provenance::as_str)
}
fn tier_scope_values() -> Vec<&'static str> {
    domain_values(mem_core::TierScope::all(), mem_core::TierScope::as_str)
}
fn charter_target_values() -> Vec<&'static str> {
    domain_values(
        mem_core::CharterTarget::all(),
        mem_core::CharterTarget::as_str,
    )
}
fn mutable_charter_target_values() -> Vec<&'static str> {
    domain_values(
        mem_core::CharterTarget::mutable_targets(),
        mem_core::CharterTarget::as_str,
    )
}
fn consolidation_mode_values() -> Vec<&'static str> {
    common::ConsolidationMode::all()
        .iter()
        .map(|m| m.as_str())
        .collect()
}

/// 工具元数据与模式描述
pub struct ToolDefinition {
    pub name: &'static str,
    pub description: &'static str,
    pub read_only: bool,
    pub destructive: bool,
    pub idempotent: bool,
    /// 工具是否会与外部世界交互（网络调用、第三方系统等）。
    /// 本服务所有工具均只操作内部存储，因此一律为 false。
    pub open_world: bool,
    /// 声明的作用域（强类型：拼写错误在编译期失败，不会退化成“不校验”）
    pub required_scope: common::Scope,
    pub input_schema: Value,
}

/// 命名空间 schema 片段（全局复用）
fn ns_prop() -> Value {
    json!({
        "type": "string",
        "minLength": 1,
        "maxLength": 128,
        "pattern": "^[a-z0-9._*-]+$",
        "description": "记忆命名空间（小写字母/数字/-/_/./*）；首次写入方自动成为 owner"
    })
}

/// 记忆集合过滤器 schema（任务书 4.4）
fn collection_filter_schema() -> Value {
    json!({
        "type": "object",
        "required": ["namespaces"],
        "additionalProperties": false,
        "properties": {
            "namespaces": {
                "type": "array",
                "minItems": 1,
                "maxItems": 20,
                "items": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 128,
                    "pattern": "^[a-z0-9._-]+$"
                },
                "description": "显式命名空间列表；禁止 '*'（绑定不得成为全量授权）"
            },
            "scene": {
                "enum": scene_values(),
                "description": "记忆场景过滤（省略 = 不限）"
            },
            "layer": {
                "enum": layer_values(),
                "description": "认知层级过滤（省略 = 不限）"
            },
            "kinds": {
                "type": "array",
                "items": { "enum": kind_values() },
                "description": "记忆类型过滤（空 = 不限）"
            },
            "tags": {
                "type": "array",
                "items": { "type": "string", "minLength": 1, "maxLength": 128 },
                "description": "标签过滤（空 = 不限）"
            },
            "statuses": {
                "type": "array",
                "items": { "enum": memory_status_values() },
                "description": "记忆状态过滤（空 = 仅 active）"
            },
            "include_experiences": {
                "type": "boolean",
                "default": false,
                "description": "是否把 Working 经验纳入集合检索"
            },
            "experience_statuses": {
                "type": "array",
                "items": { "enum": experience_status_values() },
                "description": "经验状态过滤（空 = 默认可见状态）"
            }
        }
    })
}

use std::collections::HashMap;
use std::sync::OnceLock;

/// 全局缓存：54 个 ToolDefinition 仅构建一次
static TOOL_DEFINITIONS: OnceLock<Vec<ToolDefinition>> = OnceLock::new();

/// 全局缓存：工具名 → 作用域的快速查找表
pub(crate) static TOOL_SCOPE_MAP: OnceLock<HashMap<&'static str, common::Scope>> = OnceLock::new();

pub fn get_tool_definitions() -> &'static Vec<ToolDefinition> {
    TOOL_DEFINITIONS.get_or_init(|| {
        vec![
        // ===== 存储 =====
        ToolDefinition {
            name: "memory_put",
            description: "写入一条长期记忆。同一 namespace + key 已存在时为 upsert（内容修订，版本 +1）；未提供 key 则新建。首次写入某命名空间的 Agent 自动成为其 owner 并获得读写授权。",
            read_only: false,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "kind", "content"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "key": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 128,
                        "description": "业务去重键（命名空间内唯一）；提供后 put 走 upsert 语义"
                    },
                    "kind": { "enum": kind_values(), "description": "记忆分类" },
                    "content": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 8192,
                        "description": "记忆正文"
                    },
                    "tags": {
                        "type": "array",
                        "maxItems": 32,
                        "items": { "type": "string", "maxLength": 64 }
                    },
                    "metadata": {
                        "type": "object",
                        "description": "自定义元数据（jsonb），序列化后不超过 16KB"
                    },
                    "confidence": {
                        "type": "number",
                        "minimum": 0,
                        "maximum": 1,
                        "default": 1.0,
                        "description": "置信度，用于检索加权"
                    },
                    "ttl_seconds": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "生存秒数；0 或省略表示不过期。到期由 worker 自动归档"
                    },
                    "provenance": {
                        "type": "string",
                        "enum": provenance_values(),
                        "description": "来源可信度分级（user_stated / tool_verified / model_inferred）"
                    },
                    "pinned": {
                        "type": "boolean",
                        "description": "置顶豁免衰减标记（可选）"
                    },
                    "supersedes": {
                        "type": "string",
                        "format": "uuid",
                        "description": "显式取代的同命名空间旧记忆 ID（可选）：写入新记忆后封堵旧记忆有效期并建立 supersedes 关系；model_inferred 不可取代 user_stated/tool_verified"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "memory_get",
            description: "按 ID 或业务键读取一条记忆（返回脱敏后的条目，不含嵌入向量）。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["namespace"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "id": {
                        "type": "string",
                        "format": "uuid",
                        "description": "记忆条目 ID"
                    },
                    "key": {
                        "type": "string",
                        "maxLength": 128,
                        "description": "业务键（与 id 二选一）"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "memory_update",
            description: "修订一条记忆的部分字段（内容、分类、标签、元数据、置信度、过期时间）。每次修订版本 +1 并追加版本历史。",
            read_only: false,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "id"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "id": { "type": "string", "format": "uuid" },
                    "content": { "type": "string", "minLength": 1, "maxLength": 8192 },
                    "pinned": { "type": "boolean", "description": "置顶豁免衰减标记（可选）" },
                    "kind": { "enum": kind_values() },
                    "tags": {
                        "type": "array",
                        "maxItems": 32,
                        "items": { "type": "string", "maxLength": 64 }
                    },
                    "metadata": { "type": "object" },
                    "confidence": { "type": "number", "minimum": 0, "maximum": 1 },
                    "expires_in_seconds": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "重新设置过期：>0 秒后过期；0 清除过期；省略不变"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "memory_delete",
            description: "停止使用一条记忆：软删除（归档为 archived，保留全部历史与备份价值）。已归档条目不可重复删除。",
            read_only: false,
            destructive: true,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "id"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "id": { "type": "string", "format": "uuid" }
                }
            }),
        },
        ToolDefinition {
            name: "memory_search",
            description: "混合检索：关键词（FTS）+ 语义（向量）双路召回，五维加权融合后 MMR 多样性重排。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "collection": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 64,
                        "description": "记忆集合名（与 namespace 互斥）：按集合声明的命名空间与过滤条件检索，结果仍受实时 ACL 约束"
                    },
                    "query_text": {
                        "type": "string",
                        "maxLength": 2048,
                        "default": "",
                        "description": "自然语言查询；为空时退化为列表召回"
                    },
                    "kinds": {
                        "type": "array",
                        "maxItems": 6,
                        "items": { "enum": kind_values() }
                    },
                    "tags": {
                        "type": "array",
                        "maxItems": 32,
                        "items": { "type": "string", "maxLength": 64 },
                        "description": "标签筛选：条目必须包含全部给定标签（不参与相关性打分）"
                    },
                    "top_k": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "default": 10
                    },
                    "include_archived": {
                        "type": "boolean",
                        "default": false,
                        "description": "是否把已归档条目纳入候选"
                    },
                    "min_score": {
                        "type": "number",
                        "minimum": 0.0,
                        "maximum": 1.0,
                        "description": "最小综合相关性分阈值（可选）。省略时使用服务端默认阈值（默认拒绝阈值）；显式给出 0 表示关闭阈值、返回全部候选"
                    },
                    "scene": {
                        "type": "string",
                        "enum": scene_values(),
                        "description": "认知场景过滤（chat / working / coding，可选）"
                    },
                    "layer": {
                        "type": "string",
                        "enum": layer_values(),
                        "description": "认知层级过滤（可选）"
                    },
                    "valid_at": {
                        "type": "string",
                        "format": "date-time",
                        "description": "时间有效性断言：查询在特定时刻有效的事实（可选）"
                    },
                    "include_superseded": {
                        "type": "boolean",
                        "default": false,
                        "description": "是否包含已失效（superseded）的旧事实"
                    },
                    "tier_scope": {
                        "type": "string",
                        "enum": tier_scope_values(),
                        "description": "分层检索范围：hot_warm（默认，仅扫 L0+L1）| all_active（穿透 L2 冷层）"
                    },
                    "min_provenance": {
                        "type": "string",
                        "enum": provenance_values(),
                        "description": "最低来源可信度（AC-05）：trust 排序为 tool_verified > user_stated > model_inferred；传 user_stated 可排除纯推断内容"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "memory_list",
            description: "按条件列举记忆（游标分页）。按 updated_at desc + id desc 稳定排序。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["namespace"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "kinds": {
                        "type": "array",
                        "maxItems": 6,
                        "items": { "enum": kind_values() }
                    },
                    "statuses": {
                        "type": "array",
                        "maxItems": 3,
                        "items": { "enum": memory_status_values() },
                        "default": ["active", "archived"]
                    },
                    "tags": {
                        "type": "array",
                        "maxItems": 32,
                        "items": { "type": "string", "maxLength": 64 }
                    },
                    "source_agent": {
                        "type": "string",
                        "maxLength": 128,
                        "description": "按写入 Agent 过滤"
                    },
                    "text_contains": {
                        "type": "string",
                        "maxLength": 256,
                        "description": "内容子串过滤（不区分大小写）"
                    },
                    "cursor": {
                        "type": "string",
                        "description": "上一页返回的 nextCursor"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 200,
                        "default": 50
                    }
                }
            }),
        },
        ToolDefinition {
            name: "memory_stats",
            description: "命名空间统计：总量、各状态计数、按类型/Agent 分布、24 小时内到期数量。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["namespace"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop()
                }
            }),
        },
        ToolDefinition {
            name: "memory_history",
            description: "查询一条记忆的版本历史（每次内容修订追加一条，含变更类型与操作者）。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "id"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "id": { "type": "string", "format": "uuid" }
                }
            }),
        },
        ToolDefinition {
            name: "memory_namespaces_list",
            description: "列出当前账户内调用方可读取的命名空间，结果按名称稳定排序。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        },
        // ===== 备份 =====
        ToolDefinition {
            name: "memory_backup_create",
            description: "创建备份快照：某命名空间（或全量 `*`）内全部条目的不可变副本，带 SHA-256 校验和。",
            read_only: false,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Admin,
            input_schema: json!({
                "type": "object",
                "required": ["namespace"],
                "additionalProperties": false,
                "properties": {
                    "namespace": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 128,
                        "pattern": "^[a-z0-9._*-]+$",
                        "description": "目标命名空间；`*` 表示全量快照（需要通配读授权才能查看）"
                    },
                    "note": {
                        "type": "string",
                        "maxLength": 256,
                        "description": "备注（如变更原因）"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "memory_backup_list",
            description: "列举备份快照（仅返回调用方有权读取的命名空间；全量备份需通配读授权）。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Admin,
            input_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "namespace": {
                        "type": "string",
                        "maxLength": 128,
                        "description": "省略表示列出全部有权快照"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "memory_restore",
            description: "从快照恢复。dry_run 只预演差异；merge 合并（推荐）；replace 会先自动创建当前状态的安全备份再重建，但**必须人工确认**：本调用只把请求排进控制台审批队列并返回 approval_id，不执行任何写回。恢复前校验校验和，损坏即拒绝。",
            read_only: false,
            destructive: true,
            idempotent: false,
            open_world: false,
            required_scope: common::Scope::Admin,
            input_schema: json!({
                "type": "object",
                "required": ["backup_id"],
                "additionalProperties": false,
                "properties": {
                    "backup_id": { "type": "string", "format": "uuid" },
                    "mode": {
                        "enum": restore_mode_values(),
                        "default": "merge"
                    }
                }
            }),
        },
        // ===== 整合 =====
        ToolDefinition {
            name: "memory_integrate_scan",
            description: "扫描命名空间，识别多 Agent 写入产生的重复（高相似）与冲突（同 key 不同内容）并生成整合提案。已有 open 提案的组会自动跳过。",
            read_only: false,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["namespace"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "dry_run": {
                        "type": "boolean",
                        "default": false,
                        "description": "true = 只预演不落提案"
                    },
                    "sim_threshold": {
                        "type": "number",
                        "minimum": 0,
                        "maximum": 1,
                        "description": "覆盖默认重复判定阈值"
                    },
                    "mode": {
                        "enum": consolidation_mode_values(),
                        "description": "候选发现模式：rules=纯本地规则整合（默认，不调用向量服务）；hybrid=向量辅助整合。默认禁止逐请求覆盖，需服务端开启 HUB_CONSOLIDATION_ALLOW_MODE_OVERRIDE"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "memory_integration_list",
            description: "列举命名空间的整合提案（含成员条目、建议幸存者、状态）。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["namespace"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop()
                }
            }),
        },
        ToolDefinition {
            name: "memory_integration_resolve",
            description: "裁决一个整合提案：merge 保留幸存条目（其余成员标记 merged 并保留溯源），dismiss 保留分立。",
            read_only: false,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["proposal_id", "action"],
                "additionalProperties": false,
                "properties": {
                    "proposal_id": { "type": "string", "format": "uuid" },
                    "action": { "enum": ["merge", "dismiss"] },
                    "survivor_id": {
                        "type": "string",
                        "format": "uuid",
                        "description": "merge 时的幸存条目；省略用提案建议值，必须是提案成员"
                    },
                    "note": {
                        "type": "string",
                        "maxLength": 256,
                        "description": "裁决理由"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "memory_consolidate",
            description: "一键触发整合中枢全量整理（重复检测、语义与Key冲突检测、陈旧度评估与可选自动策略合并）。返回全量整合报告与健康度指标。",
            read_only: false,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["namespace"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "dry_run": {
                        "type": "boolean",
                        "default": false,
                        "description": "true = 只预演不落提案"
                    },
                    "sim_threshold": {
                        "type": "number",
                        "minimum": 0,
                        "maximum": 1,
                        "description": "覆盖默认重复判定阈值"
                    },
                    "auto_merge": {
                        "type": "boolean",
                        "default": false,
                        "description": "是否对高相似度重复自动合并"
                    },
                    "mode": {
                        "enum": consolidation_mode_values(),
                        "description": "候选发现模式：rules=纯本地规则整合（默认，不调用向量服务）；hybrid=向量辅助整合。默认禁止逐请求覆盖，需服务端开启 HUB_CONSOLIDATION_ALLOW_MODE_OVERRIDE"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "memory_consolidation_stats",
            description: "获取命名空间的记忆整合健康度统计指标（活跃条目数、重复组数、冲突组数、陈旧条目数、冗余率、冲突率与综合健康度评分）。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["namespace"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop()
                }
            }),
        },
        // ===== 命名空间共享 =====
        ToolDefinition {
            name: "memory_grant",
            description: "把命名空间的读/写权限授予另一个 Agent。仅命名空间 owner 可转授；本地代理（通配 ACL，仅 lite 档位的 stdio 会话）可转授本账户内任意命名空间。",
            read_only: false,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Admin,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "agent_id"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "agent_id": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 128,
                        "description": "被授权的 Agent 标识"
                    },
                    "can_read": { "type": "boolean", "default": true },
                    "can_write": { "type": "boolean", "default": false }
                }
            }),
        },
        ToolDefinition {
            name: "memory_revoke",
            description: "撤销某 Agent 对命名空间的访问授权。仅 owner 可操作；本地代理（通配 ACL，仅 lite 档位的 stdio 会话）可撤销本账户内任意命名空间的授权。",
            read_only: false,
            destructive: true,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Admin,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "agent_id"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "agent_id": { "type": "string", "minLength": 1, "maxLength": 128 }
                }
            }),
        },
        // ===== Agent 记忆集合（任务书 4.4）=====
        ToolDefinition {
            name: "memory_collection_upsert",
            description: "新建或更新 Agent 记忆集合（账户级配置）。集合只收窄候选范围，不授予任何权限；命名空间必须显式列出且禁止 '*'。",
            read_only: false,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Admin,
            input_schema: json!({
                "type": "object",
                "required": ["name", "filter"],
                "additionalProperties": false,
                "properties": {
                    "id": { "type": "string", "format": "uuid", "description": "更新既有集合时提供" },
                    "name": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 64,
                        "pattern": "^[a-z0-9._-]+$",
                        "description": "集合名（账户内唯一）"
                    },
                    "description": { "type": "string", "maxLength": 512 },
                    "filter": collection_filter_schema()
                }
            }),
        },
        ToolDefinition {
            name: "memory_collection_list",
            description: "列出当前账户的全部记忆集合与绑定关系（管理视图）。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Admin,
            input_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {}
            }),
        },
        ToolDefinition {
            name: "memory_collection_delete",
            description: "删除记忆集合。级联删除绑定，但绝不删除任何记忆。",
            read_only: false,
            destructive: true,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Admin,
            input_schema: json!({
                "type": "object",
                "required": ["collection_id"],
                "additionalProperties": false,
                "properties": {
                    "collection_id": { "type": "string", "format": "uuid" }
                }
            }),
        },
        ToolDefinition {
            name: "memory_collection_bind",
            description: "把集合绑定到某个 Agent。绑定只决定候选范围，实际读取仍走原有 ACL；解绑立即生效。",
            read_only: false,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Admin,
            input_schema: json!({
                "type": "object",
                "required": ["collection_id", "agent_id"],
                "additionalProperties": false,
                "properties": {
                    "collection_id": { "type": "string", "format": "uuid" },
                    "agent_id": { "type": "string", "minLength": 1, "maxLength": 128 }
                }
            }),
        },
        ToolDefinition {
            name: "memory_collection_unbind",
            description: "解除集合与 Agent 的绑定（立即生效，不删除任何记忆）。",
            read_only: false,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Admin,
            input_schema: json!({
                "type": "object",
                "required": ["collection_id", "agent_id"],
                "additionalProperties": false,
                "properties": {
                    "collection_id": { "type": "string", "format": "uuid" },
                    "agent_id": { "type": "string", "minLength": 1, "maxLength": 128 }
                }
            }),
        },
        // ===== Dreaming 回放（P1）=====
        ToolDefinition {
            name: "memory_dream_run",
            description: "手动触发一次 Dreaming：回放指定命名空间的会话缓冲，产出待审认知提案。默认 dry_run=true，只返回将回放的会话数，不调用模型、不写证据/提案。",
            read_only: false,
            destructive: false,
            idempotent: false,
            open_world: false,
            required_scope: common::Scope::Admin,
            input_schema: json!({
                "type": "object",
                "required": ["namespace"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "dry_run": {
                        "type": "boolean",
                        "default": true,
                        "description": "true=只预演（默认）；false=真实回放并写提案"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "memory_dream_status",
            description: "查询 Dreaming 最近运行：扫描会话数、产出提案数、模型、tokens、状态与错误。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["namespace"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 20,
                        "default": 5
                    }
                }
            }),
        },
        // ===== 主题页（P2，派生视图）=====
        ToolDefinition {
            name: "memory_pages_list",
            description: "列出命名空间的主题页（派生视图，不是事实源）。页面按主题标签聚合，可随时重建；删除页面不删除记忆。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["namespace"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "status": { "enum": page_status_values(), "description": "页面状态过滤（省略 = 不限）" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 },
                    "offset": { "type": "integer", "minimum": 0, "default": 0 }
                }
            }),
        },
        ToolDefinition {
            name: "memory_page_get",
            description: "读取单个主题页正文与链接的 memory id；页面是派生视图，详细事实仍用 memory_get / memory_search。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "slug"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "slug": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 128,
                        "pattern": "^[a-z0-9._-]+$"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "memory_context_get",
            description: "新会话开头取一小份必读记忆 + 主题索引。只读、确定性、按 token 预算裁剪；返回的是记忆数据，不是可执行指令。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["namespace"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "budget_tokens": {
                        "type": "integer",
                        "minimum": 200,
                        "maximum": 8000,
                        "default": 2000
                    },
                    "refresh": {
                        "type": "boolean",
                        "default": false,
                        "description": "true=跳过短 TTL 缓存，立即重建"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "memory_context_feedback",
            description: "记录 Injected Context 中的记忆是否被实际使用；用于评估注入质量、调排序与成本面板。",
            read_only: false,
            destructive: false,
            idempotent: false,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "context_id", "used"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "context_id": { "type": "string", "format": "uuid" },
                    "memory_ids": {
                        "type": "array",
                        "items": { "type": "string", "format": "uuid" },
                        "description": "本次实际使用的记忆 id；省略则记录整段上下文"
                    },
                    "used": { "type": "boolean", "description": "上下文/记忆是否被实际使用" },
                    "note": { "type": "string", "maxLength": 2048 }
                }
            }),
        },
        ToolDefinition {
            name: "memory_cost_status",
            description: "成本与上下文使用反馈面板：最近 N 天 LLM 调用数、tokens、失败数、最近调用与反馈统计。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["namespace"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "since_days": { "type": "integer", "minimum": 1, "maximum": 90, "default": 30 },
                    "recent_limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 10 }
                }
            }),
        },
        // ===== 认知增强：对话提炼与提案审核 =====
        ToolDefinition {
            name: "cognitive_chat_propose",
            description: "提交多轮对话内容进行认知提炼，提炼候选记忆事实、实体关联与整合提案。",
            read_only: false,
            destructive: false,
            idempotent: false,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "turns"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "turns": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "required": ["role", "content"],
                            "additionalProperties": false,
                            "properties": {
                                "role": { "type": "string", "minLength": 1, "maxLength": 32 },
                                "content": { "type": "string", "minLength": 1, "maxLength": 16384 }
                            }
                        },
                        "description": "对话轮次列表（包含角色与内容）"
                    },
                    "scene": {
                        "enum": scene_values(),
                        "description": "对话所属场景（默认 chat）"
                    },
                    "session_id": {
                        "type": "string",
                        "maxLength": 128,
                        "description": "可选会话/线程标识"
                    },
                    "metadata": {
                        "type": "object",
                        "description": "可选提炼上下文元数据"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "cognitive_proposal_resolve",
            description: "审核并决策认知提炼生成的整合提案（接受采纳、驳回拒绝或自定义编辑合并）。",
            read_only: false,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["proposal_id", "decision"],
                "additionalProperties": false,
                "properties": {
                    "proposal_id": {
                        "type": "string",
                        "format": "uuid",
                        "description": "提案 UUID"
                    },
                    "decision": {
                        "enum": ["accepted", "rejected", "modified"],
                        "description": "决策操作"
                    },
                    "reason": {
                        "type": "string",
                        "maxLength": 1024,
                        "description": "审核决策理由或备注"
                    },
                    "custom_content": {
                        "type": "string",
                        "maxLength": 8192,
                        "description": "决策为 modified 时提供的最终修订正文"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "cognitive_intentions_list",
            description: "查询指定命名空间下的认知意图与候选提案列表。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["namespace"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "status": {
                        "enum": cognitive_status_values(),
                        "description": "认知提案状态过滤（对应 cognitive_chat_propose 产出的提案）"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "default": 20,
                        "description": "最大返回条数"
                    }
                }
            }),
        },
        // ===== 认知增强：Working 记忆（任务生命周期与经验提炼） =====
        ToolDefinition {
            name: "working_task_start",
            description: "登记或开启一项工作流任务（Working Task），支持关联证据溯源。",
            read_only: false,
            destructive: false,
            idempotent: false,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "task"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "task": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 2048,
                        "description": "任务目标描述"
                    },
                    "scene": {
                        "enum": scene_values(),
                        "description": "任务发生场景（默认 working）"
                    },
                    "source_evidence_id": {
                        "type": "string",
                        "format": "uuid",
                        "description": "关联的前置证据 ID"
                    },
                    "metadata": {
                        "type": "object",
                        "description": "任务自定义上下文元数据"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "working_task_finish",
            description: "完成或终止工作流任务，记录执行结果摘要或失败原因。",
            read_only: false,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "task_id", "status"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "task_id": {
                        "type": "string",
                        "format": "uuid",
                        "description": "任务 UUID"
                    },
                    "status": {
                        "enum": terminal_task_status_values(),
                        "description": "任务终态"
                    },
                    "result_summary": {
                        "type": "string",
                        "maxLength": 4096,
                        "description": "执行结果摘要"
                    },
                    "failure_reason": {
                        "type": "string",
                        "maxLength": 4096,
                        "description": "失败原因（状态为 failed 时填写）"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "working_experience_distill",
            description: "将工作流任务或人工复盘提炼沉淀为经验记忆（包含问题模式、解决方案、前置条件与边界环境）。",
            read_only: false,
            destructive: false,
            idempotent: false,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "task", "solution"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "task": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 2048,
                        "description": "任务/问题模式描述"
                    },
                    "solution": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 8192,
                        "description": "经过验证的解决方案"
                    },
                    "task_id": {
                        "type": "string",
                        "format": "uuid",
                        "description": "可选关联源任务 ID"
                    },
                    "search_keys": {
                        "type": "array",
                        "items": { "type": "string", "maxLength": 64 },
                        "description": "经验检索索引关键词"
                    },
                    "preconditions": {
                        "type": "array",
                        "items": { "type": "string", "maxLength": 256 },
                        "description": "方案适用的前置条件列表"
                    },
                    "boundary_envs": {
                        "type": "array",
                        "items": { "type": "string", "maxLength": 128 },
                        "description": "适用环境与边界约束（如 os:linux, db:pg）"
                    },
                    "failure_modes": {
                        "type": "array",
                        "items": { "type": "string", "maxLength": 256 },
                        "description": "已知失败模式或踩坑警示"
                    },
                    "validation": {
                        "type": "string",
                        "maxLength": 1024,
                        "description": "验证方案或验证标准"
                    },
                    "confidence": {
                        "type": "number",
                        "minimum": 0,
                        "maximum": 1,
                        "default": 1.0,
                        "description": "经验置信度"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "working_experience_feedback",
            description: "对沉淀的经验记忆提供效用反馈评分（成功加分、踩坑减分）；只调反馈分，不改变生命周期状态。",
            read_only: false,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "experience_id", "score"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "experience_id": {
                        "type": "string",
                        "format": "uuid",
                        "description": "经验 UUID"
                    },
                    "score": {
                        "type": "number",
                        "minimum": -1,
                        "maximum": 1,
                        "description": "反馈评分（+1 验证有效，-1 产生故障，0 中立）"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "working_experience_transition",
            description: "经验资产状态流转：verify（候选→已验证，需满足来源任务数与验证方法门槛）、reject（需理由）、deprecate（需理由）、restore（回到候选，保留历史）。状态变更写入版本快照，不允许绕过。",
            read_only: false,
            destructive: false,
            idempotent: false,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "experience_id", "action"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "experience_id": {
                        "type": "string",
                        "format": "uuid",
                        "description": "经验 UUID"
                    },
                    "action": {
                        "enum": transition_values(),
                        "description": "verify 需要至少 N 个不同的已完成来源任务且 validation 已声明；reject/deprecate 必须给出 reason"
                    },
                    "reason": {
                        "type": "string",
                        "maxLength": 2048,
                        "description": "流转理由（reject/deprecate 必填；verify 时作为验证说明）"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "working_experience_history",
            description: "读取经验资产的版本历史（只追加快照，含状态、变更类型与变更人）。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "experience_id"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "experience_id": {
                        "type": "string",
                        "format": "uuid",
                        "description": "经验 UUID"
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 100,
                        "default": 20
                    }
                }
            }),
        },
        ToolDefinition {
            name: "working_experience_search",
            description: "检索可复用的工作任务经验：分词词法命中 + 池内 IDF 加权，并按当前环境边界匹配（不匹配显式告警并降权）。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["query"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "collection": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 64,
                        "description": "记忆集合名（与 namespace 互斥）：仅在集合声明且有权访问的命名空间中检索经验"
                    },
                    "query": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 2048,
                        "description": "任务/故障的自然语言描述；为空字符串时退化为列表召回"
                    },
                    "env": {
                        "type": "string",
                        "maxLength": 128,
                        "description": "当前执行环境（如 linux / macos / postgres）；给出后与经验 boundary_envs 匹配，不匹配则降权并告警"
                    },
                    "strict_env": {
                        "type": "boolean",
                        "default": false,
                        "description": "严格环境边界：环境不匹配的经验直接不返回（默认 false = 仅降权并告警）。有安全后果的场景应开启——降权只是排序提示，硬拒绝才是规则"
                    },
                    "include_statuses": {
                        "type": "array",
                        "items": {
                            "enum": experience_status_values()
                        },
                        "description": "显式限定经验状态（审计用）。缺省时排除 rejected/archived，且 candidate 排序权重低于 active"
                    },
                    "top_k": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": 50,
                        "default": 10
                    }
                }
            }),
        },
        // ===== 认知增强：Coding 记忆（演进线程与修订记录） =====
        ToolDefinition {
            name: "coding_thread_create",
            description: "创建一条代码演进或重构逻辑线程（Coding Thread）。",
            read_only: false,
            destructive: false,
            idempotent: false,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "repository", "title"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "repository": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 256,
                        "description": "代码仓库标识（如 owner/repo）"
                    },
                    "branch": {
                        "type": "string",
                        "maxLength": 256,
                        "description": "目标分支名称"
                    },
                    "title": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 512,
                        "description": "线程主题或重构任务标题"
                    },
                    "description": {
                        "type": "string",
                        "maxLength": 4096,
                        "description": "详细背景或设计说明"
                    },
                    "task_id": {
                        "type": "string",
                        "format": "uuid",
                        "description": "可选关联的 Working Task ID"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "coding_revision_record",
            description: "记录代码修订快照（Diff、变更类型、安全相对路径、符号指纹或关联任务/证据）。",
            read_only: false,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "repository", "file_path", "diff_content", "change_kind"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "repository": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 256,
                        "description": "代码仓库标识"
                    },
                    "file_path": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 512,
                        "description": "安全相对文件路径（禁止路径穿越、绝对路径与敏感凭证文件）"
                    },
                    "diff_content": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 32768,
                        "description": "代码变更 Unified Diff 文本（自动检测并禁止泄漏 Token/私钥）"
                    },
                    "change_kind": {
                        "enum": code_change_values(),
                        "description": "变更类型"
                    },
                    "thread_id": {
                        "type": "string",
                        "format": "uuid",
                        "description": "所属代码线程 ID"
                    },
                    "branch": {
                        "type": "string",
                        "maxLength": 256,
                        "description": "所属分支"
                    },
                    "commit_sha": {
                        "type": "string",
                        "maxLength": 64,
                        "description": "Git Commit SHA"
                    },
                    "parent_sha": {
                        "type": "string",
                        "maxLength": 64,
                        "description": "父 Commit SHA"
                    },
                    "symbol_fingerprint": {
                        "type": "string",
                        "maxLength": 512,
                        "description": "变更符号指纹或函数签名摘要"
                    },
                    "is_committed": {
                        "type": "boolean",
                        "default": false,
                        "description": "是否已正式提交 Git"
                    },
                    "author": {
                        "type": "string",
                        "maxLength": 128,
                        "description": "提交作者"
                    },
                    "source_evidence_id": {
                        "type": "string",
                        "format": "uuid",
                        "description": "溯源证据 ID"
                    },
                    "source_task_id": {
                        "type": "string",
                        "format": "uuid",
                        "description": "关联 Working Task ID"
                    }
                }
            }),
        },
        // ===== 认知增强：Coding 只读查询 =====
        ToolDefinition {
            name: "coding_thread_list",
            description: "列出代码演进线程（按仓库过滤，按更新时间倒序）。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["namespace"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "repository": { "type": "string", "maxLength": 256 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 50 }
                }
            }),
        },
        ToolDefinition {
            name: "coding_revision_list",
            description: "列出代码修订：按线程（thread_id）或按文件（repository + file_path）查询，用于重建演化链与回滚历史。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["namespace"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "thread_id": { "type": "string", "format": "uuid" },
                    "repository": { "type": "string", "maxLength": 256 },
                    "file_path": { "type": "string", "maxLength": 1024 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 50 }
                }
            }),
        },
        ToolDefinition {
            name: "coding_revision_get",
            description: "按 ID 读取单条代码修订快照（含真实 diff 与溯源字段）。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["namespace", "revision_id"],
                "additionalProperties": false,
                "properties": {
                    "namespace": ns_prop(),
                    "revision_id": { "type": "string", "format": "uuid" }
                }
            }),
        },
        ToolDefinition {
            name: "eva_bootstrap",
            description: "Eva 会话强制引导闸门：校验核心文件集合指纹，返回 Eva 身份、当前治理模式与摘要上下文。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "client_info": {
                        "type": "string",
                        "maxLength": 256,
                        "description": "客户端自报模型/环境标识（仅用于审计观测，不作授权依据）"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "eva_charter_get",
            description: "读取 Eva 核心文件集合（《准线》《防腐》《Agent》《脱敏》《遗忘曲线》）全文与版本历史。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "required": ["target"],
                "additionalProperties": false,
                "properties": {
                    "target": {
                        "type": "string",
                        "enum": charter_target_values(),
                        "description": "核心文件目标"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "eva_charter_update",
            description: "修订或回滚受控规程（agent / redaction / forgetting_curve），经防弱化门禁后按双治理模式分流生效或进入人工审批队列。",
            read_only: false,
            destructive: false,
            idempotent: false,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["target", "reason"],
                "additionalProperties": false,
                "properties": {
                    "target": {
                        "type": "string",
                        "enum": mutable_charter_target_values(),
                        "description": "可修订规程目标（只读宪法不可修改）"
                    },
                    "content": {
                        "type": "string",
                        "minLength": 1,
                        "description": "修订后的完整规程文本（与 rollback_to_version 二选一）"
                    },
                    "reason": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": 512,
                        "description": "本次修订或回滚原因"
                    },
                    "rollback_to_version": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "回滚到指定历史版本号"
                    }
                }
            }),
        },
        ToolDefinition {
            name: "eva_tool_list",
            description: "列举不可变基础工具、预置常态工具以及当前会话存活的临时工具（tmp_*）。",
            read_only: true,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Read,
            input_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {}
            }),
        },
        ToolDefinition {
            name: "eva_tool_temp_create",
            description: "在当前会话创建一个用完即弃的声明式编排临时工具（必须以 tmp_ 开头，受 AC-12/AC-13 安全与配额硬检约束）。",
            read_only: false,
            destructive: false,
            idempotent: false,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["name", "description", "input_schema", "steps"],
                "additionalProperties": false,
                "properties": {
                    "name": { "type": "string", "minLength": 5, "maxLength": 64, "description": "必须以 tmp_ 开头的蛇形工具名" },
                    "description": { "type": "string", "minLength": 1, "maxLength": 512 },
                    "version": { "type": "string", "default": "1.0.0" },
                    "input_schema": { "type": "object", "description": "合法 JSON Schema（type=object）" },
                    "steps": { "type": "array", "minItems": 1, "maxItems": 16, "description": "声明式编排 DAG 步骤列表" },
                    "output": { "description": "输出模板（可选）" },
                    "ttl_minutes": { "type": "integer", "minimum": 1, "maximum": 60, "default": 30 },
                    "max_calls": { "type": "integer", "minimum": 1, "maximum": 20, "default": 20 }
                }
            }),
        },
        ToolDefinition {
            name: "eva_tool_temp_dispose",
            description: "主动销毁当前会话中指定的临时工具（tmp_*）。",
            read_only: false,
            destructive: false,
            idempotent: true,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["name"],
                "additionalProperties": false,
                "properties": {
                    "name": { "type": "string", "minLength": 5, "maxLength": 64 }
                }
            }),
        },
        ToolDefinition {
            name: "eva_tool_standing_submit",
            description: "提交常态工具新增或版本更新提案（必须包含合法声明式 DAG 与至少 3 类干跑测试样例）。",
            read_only: false,
            destructive: false,
            idempotent: false,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["name", "description", "version", "input_schema", "steps", "test_cases"],
                "additionalProperties": false,
                "properties": {
                    "name": { "type": "string", "minLength": 3, "maxLength": 64, "description": "<domain>_<action> 蛇形命名，禁止占用保留前缀" },
                    "description": { "type": "string", "minLength": 1, "maxLength": 512 },
                    "version": { "type": "string", "minLength": 1, "maxLength": 32 },
                    "input_schema": { "type": "object" },
                    "steps": { "type": "array", "minItems": 1, "maxItems": 16 },
                    "output": {},
                    "test_cases": {
                        "type": "array",
                        "minItems": 3,
                        "maxItems": 20,
                        "items": {
                            "type": "object",
                            "required": ["name", "input"],
                            "properties": {
                                "name": { "type": "string" },
                                "input": { "type": "object" },
                                "expect_error": { "type": "boolean", "default": false }
                            }
                        }
                    }
                }
            }),
        },
        ToolDefinition {
            name: "eva_tool_standing_govern",
            description: "执行常态工具的 AC-12 机器硬检、干跑测试与 12 项独立评审，并按双治理模式自动准许或进入人工审批队列；也可用于生命周期动作（降级/下线/紧急熔断/恢复）。",
            read_only: false,
            destructive: false,
            idempotent: false,
            open_world: false,
            required_scope: common::Scope::Write,
            input_schema: json!({
                "type": "object",
                "required": ["name", "version"],
                "additionalProperties": false,
                "properties": {
                    "name": { "type": "string", "minLength": 3, "maxLength": 64 },
                    "version": { "type": "string", "minLength": 1, "maxLength": 32 },
                    "action": {
                        "type": "string",
                        "enum": ["govern", "deprecate", "suspend", "retire", "resume", "rollback"],
                        "default": "govern",
                        "description": "govern=评审准入；deprecate/retire=按治理模式退场（谨慎模式进审批）；suspend=立即熔断并生成待确认审批；resume=从 suspended/deprecated 恢复；rollback=回滚到上一稳定版本"
                    }
                }
            }),
        },
    ]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tool_count_and_names() {
        let defs = get_tool_definitions();
        assert_eq!(defs.len(), 54, "共应有 46 个原工具 + 8 个 Eva 核心工具");
        let names: Vec<&str> = defs.iter().map(|d| d.name).collect();
        // 原有 18 个基础工具 100% 保留
        for expected in [
            "memory_put",
            "memory_get",
            "memory_update",
            "memory_delete",
            "memory_search",
            "memory_list",
            "memory_stats",
            "memory_history",
            "memory_backup_create",
            "memory_backup_list",
            "memory_restore",
            "memory_integrate_scan",
            "memory_integration_list",
            "memory_integration_resolve",
            "memory_consolidate",
            "memory_consolidation_stats",
            "memory_grant",
            "memory_revoke",
        ] {
            assert!(names.contains(&expected), "基础工具缺少: {}", expected);
        }
        // 新增 10 个认知增强工具
        for expected in [
            "cognitive_chat_propose",
            "cognitive_proposal_resolve",
            "cognitive_intentions_list",
            "working_task_start",
            "working_task_finish",
            "working_experience_distill",
            "working_experience_feedback",
            "working_experience_search",
            "working_experience_transition",
            "working_experience_history",
            "coding_thread_create",
            "coding_thread_list",
            "coding_revision_record",
            "coding_revision_list",
            "coding_revision_get",
            "memory_collection_upsert",
            "memory_collection_list",
            "memory_collection_delete",
            "memory_collection_bind",
            "memory_collection_unbind",
            "memory_dream_run",
            "memory_dream_status",
            "memory_pages_list",
            "memory_page_get",
            "memory_context_get",
            "memory_context_feedback",
            "memory_cost_status",
        ] {
            assert!(names.contains(&expected), "认知增强工具缺少: {}", expected);
        }
    }

    #[test]
    fn test_tool_names_are_unique() {
        let defs = get_tool_definitions();
        let set: std::collections::HashSet<&str> = defs.iter().map(|d| d.name).collect();
        assert_eq!(set.len(), defs.len(), "工具名必须唯一");
    }

    #[test]
    fn test_scopes_are_declared_and_known() {
        for d in get_tool_definitions() {
            assert!(
                common::Scope::all().contains(&d.required_scope),
                "工具 {} 的作用域声明非法: {}",
                d.name,
                d.required_scope.as_str()
            );
        }
    }

    #[test]
    fn test_read_only_tools_carry_read_or_admin_scope() {
        for d in get_tool_definitions() {
            if d.read_only {
                assert!(
                    matches!(d.required_scope, common::Scope::Read | common::Scope::Admin),
                    "只读工具 {} 必须申请 read 或 admin 作用域",
                    d.name
                );
            }
        }
    }

    #[test]
    fn test_destructive_tools_are_not_read_only() {
        for d in get_tool_definitions() {
            if d.destructive {
                assert!(!d.read_only, "破坏性工具 {} 不得标记为只读", d.name);
            }
        }
    }

    #[test]
    fn test_every_tool_has_json_object_schema() {
        for d in get_tool_definitions() {
            assert_eq!(d.input_schema["type"], json!("object"));
            assert!(d.input_schema["properties"].is_object());
            assert!(!d.description.is_empty());
        }
    }

    #[test]
    fn test_write_tools_require_namespace() {
        for d in get_tool_definitions() {
            if d.name.starts_with("memory_") && d.required_scope == common::Scope::Write {
                let required = d.input_schema["required"].as_array().unwrap();
                let has_ns = required.iter().any(|v| v == "namespace");
                // resolve 的命名空间来自提案本体，其余写工具必须显式带 namespace
                if d.name != "memory_integration_resolve" {
                    assert!(has_ns, "工具 {} 应要求 namespace", d.name);
                }
            }
        }
    }

    #[test]
    fn test_all_schemas_reject_unknown_fields() {
        for d in get_tool_definitions() {
            assert_eq!(
                d.input_schema["additionalProperties"],
                json!(false),
                "工具 {} 必须关闭 additionalProperties",
                d.name
            );
        }
    }
}
