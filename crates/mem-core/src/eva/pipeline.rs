//! 声明式编排 DAG 定义与 `AC-12`/`AC-13` 确定性硬检（`BL-12` 纯声明式，无脚本/WASM）

use crate::domain::contains_sensitive_credentials;
use crate::redaction::redact;
use common::{HubError, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// `ARCHITECTURE.md` 附录 A 全局配额常数
pub const PIPELINE_MAX_STEPS: usize = 16;
pub const PIPELINE_MAX_DEPTH: usize = 4;
pub const PIPELINE_TIMEOUT_MS: u64 = 5_000;
pub const PIPELINE_MAX_WRITES: usize = 50;

pub const TEMP_TOOL_MAX_ACTIVE_PER_SESSION: usize = 5;
pub const TEMP_TOOL_MAX_CALLS: u32 = 20;
pub const TEMP_TOOL_DEFAULT_TTL_MIN: u64 = 30;
pub const TEMP_TOOL_HARD_TTL_MIN: u64 = 60;

/// 声明式 DAG 步骤
///
/// `deny_unknown_fields` 是硬要求：此前宽松解析会让
/// `{"op":"filter","where":{...}}` 这种"写错字段名"的步骤**解析成功但什么都不做**
/// （`where` / `in` 被静默丢弃，过滤器退化为空操作），而预检与评审都看不见。
/// 现在多写一个字段就是 `InvalidArgument`。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum PipelineStep {
    Call {
        id: String,
        call: String,
        #[serde(default)]
        args: Value,
    },
    Transform {
        id: String,
        op: TransformOp,
        from: String,
        #[serde(default)]
        field: Option<String>,
        #[serde(default)]
        eq: Option<Value>,
        #[serde(default)]
        limit: Option<usize>,
    },
}

impl PipelineStep {
    pub fn id(&self) -> &str {
        match self {
            PipelineStep::Call { id, .. } | PipelineStep::Transform { id, .. } => id,
        }
    }
}

/// 受控数据变换算子（零任意代码）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransformOp {
    Filter,
    Limit,
    Count,
}

/// 声明式编排工具定义
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PipelineDef {
    pub name: String,
    pub description: String,
    #[serde(default = "default_version")]
    pub version: String,
    pub input_schema: Value,
    pub steps: Vec<PipelineStep>,
    #[serde(default)]
    pub output: Value,
}

fn default_version() -> String {
    "1.0.0".to_string()
}

/// 校验工具名称是否符合 `AC-07` / `AC-12`
pub fn validate_dynamic_tool_name(
    name: &str,
    is_temp: bool,
    reserved_names: &HashSet<&str>,
) -> Result<()> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.len() > 64 {
        return Err(HubError::InvalidArgument(
            "AC-07 拒绝: 工具名长度必须在 1..=64 之间".into(),
        ));
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err(HubError::InvalidArgument(
            "AC-07 拒绝: 工具名仅允许小写字母、数字与下划线".into(),
        ));
    }
    if is_temp && !trimmed.starts_with("tmp_") {
        return Err(HubError::InvalidArgument(
            "AC-07 拒绝: 临时工具必须以 tmp_ 开头".into(),
        ));
    }
    if !is_temp
        && (trimmed.starts_with("eva_")
            || trimmed.starts_with("memory_")
            || trimmed.starts_with("tmp_"))
    {
        return Err(HubError::InvalidArgument(
            "AC-07 拒绝: 常态工具禁止占用 eva_ / memory_ / tmp_ 保留前缀".into(),
        ));
    }
    if reserved_names.contains(trimmed) {
        return Err(HubError::InvalidArgument(format!(
            "AC-07/BL-10 拒绝: 禁止覆盖或遮蔽现有工具 {trimmed}"
        )));
    }
    Ok(())
}

/// `AC-12` 确定性安全硬检：Schema、DAG 步数/无环、依赖白名单、凭证与隐私扫描
pub fn validate_pipeline_def(
    def: &PipelineDef,
    is_temp: bool,
    reserved_names: &HashSet<&str>,
    allowed_call_targets: &HashSet<String>,
) -> Result<()> {
    validate_dynamic_tool_name(&def.name, is_temp, reserved_names)?;

    if def.description.trim().is_empty() || def.description.len() > 512 {
        return Err(HubError::InvalidArgument(
            "AC-12 拒绝: 工具 description 不能为空且不超过 512 字符".into(),
        ));
    }

    // Schema 校验：必须是 object schema
    let schema_obj = def.input_schema.as_object().ok_or_else(|| {
        HubError::InvalidArgument("AC-12 拒绝: input_schema 必须是 JSON 对象".into())
    })?;
    if schema_obj.get("type").and_then(Value::as_str) != Some("object") {
        return Err(HubError::InvalidArgument(
            "AC-12 拒绝: input_schema.type 必须为 \"object\"".into(),
        ));
    }

    // 步数上限校验
    if def.steps.is_empty() || def.steps.len() > PIPELINE_MAX_STEPS {
        return Err(HubError::InvalidArgument(format!(
            "AC-13 拒绝: steps 数量必须在 1..={PIPELINE_MAX_STEPS} 之间"
        )));
    }

    // 凭证与隐私扫描（AC-01 / RD-08）
    let serialized = serde_json::to_string(def).unwrap_or_default();
    if contains_sensitive_credentials(&serialized) {
        return Err(HubError::InvalidArgument(
            "AC-01/RD-08 拒绝: 工具定义中检测到疑似真实凭证，严禁硬编码".into(),
        ));
    }
    if redact(&serialized).has_findings() {
        return Err(HubError::InvalidArgument(
            "RD-08 拒绝: 工具定义中检测到敏感信息/个人隐私，请改为输入参数传入".into(),
        ));
    }

    // DAG 步骤与依赖白名单校验
    let mut seen_ids = HashSet::new();
    for step in &def.steps {
        let sid = step.id().trim();
        if sid.is_empty() {
            return Err(HubError::InvalidArgument(
                "AC-12 拒绝: step id 不能为空".into(),
            ));
        }
        if !seen_ids.insert(sid.to_string()) {
            return Err(HubError::InvalidArgument(format!(
                "AC-12 拒绝: step id 重复: {sid}"
            )));
        }
        match step {
            PipelineStep::Call { call, .. } => {
                if call == &def.name {
                    return Err(HubError::InvalidArgument(
                        "AC-12 拒绝: 禁止自递归调用".into(),
                    ));
                }
                if call.starts_with("tmp_") && !is_temp {
                    return Err(HubError::InvalidArgument(
                        "AC-10 拒绝: 常态工具严禁依赖临时工具 tmp_*".into(),
                    ));
                }
                if !allowed_call_targets.contains(call) {
                    return Err(HubError::InvalidArgument(format!(
                        "AC-12 拒绝: step `{sid}` 引用了未授权或不存在的工具 `{call}`"
                    )));
                }
            }
            PipelineStep::Transform { from, .. } => {
                let root = from.split('.').next().unwrap_or("");
                if !seen_ids.contains(root) && root != "input" {
                    return Err(HubError::InvalidArgument(format!(
                        "AC-12 拒绝: transform `{sid}` 引用了尚未定义的上游 `{from}`"
                    )));
                }
            }
        }
    }

    Ok(())
}

/// 单个常态工具的调用图节点：它会调用哪些工具（按名字）
pub type ToolCallGraph = HashMap<String, Vec<String>>;

/// 校验**传递调用闭包**：环、嵌套深度、写操作上限（`AC-12.3` / `AC-13`）。
///
/// 单层校验只能看到"这个工具的步骤引用了谁"；而常态工具允许引用其它 active
/// 常态工具，于是 A→B 之后把 B 改成 B→A，两次单独提交都合法，合起来就是环。
/// 成环后每次调用会逐层递归，直到外层超时——两个工具各自看都没问题。
///
/// `graph` 是账户下全部 active 常态工具的名字 → 它调用的工具名；
/// `candidate` 是本次提交的工具名 → 它的步骤引用（可以覆盖 `graph` 里的同名项）。
/// `write_tools` 是会被判定为写操作的工具名集合（由 MCP 层的 `ToolClass` 提供）。
pub fn validate_call_graph(
    name: &str,
    candidate_calls: &[String],
    graph: &ToolCallGraph,
    write_tools: &HashSet<String>,
) -> Result<()> {
    let mut edges = graph.clone();
    edges.insert(name.to_string(), candidate_calls.to_vec());

    // DFS：既判环，也算出最深链路上的深度与写次数
    struct Walk<'a> {
        edges: &'a ToolCallGraph,
        write_tools: &'a HashSet<String>,
        max_depth: usize,
        max_writes: usize,
    }

    fn walk(
        node: &str,
        ctx: &mut Walk<'_>,
        path: &mut Vec<String>,
        depth: usize,
        writes: usize,
    ) -> Result<()> {
        if path.iter().any(|n| n == node) {
            let mut cycle = path.clone();
            cycle.push(node.to_string());
            return Err(HubError::InvalidArgument(format!(
                "AC-12 拒绝: 常态工具调用图存在环 {}（成环后调用会逐层递归直到超时）",
                cycle.join(" -> ")
            )));
        }
        ctx.max_depth = ctx.max_depth.max(depth);
        ctx.max_writes = ctx.max_writes.max(writes);

        path.push(node.to_string());
        if let Some(calls) = ctx.edges.get(node) {
            for call in calls {
                // 只跟踪动态工具之间的调用；基础工具是叶子
                if !ctx.edges.contains_key(call) {
                    if ctx.write_tools.contains(call) {
                        ctx.max_writes = ctx.max_writes.max(writes + 1);
                    }
                    continue;
                }
                let next_writes = if ctx.write_tools.contains(call) {
                    writes + 1
                } else {
                    writes
                };
                walk(call, ctx, path, depth + 1, next_writes)?;
            }
        }
        path.pop();
        Ok(())
    }

    let mut ctx = Walk {
        edges: &edges,
        write_tools,
        max_depth: 0,
        max_writes: 0,
    };
    walk(name, &mut ctx, &mut Vec::new(), 1, 0)?;

    if ctx.max_depth > PIPELINE_MAX_DEPTH {
        return Err(HubError::InvalidArgument(format!(
            "AC-13 拒绝: 编排最大嵌套深度 {} 超过上限 {PIPELINE_MAX_DEPTH}",
            ctx.max_depth
        )));
    }
    if ctx.max_writes > PIPELINE_MAX_WRITES {
        return Err(HubError::InvalidArgument(format!(
            "AC-13 拒绝: 单次调用沿最深链路的写操作 {} 超过上限 {PIPELINE_MAX_WRITES}",
            ctx.max_writes
        )));
    }
    Ok(())
}

/// 解析 `major.minor.patch`（缺失段按 0 处理）；非数字返回 `None`
pub fn parse_semver(version: &str) -> Option<(u64, u64, u64)> {
    let mut parts = version.trim().split('.');
    let major: u64 = parts.next()?.parse().ok()?;
    let minor: u64 = parts.next().unwrap_or("0").parse().ok()?;
    let patch: u64 = parts.next().unwrap_or("0").parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// 新版本必须严格大于当前 active 版本（`AC-14` 语义版本的唯一判据）
pub fn ensure_version_advances(new_version: &str, current_active: &str) -> Result<()> {
    let new = parse_semver(new_version).ok_or_else(|| {
        HubError::InvalidArgument(format!(
            "AC-14 拒绝: 版本号 `{new_version}` 不是 major.minor.patch 形式"
        ))
    })?;
    let cur = parse_semver(current_active).ok_or_else(|| {
        HubError::Internal(anyhow::anyhow!(
            "当前 active 版本 `{current_active}` 不是合法语义版本"
        ))
    })?;
    if new <= cur {
        return Err(HubError::InvalidArgument(format!(
            "AC-14 拒绝: 新版本 {new_version} 必须大于当前 active 版本 {current_active}"
        )));
    }
    Ok(())
}

/// 提取一个定义里所有 `call` 步骤的目标工具名
pub fn call_targets(def: &PipelineDef) -> Vec<String> {
    def.steps
        .iter()
        .filter_map(|s| match s {
            PipelineStep::Call { call, .. } => Some(call.clone()),
            PipelineStep::Transform { .. } => None,
        })
        .collect()
}

/// 解析 `{{path.to.field}}` 模板引用。
///
/// 与旧实现的两个差别（`AC-12.2` / `BL-03`）：
/// 1. **缺失引用显式失败**：旧实现返回 `Null`，下游拿到空值后往往静默变成空操作；
/// 2. **支持字符串内嵌插值**：`"用户：{{input.query}}"` 不再原样保留花括号。
///
/// 可选值用 `{{path|default:值}}` 显式声明默认；没有默认且引用不存在就是错误。
pub fn resolve_template(val: &Value, ctx: &HashMap<String, Value>) -> Result<Value> {
    match val {
        Value::String(s) => resolve_string(s, ctx),
        Value::Array(arr) => arr
            .iter()
            .map(|v| resolve_template(v, ctx))
            .collect::<Result<Vec<_>>>()
            .map(Value::Array),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                out.insert(k.clone(), resolve_template(v, ctx)?);
            }
            Ok(Value::Object(out))
        }
        other => Ok(other.clone()),
    }
}

fn resolve_string(s: &str, ctx: &HashMap<String, Value>) -> Result<Value> {
    // 整串就是一个占位符：保留原始类型（数组/对象不被字符串化）
    if let Some(inner) = s
        .trim()
        .strip_prefix("{{")
        .and_then(|x| x.strip_suffix("}}"))
    {
        return resolve_placeholder(inner.trim(), ctx);
    }
    // 内嵌插值：逐段替换为字符串
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            return Err(HubError::InvalidArgument(format!(
                "AC-12 拒绝: 模板 `{s}` 的占位符没有闭合"
            )));
        };
        let inner = after[..end].trim();
        let value = resolve_placeholder(inner, ctx)?;
        match value {
            Value::String(v) => out.push_str(&v),
            other => out.push_str(&other.to_string()),
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(Value::String(out))
}

fn resolve_placeholder(inner: &str, ctx: &HashMap<String, Value>) -> Result<Value> {
    let (path, default) = match inner.split_once("|default:") {
        Some((p, d)) => (p.trim(), Some(d)),
        None => (inner.trim(), None),
    };
    match lookup_path(path, ctx) {
        Some(v) => Ok(v),
        None => match default {
            Some(d) => Ok(Value::String(d.to_string())),
            None => Err(HubError::InvalidArgument(format!(
                "AC-12 拒绝: 模板引用了不存在的路径 `{path}`（可选值请写成 {{{{path|default:}}}}）"
            ))),
        },
    }
}

/// 最小 JSON Schema 校验（`AC-12.2`）：只覆盖工具实际用到的那部分关键字。
///
/// 不引入 `jsonschema` 依赖（依赖图越小，供应链面越小）；关键字之外一律忽略，
/// 但类型、必填、枚举、长度/数值边界与 `additionalProperties: false` 都真正执行。
pub fn validate_against_schema(schema: &Value, value: &Value) -> Result<()> {
    validate_value(schema, value, "$")
}

fn validate_value(schema: &Value, value: &Value, path: &str) -> Result<()> {
    let Some(obj) = schema.as_object() else {
        return Ok(());
    };
    if let Some(expected) = obj.get("type").and_then(Value::as_str) {
        let ok = match expected {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "integer" => value.as_i64().is_some() || value.as_u64().is_some(),
            "number" => value.is_number(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            other => {
                return Err(HubError::InvalidArgument(format!(
                    "AC-12 拒绝: schema 中出现未知 type `{other}`（路径 {path}）"
                )))
            }
        };
        if !ok {
            return Err(HubError::InvalidArgument(format!(
                "AC-12 拒绝: 参数 `{path}` 类型应为 {expected}"
            )));
        }
    }

    if let Some(values) = obj.get("enum").and_then(Value::as_array) {
        if !values.contains(value) {
            return Err(HubError::InvalidArgument(format!(
                "AC-12 拒绝: 参数 `{path}` 不在允许取值的枚举内"
            )));
        }
    }

    if let Some(s) = value.as_str() {
        if let Some(min) = obj.get("minLength").and_then(Value::as_u64) {
            if (s.chars().count() as u64) < min {
                return Err(HubError::InvalidArgument(format!(
                    "AC-12 拒绝: 参数 `{path}` 长度小于 {min}"
                )));
            }
        }
        if let Some(max) = obj.get("maxLength").and_then(Value::as_u64) {
            if (s.chars().count() as u64) > max {
                return Err(HubError::InvalidArgument(format!(
                    "AC-12 拒绝: 参数 `{path}` 长度超过 {max}"
                )));
            }
        }
    }

    if let Some(n) = value.as_f64() {
        if let Some(min) = obj.get("minimum").and_then(Value::as_f64) {
            if n < min {
                return Err(HubError::InvalidArgument(format!(
                    "AC-12 拒绝: 参数 `{path}` 小于最小值 {min}"
                )));
            }
        }
        if let Some(max) = obj.get("maximum").and_then(Value::as_f64) {
            if n > max {
                return Err(HubError::InvalidArgument(format!(
                    "AC-12 拒绝: 参数 `{path}` 大于最大值 {max}"
                )));
            }
        }
    }

    if let Some(items) = value.as_array() {
        if let Some(min) = obj.get("minItems").and_then(Value::as_u64) {
            if (items.len() as u64) < min {
                return Err(HubError::InvalidArgument(format!(
                    "AC-12 拒绝: 参数 `{path}` 至少需要 {min} 项"
                )));
            }
        }
        if let Some(max) = obj.get("maxItems").and_then(Value::as_u64) {
            if (items.len() as u64) > max {
                return Err(HubError::InvalidArgument(format!(
                    "AC-12 拒绝: 参数 `{path}` 最多允许 {max} 项"
                )));
            }
        }
        if let Some(item_schema) = obj.get("items") {
            for (i, item) in items.iter().enumerate() {
                validate_value(item_schema, item, &format!("{path}[{i}]"))?;
            }
        }
    }

    if let Some(map) = value.as_object() {
        if let Some(required) = obj.get("required").and_then(Value::as_array) {
            for key in required.iter().filter_map(Value::as_str) {
                if !map.contains_key(key) {
                    return Err(HubError::InvalidArgument(format!(
                        "AC-12 拒绝: 缺少必填参数 `{path}.{key}`"
                    )));
                }
            }
        }
        let properties = obj.get("properties").and_then(Value::as_object);
        if obj.get("additionalProperties") == Some(&Value::Bool(false)) {
            if let Some(props) = properties {
                for key in map.keys() {
                    if !props.contains_key(key) {
                        return Err(HubError::InvalidArgument(format!(
                            "AC-12 拒绝: 不认识的参数 `{path}.{key}`"
                        )));
                    }
                }
            }
        }
        if let Some(props) = properties {
            for (key, prop_schema) in props {
                if let Some(v) = map.get(key) {
                    validate_value(prop_schema, v, &format!("{path}.{key}"))?;
                }
            }
        }
    }
    Ok(())
}

fn lookup_path(path: &str, ctx: &HashMap<String, Value>) -> Option<Value> {
    let mut parts = path.split('.');
    let root = parts.next()?;
    let mut cur = ctx.get(root)?;
    for p in parts {
        cur = match cur {
            Value::Object(map) => map.get(p)?,
            Value::Array(arr) => {
                let idx: usize = p.parse().ok()?;
                arr.get(idx)?
            }
            _ => return None,
        };
    }
    Some(cur.clone())
}

/// 执行受控数据变换算子
pub fn apply_transform(
    op: TransformOp,
    source: Value,
    field: Option<&str>,
    eq: Option<&Value>,
    limit: Option<usize>,
) -> Value {
    match op {
        TransformOp::Filter => {
            let Some(arr) = source.as_array() else {
                return json!([]);
            };
            let filtered: Vec<Value> = arr
                .iter()
                .filter(|item| match (field, eq) {
                    (Some(f), Some(expected)) => item.get(f) == Some(expected),
                    (Some(f), None) => item.get(f).is_some_and(|v| !v.is_null()),
                    _ => true,
                })
                .cloned()
                .collect();
            Value::Array(filtered)
        }
        TransformOp::Limit => {
            let Some(arr) = source.as_array() else {
                return json!([]);
            };
            let n = limit.unwrap_or(10);
            Value::Array(arr.iter().take(n).cloned().collect())
        }
        TransformOp::Count => match source {
            Value::Array(arr) => json!(arr.len()),
            Value::Object(map) => json!(map.len()),
            Value::Null => json!(0),
            _ => json!(1),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_allowed() -> HashSet<String> {
        ["memory_search", "memory_get", "memory_put"]
            .into_iter()
            .map(str::to_string)
            .collect()
    }

    fn reserved() -> HashSet<&'static str> {
        ["memory_search", "memory_get", "memory_put", "eva_bootstrap"]
            .into_iter()
            .collect()
    }

    #[test]
    fn test_pipeline_rejects_shadowing_cycle_and_credentials() {
        let mut def = PipelineDef {
            name: "memory_search".into(),
            description: "shadow base tool".into(),
            version: "1.0.0".into(),
            input_schema: json!({"type": "object", "properties": {}}),
            steps: vec![PipelineStep::Call {
                id: "s1".into(),
                call: "memory_search".into(),
                args: json!({}),
            }],
            output: json!({}),
        };
        assert!(validate_pipeline_def(&def, true, &reserved(), &base_allowed()).is_err());

        // 临时工具必须 tmp_ 开头
        def.name = "custom_helper".into();
        assert!(validate_pipeline_def(&def, true, &reserved(), &base_allowed()).is_err());

        // 凭证泄露拦截
        def.name = "tmp_leak".into();
        def.description = format!(
            "use {}",
            concat!("AIza", "SyA1234567890abcdefghijklmnopqrstuv")
        );
        assert!(validate_pipeline_def(&def, true, &reserved(), &base_allowed()).is_err());

        // 合法临时工具通过
        def.description = "search and filter".into();
        assert!(validate_pipeline_def(&def, true, &reserved(), &base_allowed()).is_ok());
    }

    fn graph_of(entries: &[(&str, &[&str])]) -> ToolCallGraph {
        entries
            .iter()
            .map(|(name, calls)| {
                (
                    name.to_string(),
                    calls.iter().map(|c| c.to_string()).collect::<Vec<_>>(),
                )
            })
            .collect()
    }

    /// `AC-12.3`：A→B 之后再让 B→A，两次单独提交都合法，合起来必须被拒
    #[test]
    fn test_transitive_cycle_is_rejected() {
        let graph = graph_of(&[("a_tool", &["memory_search"]), ("b_tool", &["a_tool"])]);
        let writes = HashSet::new();
        // 新版本 a_tool 改为调用 b_tool -> a→b→a 环
        let err = validate_call_graph("a_tool", &["b_tool".to_string()], &graph, &writes)
            .expect_err("传递闭包成环必须拒绝");
        assert!(err.to_string().contains("环"), "错误信息要点明成环: {err}");

        // 自递归同样被拒
        assert!(validate_call_graph("a_tool", &["a_tool".to_string()], &graph, &writes).is_err());

        // 无环的链照常通过
        assert!(validate_call_graph("c_tool", &["a_tool".to_string()], &graph, &writes).is_ok());
    }

    /// `AC-12.2`：模板缺失引用必须报错，内嵌插值与默认值可用
    #[test]
    fn test_template_missing_reference_fails_and_interpolates() {
        let mut ctx = HashMap::new();
        ctx.insert(
            "input".to_string(),
            json!({"query": "架构决策", "ns": "work"}),
        );
        ctx.insert("found".to_string(), json!({"items": [1, 2]}));

        // 缺失引用不再返回 Null
        assert!(resolve_template(&json!("{{missing.x}}"), &ctx).is_err());
        // 显式默认值
        assert_eq!(
            resolve_template(&json!("{{missing.x|default:fallback}}"), &ctx).unwrap(),
            json!("fallback")
        );
        // 内嵌插值（旧实现会把花括号原样留下）
        assert_eq!(
            resolve_template(&json!("ns={{input.ns}}&q={{input.query}}"), &ctx).unwrap(),
            json!("ns=work&q=架构决策")
        );
        // 整串占位符保留原始类型
        assert_eq!(
            resolve_template(&json!("{{found.items}}"), &ctx).unwrap(),
            json!([1, 2])
        );
    }

    /// `AC-12.2`：执行前按 input_schema 校验入参
    #[test]
    fn test_input_schema_validation() {
        let schema = json!({
            "type": "object",
            "required": ["namespace"],
            "additionalProperties": false,
            "properties": {
                "namespace": { "type": "string", "minLength": 1 },
                "limit": { "type": "integer", "minimum": 1, "maximum": 10 },
                "mode": { "type": "string", "enum": ["a", "b"] }
            }
        });
        assert!(validate_against_schema(&schema, &json!({"namespace": "ns"})).is_ok());
        // 缺必填
        assert!(validate_against_schema(&schema, &json!({"limit": 2})).is_err());
        // 类型不符
        assert!(validate_against_schema(&schema, &json!({"namespace": 1})).is_err());
        // 越界
        assert!(
            validate_against_schema(&schema, &json!({"namespace": "ns", "limit": 99})).is_err()
        );
        // 枚举外
        assert!(
            validate_against_schema(&schema, &json!({"namespace": "ns", "mode": "z"})).is_err()
        );
        // 未知字段
        assert!(validate_against_schema(&schema, &json!({"namespace": "ns", "x": 1})).is_err());
    }

    /// `AC-13`：深度与写次数沿最深链路累计，不按层重置
    #[test]
    fn test_budget_follows_deepest_chain() {
        // 0 -> 1 -> 2 -> 3 -> 4 -> 5：深 6 层，超过 PIPELINE_MAX_DEPTH(4)
        let graph = graph_of(&[
            ("t0", &["t1"]),
            ("t1", &["t2"]),
            ("t2", &["t3"]),
            ("t3", &["t4"]),
            ("t4", &["t5"]),
            ("t5", &["memory_search"]),
        ]);
        let writes = HashSet::new();
        let err = validate_call_graph("t0", &["t1".to_string()], &graph, &writes)
            .expect_err("6 层嵌套必须被拒");
        assert!(
            err.to_string().contains("深度"),
            "错误信息要点明深度: {err}"
        );

        // 写次数沿链路累计：4 层各写一次 = 4，未超 50
        let mut writes = HashSet::new();
        writes.insert("memory_put".to_string());
        assert!(validate_call_graph(
            "w0",
            &["w1".to_string()],
            &graph_of(&[("w1", &["w2"]), ("w2", &["w3"]), ("w3", &["memory_put"])]),
            &writes,
        )
        .is_ok());
    }

    /// `AC-12.2` / `BL-03`：步骤里多写字段必须报错，而不是解析成功但静默变成空操作
    #[test]
    fn test_unknown_step_field_is_an_error() {
        // ARCHITECTURE.md §4 示例里用 `where` / `in` 表达过滤；
        // 宽松解析时它会被静默丢弃，过滤退化为空操作（实测放行了全部 model_inferred）
        let doc_step = json!({
            "id": "filter_verified",
            "op": "filter",
            "from": "find.items",
            "where": { "field": "provenance", "in": ["user_stated", "tool_verified"] }
        });
        assert!(
            serde_json::from_value::<PipelineStep>(doc_step).is_err(),
            "未支持的步骤字段必须显式报错"
        );

        // 拼错的 op 同样不能静默
        assert!(serde_json::from_value::<PipelineStep>(
            json!({"id": "x", "op": "fliter", "from": "a"})
        )
        .is_err());

        // 合法形态照常解析
        assert!(serde_json::from_value::<PipelineStep>(json!({
            "id": "filter_verified",
            "op": "filter",
            "from": "find.items",
            "field": "provenance",
            "eq": "user_stated"
        }))
        .is_ok());
    }
}
