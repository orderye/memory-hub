//! 声明式编排执行引擎（`BL-12` 纯声明式，无脚本/WASM）。
//!
//! 从 `crates/mcp/src/tools/eva.rs` 迁入：校验与**执行**现在都在核心层，
//! MCP 层只提供一个 `StepRunner` 适配器（鉴权 + 分发）。这样做的原因：
//! - 执行语义（配额、干跑、部分写入可见、控制面拒绝）属于业务规则，不该散在协议层；
//! - 评审器与控制台需要复用同一套语义，而不是各自再解释一遍。
//!
//! 与旧实现的唯一差别是职责位置，语义保持不变。

use crate::eva::pipeline::{
    apply_transform, resolve_template, validate_against_schema, PipelineDef, PipelineStep,
    PIPELINE_MAX_DEPTH, PIPELINE_MAX_WRITES,
};
use async_trait::async_trait;
use common::{HubError, Result};
use serde_json::{json, Value};
use std::collections::HashMap;

/// 工具分类（`AC-12.3`：动态工具只能编排数据面）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolClass {
    /// 只读数据面：可编排，干跑时照常执行
    ReadOnly,
    /// 写数据面：可编排，干跑时只报告"将会调用"
    Write,
    /// 控制面：**永远不可被编排**
    ControlPlane,
}

/// 执行模式（`AC-12.4`）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExecMode {
    Live,
    DryRun,
}

/// 步骤执行器：由调用方（MCP 层 / 测试）提供
#[async_trait]
pub trait StepRunner: Send + Sync {
    /// 该工具的分类；未知工具返回 `None`（引擎会拒绝）
    fn class(&self, tool: &str) -> Option<ToolClass>;
    /// 执行一步；`Err` 表示该步失败，引擎负责生成显式错误
    async fn call(&self, tool: &str, args: Value) -> Result<Value>;
}

/// 一次编排执行的结果
#[derive(Debug, Clone)]
pub struct ExecOutcome {
    pub output: Value,
    /// 已成功执行的步骤 id（`AC-13`/`AC-14`：部分写入必须可观测）
    pub applied_steps: Vec<String>,
    /// 干跑中被跳过的写步骤
    pub skipped_writes: Vec<String>,
}

struct Budget {
    depth: usize,
    writes: usize,
}

/// 执行声明式编排。
///
/// 关键语义（与旧实现一致，只是搬了位置）：
/// - 入参先按 `input_schema` 校验（`AC-12.2`）；
/// - 控制面工具一律拒绝（`AC-12.3`）；
/// - 写次数超限立即中止（`AC-13`）；
/// - 干跑不执行写步骤，只记录"将会调用什么"（`AC-12.4`）；
/// - 任一步失败即中止，并把已生效步骤写进错误信息（不静默吞错、不假装回滚）。
pub async fn run(
    def: &PipelineDef,
    input: Value,
    mode: ExecMode,
    depth: usize,
    runner: &dyn StepRunner,
) -> Result<ExecOutcome> {
    if depth > PIPELINE_MAX_DEPTH {
        return Err(HubError::InvalidArgument(format!(
            "AC-13 配额熔断: 编排嵌套深度超过上限 ({PIPELINE_MAX_DEPTH})"
        )));
    }
    validate_against_schema(&def.input_schema, &input)?;

    let mut budget = Budget { depth, writes: 0 };
    let mut ctx: HashMap<String, Value> = HashMap::new();
    ctx.insert("input".to_string(), input);
    let mut last_value = Value::Null;
    let mut applied_steps = Vec::new();
    let mut skipped_writes = Vec::new();

    for step in &def.steps {
        match step {
            PipelineStep::Call { id, call, args } => {
                let class = runner.class(call).ok_or_else(|| {
                    HubError::InvalidArgument(format!(
                        "AC-12 拒绝: 步骤 `{id}` 引用了不可编排的工具 `{call}`"
                    ))
                })?;
                if class == ToolClass::ControlPlane {
                    return Err(HubError::InvalidArgument(format!(
                        "AC-12 拒绝: 动态工具不得编排控制面工具 `{call}`"
                    )));
                }
                if class == ToolClass::Write {
                    budget.writes += 1;
                    if budget.writes > PIPELINE_MAX_WRITES {
                        return Err(HubError::InvalidArgument(format!(
                            "AC-13 配额熔断: 单次调用写操作超过上限 ({PIPELINE_MAX_WRITES})"
                        )));
                    }
                }
                let resolved_args = resolve_template(args, &ctx)?;

                let val = if mode == ExecMode::DryRun && class == ToolClass::Write {
                    skipped_writes.push(id.clone());
                    json!({ "dry_run": true, "would_call": call })
                } else {
                    let step_res = runner.call(call, resolved_args).await.map_err(|e| {
                        HubError::InvalidArgument(format!(
                            "编排步骤 `{id}`（{call}）失败：{e}；已生效步骤: {applied_steps:?}"
                        ))
                    })?;
                    applied_steps.push(id.clone());
                    step_res
                };
                ctx.insert(id.clone(), val.clone());
                last_value = val;
            }
            PipelineStep::Transform {
                id,
                op,
                from,
                field,
                eq,
                limit,
            } => {
                let source = resolve_template(&Value::String(format!("{{{{{from}}}}}")), &ctx)?;
                let val = apply_transform(*op, source, field.as_deref(), eq.as_ref(), *limit);
                ctx.insert(id.clone(), val.clone());
                last_value = val;
            }
        }
    }
    let _ = budget.depth;

    let output = if def.output.is_null() {
        last_value
    } else {
        resolve_template(&def.output, &ctx)?
    };

    Ok(ExecOutcome {
        output,
        applied_steps,
        skipped_writes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[derive(Default)]
    struct StubRunner {
        classes: HashMap<String, ToolClass>,
        calls: std::sync::Mutex<Vec<(String, Value)>>,
    }

    #[async_trait]
    impl StepRunner for StubRunner {
        fn class(&self, tool: &str) -> Option<ToolClass> {
            self.classes.get(tool).copied()
        }
        async fn call(&self, tool: &str, args: Value) -> Result<Value> {
            self.calls
                .lock()
                .unwrap()
                .push((tool.to_string(), args.clone()));
            if tool == "boom_tool" {
                return Err(HubError::InvalidArgument("boom".into()));
            }
            Ok(json!({ "items": [1, 2, 3] }))
        }
    }

    fn def_with(steps: Vec<PipelineStep>) -> PipelineDef {
        PipelineDef {
            name: "demo".into(),
            description: "d".into(),
            version: "1.0.0".into(),
            input_schema: json!({"type": "object"}),
            steps,
            output: json!(null),
        }
    }

    fn runner() -> StubRunner {
        let mut classes = HashMap::new();
        classes.insert("read_tool".to_string(), ToolClass::ReadOnly);
        classes.insert("write_tool".to_string(), ToolClass::Write);
        classes.insert("boom_tool".to_string(), ToolClass::ReadOnly);
        classes.insert("control_tool".to_string(), ToolClass::ControlPlane);
        StubRunner {
            classes,
            calls: Default::default(),
        }
    }

    /// `AC-12.3`：控制面工具在引擎层就被拒（不依赖 MCP 层的白名单）
    #[tokio::test]
    async fn test_engine_rejects_control_plane() {
        let def = def_with(vec![PipelineStep::Call {
            id: "s1".into(),
            call: "control_tool".into(),
            args: json!({}),
        }]);
        let err = run(&def, json!({}), ExecMode::Live, 1, &runner())
            .await
            .expect_err("控制面必须被拒");
        assert!(err.to_string().contains("控制面"));
    }

    /// `AC-12.4`：干跑不执行写步骤
    #[tokio::test]
    async fn test_dry_run_skips_write_steps() {
        let def = def_with(vec![PipelineStep::Call {
            id: "w".into(),
            call: "write_tool".into(),
            args: json!({}),
        }]);
        let r = runner();
        let out = run(&def, json!({}), ExecMode::DryRun, 1, &r).await.unwrap();
        assert_eq!(out.skipped_writes, vec!["w".to_string()]);
        assert!(out.applied_steps.is_empty());
        assert!(r.calls.lock().unwrap().is_empty(), "干跑不得真的调用写工具");
        assert_eq!(out.output["dry_run"], json!(true));
    }

    /// `AC-13`/`BL-03`：失败时错误里必须带已生效步骤
    #[tokio::test]
    async fn test_failure_reports_applied_steps() {
        let def = def_with(vec![
            PipelineStep::Call {
                id: "ok".into(),
                call: "read_tool".into(),
                args: json!({}),
            },
            PipelineStep::Call {
                id: "bad".into(),
                call: "boom_tool".into(),
                args: json!({}),
            },
        ]);
        let err = run(&def, json!({}), ExecMode::Live, 1, &runner())
            .await
            .expect_err("第二步必须失败");
        let msg = err.to_string();
        assert!(msg.contains("已生效步骤"), "错误信息: {msg}");
        assert!(msg.contains("ok"), "错误信息应列出已生效步骤: {msg}");
    }

    /// 未知工具（不在白名单）直接拒绝，不静默跳过
    #[tokio::test]
    async fn test_unknown_tool_is_rejected() {
        let def = def_with(vec![PipelineStep::Call {
            id: "s1".into(),
            call: "not_registered".into(),
            args: json!({}),
        }]);
        assert!(run(&def, json!({}), ExecMode::Live, 1, &runner())
            .await
            .is_err());
    }

    /// 深度上限
    #[tokio::test]
    async fn test_depth_limit() {
        let def = def_with(vec![PipelineStep::Call {
            id: "s1".into(),
            call: "read_tool".into(),
            args: json!({}),
        }]);
        assert!(run(
            &def,
            json!({}),
            ExecMode::Live,
            PIPELINE_MAX_DEPTH + 1,
            &runner()
        )
        .await
        .is_err());
    }
}
