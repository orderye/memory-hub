//! Eva 核心治理与认知底座（宪法校验、YAML 参数解析、遗忘曲线分层与双模式服务）

pub mod charter;
pub mod engine;
pub mod forgetting;
pub mod pipeline;
pub mod policy;
pub mod service;
pub mod standing;

pub use charter::{
    seed_content, sha256_hex, summarize_for_bootstrap, verify_read_only_integrity,
    BOOTSTRAP_MAX_TOKENS, SEED_AGENT_MD, SEED_ANTI_CORRUPTION_MD, SEED_BASELINE_MD,
    SEED_FORGETTING_CURVE_MD, SEED_REDACTION_MD,
};
pub use engine::{run as run_pipeline, ExecMode, ExecOutcome, StepRunner, ToolClass};
pub use forgetting::{access_counts_as_new_day, classify_tier, evaluate_retention};
pub use pipeline::{
    apply_transform, call_targets, ensure_version_advances, parse_semver, resolve_template,
    validate_against_schema, validate_call_graph, validate_dynamic_tool_name,
    validate_pipeline_def, PipelineDef, PipelineStep, ToolCallGraph, TransformOp,
    PIPELINE_MAX_DEPTH, PIPELINE_MAX_STEPS, PIPELINE_MAX_WRITES, PIPELINE_TIMEOUT_MS,
    TEMP_TOOL_DEFAULT_TTL_MIN, TEMP_TOOL_HARD_TTL_MIN, TEMP_TOOL_MAX_ACTIVE_PER_SESSION,
    TEMP_TOOL_MAX_CALLS,
};
pub use policy::{
    compute_line_diff_ratio, extract_policy_yaml, is_parameter_block_only_change,
    parse_and_validate_forgetting_policy, parse_and_validate_redaction_policy,
    validate_charter_revision, validate_rollback_target, ForgettingCurvePolicy, RedactionPolicy,
    CHARTER_MAX_DIFF_RATIO,
};
pub use service::{CharterSummaryItem, CharterUpdateOutcome, EvaBootstrapResult, EvaService};
pub use standing::{
    deterministic_baseline_review_items, govern_standing_tool, merge_review_items,
    rollback_standing_tool, submit_standing_tool, tier_routing_is_explicit, CharterReviewer,
    DeterministicFacts, StandingGovernOutcome, StandingSubmitOutcome, MAX_STANDING_TOOLS,
    REVIEW_NOT_EVALUATED,
};
