//! 条款对账表源码门禁：**核心文件里的每一条编号条款，都必须回答"谁来检查"**。
//!
//! 背景：`docs/eva/` 下五份核心文件先被写成规范，Phase 1–4 再按文件章节落地，
//! 条款与机器检查之间没有常驻对账动作。结果是宪法替 TCB 承诺了它没做的事
//! （例如 `BL-11` 写 `memory_put` 强制过凭证闸门，实际不过）。
//!
//! 本测试做三件事：
//! 1. 从编译期内嵌的核心文件原文里抽出全部条款编号（`BL-*` / `AC-*` / `RD-*` / `FC-*` / `AG-*`）；
//! 2. 与下方 `LEDGER` 逐条对照：文档里有、表里没有 → 失败；表里有、文档已删 → 失败；
//! 3. 状态为 `MachineChecked` 的条目，断言它声明的测试名在 `crates/` 源码里真实存在，
//!    防止"登记了检查、检查却被删掉"。
//!
//! 维护规则（与 `AGENTS.md` 的"新增东西的标准动作"一致）：
//! - 往核心文件里加一条编号条款 → 必须同时在本表加一行，并回答"谁来检查"；
//! - 完成一个 `Gap` → 把状态改成 `MachineChecked` 或 `Convention` 并写上测试名 / 原因。

use mem_core::eva::{
    SEED_AGENT_MD, SEED_ANTI_CORRUPTION_MD, SEED_BASELINE_MD, SEED_FORGETTING_CURVE_MD,
    SEED_REDACTION_MD,
};
use std::collections::BTreeSet;

/// 条款的检查状态。
#[derive(Debug, Clone, Copy)]
enum Status {
    /// 有机器检查：值为测试函数名（必须能在 `crates/` 下找到 `fn <name>`）
    MachineChecked(&'static str),
    /// 明确是约定、不做机器检查：必须写清为什么
    Convention(&'static str),
    /// 设计上只能由人执行（控制台审批等）
    HumanOnly(&'static str),
    /// 已知缺口：挂在重构方案的某个阶段
    Gap(&'static str),
}

/// 一条条款的对账记录
struct Clause {
    id: &'static str,
    status: Status,
}

/// 核对表：核心文件里出现的每个条款编号都必须在这里出现一次。
///
/// 编号顺序与核心文件一致，便于人工比对。
fn ledger() -> Vec<Clause> {
    use Status::*;
    vec![
        // ===== 《准线》BASELINE =====
        Clause {
            id: "BL-01",
            status: Convention("最高目标：长期对齐与系统健康优先，属于设计意图，无可执行判据"),
        },
        Clause {
            id: "BL-02",
            status: MachineChecked("test_bootstrap_and_strict_vs_delegated_charter_update"),
        },
        Clause {
            id: "BL-03",
            status: Gap("Stage 2.7：Eva 自身 6 处静默降级尚未清理"),
        },
        Clause {
            id: "BL-04",
            status: MachineChecked("test_eva_bootstrap_gate_blocks_write_until_bootstrapped"),
        },
        Clause {
            id: "BL-05",
            status: MachineChecked(
                "test_eva_temp_tool_declarative_pipeline_lifecycle_and_isolation",
            ),
        },
        Clause {
            id: "BL-06",
            status: Gap("Stage 1.1：memory_put 凭证闸门按三态开关接入"),
        },
        Clause {
            id: "BL-07",
            status: MachineChecked(
                "test_eva_standing_tool_governance_strict_vs_delegated_and_reject",
            ),
        },
        Clause {
            id: "BL-08",
            status: MachineChecked("test_restore_replace_requires_human_confirmation"),
        },
        Clause {
            id: "BL-09",
            status: MachineChecked("test_tool_rollback_restores_previous_version"),
        },
        Clause {
            id: "BL-10",
            status: MachineChecked("test_pipeline_rejects_shadowing_cycle_and_credentials"),
        },
        Clause {
            id: "BL-11",
            status: MachineChecked("test_tool_count_and_names"),
        },
        Clause {
            id: "BL-12",
            status: MachineChecked("test_pipeline_rejects_shadowing_cycle_and_credentials"),
        },
        Clause {
            id: "BL-13",
            status: MachineChecked("test_embedded_constitution_matches_human_pin"),
        },
        Clause {
            id: "BL-14",
            status: HumanOnly("修改只读宪法只能由人类在仓库 PR 中完成；运行时只记录提案"),
        },
        // ===== 《防腐》ANTI_CORRUPTION =====
        Clause {
            id: "AC-01",
            status: MachineChecked("test_pipeline_rejects_shadowing_cycle_and_credentials"),
        },
        Clause {
            id: "AC-02",
            status: MachineChecked("test_semi_auto_policy_merges_high_similarity"),
        },
        Clause {
            id: "AC-03",
            status: Convention("事实与噪音隔离是写入策略，由 Agent 规程约束，无机器判据"),
        },
        Clause {
            id: "AC-04",
            status: Convention("已降级为约定：仓内没有批量软归档入口，阈值检查无对象可挂"),
        },
        Clause { id: "AC-05", status: MachineChecked("test_provenance_cannot_be_raised_silently") },
        Clause {
            id: "AC-06",
            status: MachineChecked("test_tier_scope_is_pushed_down_to_store"),
        },
        Clause {
            id: "AC-07",
            status: MachineChecked("test_pipeline_rejects_shadowing_cycle_and_credentials"),
        },
        Clause {
            id: "AC-08",
            status: MachineChecked("test_standing_submit_rejects_duplicate_call_signature"),
        },
        Clause {
            id: "AC-09",
            status: MachineChecked(
                "test_eva_maintenance_updates_tiers_and_degrades_unhealthy_tools",
            ),
        },
        Clause {
            id: "AC-10",
            status: MachineChecked(
                "test_eva_temp_tool_declarative_pipeline_lifecycle_and_isolation",
            ),
        },
        Clause {
            id: "AC-11",
            status: MachineChecked("test_promotion_hint_after_repeat_create"),
        },
        Clause {
            id: "AC-12",
            status: MachineChecked("test_pipeline_rejects_shadowing_cycle_and_credentials"),
        },
        Clause {
            id: "AC-13",
            status: Gap("Stage 1.4：ExecBudget 跨层共享与传递闭包环校验"),
        },
        Clause {
            id: "AC-14",
            status: Gap("Stage 2.6 余项：affected_ids 仍未采集（版本/耗时/状态已补）"),
        },
        Clause {
            id: "AC-15",
            status: MachineChecked("test_extract_items_rejects_malformed_and_out_of_range"),
        },
        Clause {
            id: "AC-16",
            status: MachineChecked("test_rollback_target_must_still_satisfy_current_gates"),
        },
        Clause {
            id: "AC-17",
            status: MachineChecked("test_bootstrap_sessions_expire_and_clear"),
        },
        // ===== 《脱敏》REDACTION =====
        Clause {
            id: "RD-01",
            status: MachineChecked("every_vendor_pattern_is_blocked_and_redacted"),
        },
        Clause {
            id: "RD-02",
            status: MachineChecked("test_evidence_retention_zero_means_forever"),
        },
        Clause {
            id: "RD-03",
            status: MachineChecked("every_vendor_pattern_is_blocked_and_redacted"),
        },
        Clause {
            id: "RD-04",
            status: MachineChecked("test_redacts_personal_data"),
        },
        Clause {
            id: "RD-05",
            status: Convention("防编码绕过依赖 credential.rs 的模式覆盖，无独立判据"),
        },
        Clause {
            id: "RD-06",
            status: Gap("Stage 1.1/1.2：原始 memory_put 与规程修订内容的写入闸门"),
        },
        Clause {
            id: "RD-07",
            status: Gap("Stage 1.2：规程全文外发前的脱敏"),
        },
        Clause {
            id: "RD-08",
            status: MachineChecked("test_pipeline_rejects_shadowing_cycle_and_credentials"),
        },
        Clause { id: "RD-09", status: MachineChecked("test_custom_rules_rejected_until_wired") },
        Clause {
            id: "RD-10",
            status: Convention("占位符与别名约定由 RD-04 的测试间接覆盖"),
        },
        Clause {
            id: "RD-11",
            status: Convention("修订场景说明，无独立判据"),
        },
        Clause {
            id: "RD-12",
            status: MachineChecked("test_seed_policies_parse_and_validate"),
        },
        // ===== 《遗忘曲线》FORGETTING_CURVE =====
        Clause {
            id: "FC-01",
            status: Convention("职责分离（分层只路由、不打分）由代码结构保证，无独立判据"),
        },
        Clause {
            id: "FC-02",
            status: MachineChecked(
                "test_eva_maintenance_updates_tiers_and_degrades_unhealthy_tools",
            ),
        },
        Clause {
            id: "FC-03",
            status: MachineChecked("test_record_access_bumps_count_without_version_or_updated_at"),
        },
        Clause { id: "FC-04", status: MachineChecked("test_same_day_access_does_not_count") },
        Clause { id: "FC-05", status: MachineChecked("test_active_intention_stays_in_l0") },
        Clause { id: "FC-06", status: Convention("检索唤醒已由 record_access + 分层刷新共同实现；正面采纳（context_feedback）计入访问仍是独立需求，见 TASK_POOL") },
        Clause {
            id: "FC-07",
            status: MachineChecked("test_tier_scope_filter_is_pushed_down"),
        },
        Clause {
            id: "FC-08",
            status: MachineChecked("test_tier_scope_is_pushed_down_to_store"),
        },
        Clause {
            id: "FC-09",
            status: MachineChecked(
                "test_eva_maintenance_updates_tiers_and_degrades_unhealthy_tools",
            ),
        },
        Clause {
            id: "FC-10",
            status: Convention("修订场景说明：调参依据是评测结果，不是单条判据"),
        },
        Clause {
            id: "FC-11",
            status: MachineChecked("test_seed_policies_parse_and_validate"),
        },
        Clause {
            id: "FC-12",
            status: Convention("异常自愈靠 rollback 动作，已由 AC-16 的回滚测试覆盖"),
        },
        // ===== 《Agent》AGENT =====
        Clause {
            id: "AG-01",
            status: Convention("身份设定，注入到的 SERVER_INSTRUCTIONS 由 bootstrap 测试间接覆盖"),
        },
        Clause {
            id: "AG-02",
            status: Convention("人格基调属于注入给模型的指令文本，无服务端判据"),
        },
        Clause {
            id: "AG-03",
            status: MachineChecked("test_eva_bootstrap_gate_blocks_write_until_bootstrapped"),
        },
        Clause {
            id: "AG-04",
            status: Convention("接力纪律是行为要求，由写入 envelope 与审计间接体现"),
        },
        Clause {
            id: "AG-05",
            status: MachineChecked("test_tier_scope_is_pushed_down_to_store"),
        },
        Clause {
            id: "AG-06",
            status: Convention("写入四步决策是 Agent 侧流程，服务端只保证闸门存在"),
        },
        Clause {
            id: "AG-07",
            status: Convention("合并/归档纪律，由整合与软归档实现间接覆盖"),
        },
        Clause {
            id: "AG-08",
            status: MachineChecked(
                "test_eva_standing_tool_governance_strict_vs_delegated_and_reject",
            ),
        },
        Clause {
            id: "AG-09",
            status: MachineChecked(
                "test_eva_maintenance_updates_tiers_and_degrades_unhealthy_tools",
            ),
        },
        Clause {
            id: "AG-10",
            status: MachineChecked("test_pipeline_rejects_shadowing_cycle_and_credentials"),
        },
        Clause {
            id: "AG-11",
            status: MachineChecked("test_bootstrap_and_strict_vs_delegated_charter_update"),
        },
    ]
}

/// 从 Markdown 正文里抽取条款编号（出现在标题或行首加粗处的 `XX-NN`）。
///
/// 只认行首形态（`### `BL-01``、`- `BL-01``、表首列），避免把正文里
/// "见 `BL-07`" 这类引用也算成一条新条款。
fn extract_clause_ids(markdown: &str, prefix: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        // 形态 1：### `BL-01` 标题
        // 形态 2：| `BL-01` 表格行
        // 形态 3：- **`BL-01`** 列表定义
        let candidate = ["### ", "#### ", "| ", "- **"]
            .iter()
            .find_map(|prefix| trimmed.strip_prefix(prefix))
            .map(|rest| rest.trim_start().trim_start_matches('`'));
        let Some(text) = candidate else { continue };
        let Some(rest) = text.strip_prefix(prefix) else {
            continue;
        };
        let Some(num_rest) = rest.strip_prefix('-') else {
            continue;
        };
        let digits: String = num_rest.chars().take_while(char::is_ascii_digit).collect();
        if digits.len() == 2 {
            out.insert(format!("{prefix}-{digits}"));
        }
    }
    out
}

/// 全部核心文件的条款编号
fn all_clause_ids() -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    ids.extend(extract_clause_ids(SEED_BASELINE_MD, "BL"));
    ids.extend(extract_clause_ids(SEED_ANTI_CORRUPTION_MD, "AC"));
    ids.extend(extract_clause_ids(SEED_REDACTION_MD, "RD"));
    ids.extend(extract_clause_ids(SEED_FORGETTING_CURVE_MD, "FC"));
    ids.extend(extract_clause_ids(SEED_AGENT_MD, "AG"));
    ids
}

/// 文档里有、表里没有 → 失败；表里有、文档已删 → 失败。
#[test]
fn test_every_clause_has_a_ledger_entry() {
    let documented = all_clause_ids();
    let ledger = ledger();
    let registered: BTreeSet<String> = ledger.iter().map(|c| c.id.to_string()).collect();

    let missing: Vec<_> = documented.difference(&registered).cloned().collect();
    assert!(
        missing.is_empty(),
        "核心文件里有这些条款没有在条款对账表登记（谁负责检查？）：{missing:?}\n\
         往核心文件加条款时，必须同时在 crates/mem-core/tests/eva_clause_ledger.rs 的 ledger() 里加一行。"
    );

    let stale: Vec<_> = registered.difference(&documented).cloned().collect();
    assert!(
        stale.is_empty(),
        "条款对账表登记了已不存在的条款（核心文件里已删）：{stale:?}"
    );
}

/// 同一编号只允许登记一次
#[test]
fn test_ledger_has_no_duplicates() {
    let ledger = ledger();
    let mut seen = BTreeSet::new();
    for c in &ledger {
        assert!(seen.insert(c.id), "条款 {} 在对账表里重复登记", c.id);
    }
}

/// `MachineChecked` 必须指向真实存在的测试；`Gap` / `Convention` / `HumanOnly` 必须写原因。
#[test]
fn test_machine_checked_names_exist_in_source() {
    let mut sources = String::new();
    collect_sources(std::path::Path::new("../.."), &mut sources);

    let mut missing = Vec::new();
    for c in ledger() {
        match c.status {
            Status::MachineChecked(name) => {
                let needle = format!("fn {name}");
                if !sources.contains(&needle) {
                    missing.push(format!("{} -> {}", c.id, name));
                }
            }
            Status::Convention(reason) | Status::HumanOnly(reason) | Status::Gap(reason) => {
                let r = reason.trim();
                assert!(
                    !r.is_empty() && r.chars().count() >= 8,
                    "条款 {} 的 {} 状态必须写清原因（至少 8 字），实际是 {r:?}",
                    c.id,
                    match c.status {
                        Status::Convention(_) => "Convention",
                        Status::HumanOnly(_) => "HumanOnly",
                        Status::Gap(_) => "Gap",
                        Status::MachineChecked(_) => unreachable!(),
                    }
                );
            }
        }
    }
    assert!(
        missing.is_empty(),
        "这些条款登记为 MachineChecked，但声明的测试函数在 crates/ 下找不到：{missing:?}"
    );
}

/// 把 `crates/` 下全部 `.rs` 源码读成一个字符串（只为做包含判断，不解析）。
fn collect_sources(root: &std::path::Path, out: &mut String) {
    let crates_dir = root.join("crates");
    let mut stack = vec![crates_dir];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                if let Ok(text) = std::fs::read_to_string(&path) {
                    out.push_str(&text);
                    out.push('\n');
                }
            }
        }
    }
}
