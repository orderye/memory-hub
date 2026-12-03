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
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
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

/// 解析 `{{path.to.field}}` 模板引用
pub fn resolve_template(val: &Value, ctx: &HashMap<String, Value>) -> Value {
    match val {
        Value::String(s) => {
            let trimmed = s.trim();
            if let Some(inner) = trimmed
                .strip_prefix("{{")
                .and_then(|x| x.strip_suffix("}}"))
            {
                return lookup_path(inner.trim(), ctx).unwrap_or(Value::Null);
            }
            Value::String(s.clone())
        }
        Value::Array(arr) => Value::Array(arr.iter().map(|v| resolve_template(v, ctx)).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                out.insert(k.clone(), resolve_template(v, ctx));
            }
            Value::Object(out)
        }
        other => other.clone(),
    }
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
}
