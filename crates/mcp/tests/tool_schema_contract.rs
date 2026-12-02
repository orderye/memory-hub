//! MCP 工具契约黄金快照测试
//!
//! 目的：把"升级前 45 个工具的名称、参数、必填项、scope、只读/破坏性/幂等标记"
//! 固化成快照文件，任何改动都必须显式刷新——这样"轻量化不得破坏旧客户端"
//! 就从一个口头承诺变成一条会在 CI 里失败的断言。
//!
//! 刷新方式（**只有确认是有意的契约变更才允许**）：
//!
//! ```bash
//! HUB_WRITE_TOOL_SCHEMA_GOLDEN=1 cargo test -p mcp --test tool_schema_contract
//! ```
//!
//! 刷新后必须人工 review diff：新增工具、新增**可选**参数是兼容的；
//! 删除/重命名工具、修改既有参数类型、把可选参数改成必填，都是破坏性变更。

use serde_json::{json, Value};
use std::path::PathBuf;

/// 快照文件路径（相对 crate 根目录）
fn golden_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("data")
        .join("tool_schemas.golden.json")
}

/// 把工具定义序列化成稳定的契约快照
///
/// 排序固定（按名称），确保同一份代码每次生成的字节内容完全一致。
fn snapshot() -> Value {
    let mut defs: Vec<Value> = mcp::get_tool_definitions()
        .iter()
        .map(|d| {
            // 必填参数单独列出：客户端最容易踩的就是"以前不传也行，现在必填了"
            let required = d
                .input_schema
                .get("required")
                .cloned()
                .unwrap_or_else(|| json!([]));
            json!({
                "name": d.name,
                "required_scope": d.required_scope.as_str(),
                "read_only": d.read_only,
                "destructive": d.destructive,
                "idempotent": d.idempotent,
                "open_world": d.open_world,
                "required": required,
                "input_schema": d.input_schema,
            })
        })
        .collect();
    defs.sort_by(|a, b| {
        a["name"]
            .as_str()
            .unwrap_or_default()
            .cmp(b["name"].as_str().unwrap_or_default())
    });
    json!({
        "format_version": 1,
        "tool_count": defs.len(),
        "tools": defs,
    })
}

#[test]
fn test_tool_contract_matches_snapshot() {
    let path = golden_path();
    let current = snapshot();

    // 只认 "1"：`HUB_WRITE_TOOL_SCHEMA_GOLDEN=0` 之类的误设不得覆盖快照
    if std::env::var("HUB_WRITE_TOOL_SCHEMA_GOLDEN").as_deref() == Ok("1") {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).expect("创建快照目录失败");
        }
        let text = serde_json::to_string_pretty(&current).expect("序列化快照失败");
        std::fs::write(&path, text + "\n").expect("写入快照失败");
        println!("[contract] 契约快照已写入 {}", path.display());
        return;
    }

    let raw = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "缺少工具契约快照 {}（{e}）；初始化请运行 HUB_WRITE_TOOL_SCHEMA_GOLDEN=1 cargo test -p mcp --test tool_schema_contract",
            path.display()
        )
    });
    let golden: Value = serde_json::from_str(&raw).expect("快照不是合法 JSON");
    assert_eq!(
        golden,
        current,
        "MCP 工具契约与快照不一致。若是有意的兼容性变更，请刷新快照并 review diff：\n{}",
        path.display()
    );
}

#[test]
fn test_snapshot_covers_all_tools_and_keeps_base_tools() {
    let current = snapshot();
    assert_eq!(
        current["tool_count"],
        json!(45),
        "工具总数应为 18 个基础 + 15 个认知 + 5 个集合治理 + 2 个 Dreaming + 2 个主题页 + 3 个上下文/成本工具"
    );

    let names: Vec<&str> = current["tools"]
        .as_array()
        .expect("tools 应为数组")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();

    // 18 个基础工具：轻量化绝不能以"删工具"的方式实现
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
        assert!(names.contains(&expected), "缺少基础工具: {expected}");
    }

    // 10 个认知工具：Lite 模式下同样必须全部保留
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
    ] {
        assert!(names.contains(&expected), "缺少认知工具: {expected}");
    }
}

/// 领域枚举是 schema 的唯一来源：新增枚举值后 schema 必须自动跟随，
/// 不允许再出现第二份字面量清单。
#[test]
fn test_schema_enums_are_generated_from_domain_enums() {
    fn tool(name: &str) -> &'static mcp::ToolDefinition {
        mcp::get_tool_definitions()
            .iter()
            .find(|d| d.name == name)
            .unwrap_or_else(|| panic!("缺少工具 {name}"))
    }
    fn strings<T>(all: &[T], f: fn(&T) -> &'static str) -> Vec<String> {
        all.iter().map(|v| f(v).to_string()).collect()
    }
    fn enum_at(tool_name: &str, path: &[&str]) -> Vec<String> {
        let mut node = &tool(tool_name).input_schema;
        for key in path {
            node = &node[key];
        }
        node.as_array()
            .unwrap_or_else(|| panic!("{tool_name} 的 {path:?} 不是数组"))
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect()
    }

    assert_eq!(
        enum_at("memory_put", &["properties", "kind", "enum"]),
        strings(mem_core::MemoryKind::all(), mem_core::MemoryKind::as_str)
    );
    assert_eq!(
        enum_at("memory_search", &["properties", "scene", "enum"]),
        strings(mem_core::MemoryScene::all(), mem_core::MemoryScene::as_str)
    );
    assert_eq!(
        enum_at("memory_search", &["properties", "layer", "enum"]),
        strings(
            mem_core::CognitiveLayer::all(),
            mem_core::CognitiveLayer::as_str
        )
    );
    assert_eq!(
        enum_at("memory_search", &["properties", "kinds", "items", "enum"]),
        strings(mem_core::MemoryKind::all(), mem_core::MemoryKind::as_str)
    );
    assert_eq!(
        enum_at("memory_list", &["properties", "statuses", "items", "enum"]),
        strings(
            mem_core::MemoryStatus::all(),
            mem_core::MemoryStatus::as_str
        )
    );
    assert_eq!(
        enum_at("memory_restore", &["properties", "mode", "enum"]),
        strings(mem_core::RestoreMode::all(), mem_core::RestoreMode::as_str)
    );
    assert_eq!(
        enum_at("memory_consolidate", &["properties", "mode", "enum"]),
        common::ConsolidationMode::all()
            .iter()
            .map(|m| m.as_str().to_string())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        enum_at(
            "cognitive_intentions_list",
            &["properties", "status", "enum"]
        ),
        strings(
            mem_core::CognitiveProposalStatus::all(),
            mem_core::CognitiveProposalStatus::as_str
        )
    );
    assert_eq!(
        enum_at("working_task_finish", &["properties", "status", "enum"]),
        strings(
            mem_core::TaskStatus::terminal(),
            mem_core::TaskStatus::as_str
        )
    );
    assert_eq!(
        enum_at(
            "working_experience_transition",
            &["properties", "action", "enum"]
        ),
        strings(
            mem_core::ExperienceTransition::all(),
            mem_core::ExperienceTransition::as_str
        )
    );
    assert_eq!(
        enum_at(
            "working_experience_search",
            &["properties", "include_statuses", "items", "enum"]
        ),
        strings(
            mem_core::ExperienceStatus::all(),
            mem_core::ExperienceStatus::as_str
        )
    );
    assert_eq!(
        enum_at("memory_pages_list", &["properties", "status", "enum"]),
        strings(mem_core::PageStatus::all(), mem_core::PageStatus::as_str)
    );
    assert_eq!(
        enum_at(
            "coding_revision_record",
            &["properties", "change_kind", "enum"]
        ),
        strings(
            mem_core::CodeChangeKind::all(),
            mem_core::CodeChangeKind::as_str
        )
    );
}

/// README（中英两版）的工具清单必须与 schema 完全一致（名称 + scope）。
///
/// 黄金快照只锁代码内契约；文档是 Agent 实际阅读的入口，
/// 两个方向任一漂移都会让调用方接错工具或申请错 scope。
#[test]
fn test_readme_tool_table_matches_schema() {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();

    let schema: BTreeMap<String, String> = mcp::get_tool_definitions()
        .iter()
        .map(|d| (d.name.to_string(), d.required_scope.as_str().to_string()))
        .collect();

    for (file, start, end) in [
        ("README.md", "## 七、MCP 工具清单", "## 八、"),
        ("README.en.md", "## 7. The MCP tool surface", "## 8."),
    ] {
        let readme = std::fs::read_to_string(root.join(file))
            .unwrap_or_else(|e| panic!("读取 {file} 失败: {e}"));
        let section = readme
            .split(start)
            .nth(1)
            .and_then(|s| s.split(end).next())
            .unwrap_or_else(|| panic!("{file} 缺少工具清单章节 {start}"));

        let mut documented = BTreeMap::new();
        for line in section.lines() {
            let Some(rest) = line.strip_prefix("| `") else {
                continue;
            };
            let Some((name, rest)) = rest.split_once("` | `") else {
                continue;
            };
            let Some((scope, _)) = rest.split_once("` |") else {
                continue;
            };
            documented.insert(name.to_string(), scope.to_string());
        }

        assert_eq!(
            documented.len(),
            schema.len(),
            "{file} 工具数与 schema 不一致：文档={} schema={}",
            documented.len(),
            schema.len()
        );
        assert_eq!(
            documented, schema,
            "{file} 工具清单与 schema 不一致（名称或 scope）"
        );

        // 标题/徽章里的计数也必须跟随，避免“表格改了、标题还是旧数”。
        let expected = schema.len().to_string();
        let title_count = if file == "README.md" {
            readme
                .split("MCP 工具清单（")
                .nth(1)
                .and_then(|s| s.split(" 个）").next())
        } else {
            readme
                .split("The MCP tool surface (")
                .nth(1)
                .and_then(|s| s.split(" tools)").next())
        }
        .unwrap_or_else(|| panic!("{file} 缺少工具数标题"));
        assert_eq!(title_count, expected, "{file} 标题工具数未跟随 schema");

        let badge_count = readme
            .split("MCP-")
            .nth(1)
            .and_then(|s| s.split("%20tools").next())
            .unwrap_or_else(|| panic!("{file} 缺少 MCP 徽章"));
        assert_eq!(badge_count, expected, "{file} 徽章工具数未跟随 schema");
    }
}
