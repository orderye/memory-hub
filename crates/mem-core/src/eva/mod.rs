//! Eva 核心治理与认知底座（宪法校验、YAML 参数解析、遗忘曲线分层与双模式服务）

pub mod charter;
pub mod forgetting;
pub mod policy;
pub mod service;

pub use charter::{
    seed_content, sha256_hex, summarize_for_bootstrap, verify_read_only_integrity,
    BOOTSTRAP_MAX_TOKENS, SEED_AGENT_MD, SEED_ANTI_CORRUPTION_MD, SEED_BASELINE_MD,
    SEED_FORGETTING_CURVE_MD, SEED_REDACTION_MD,
};
pub use forgetting::{classify_tier, evaluate_retention};
pub use policy::{
    compute_line_diff_ratio, extract_policy_yaml, parse_and_validate_forgetting_policy,
    parse_and_validate_redaction_policy, validate_charter_revision, ForgettingCurvePolicy,
    RedactionPolicy, CHARTER_MAX_DIFF_RATIO,
};
pub use service::{CharterSummaryItem, CharterUpdateOutcome, EvaBootstrapResult, EvaService};
