-- 迁移 000027: Eva 治理面加固（并发防线 + 审批生命周期 + 审计只追加）
--
-- 背景（详见 docs/architecture/EVA-REFACTOR-UPGRADE-PLAN.md §3 F04/F17）：
-- 1. 规程版本链与工具版本表此前没有任何唯一约束，"批准 + 并发修订"可以写出两个
--    同号版本或两个 active；
-- 2. 审批的"读-判-写"不在同一事务内，同一条 can 被批准两次；
-- 3. 常态工具降级/下线此前绕过治理（F03），新增 `tool_lifecycle` 审批种类；
-- 4. `eva_tool_audit_logs` 没有只追加约束，与 audit_log 的纪律不一致。

-- ===== 1. 规程版本链 =====
create unique index if not exists uq_eva_charter_acct_target_ver
    on eva_charter_versions (account_id, target, version);

-- 每个 (account, target) 只允许一行 active：并发激活不可能同时成功
create unique index if not exists uq_eva_charter_one_active
    on eva_charter_versions (account_id, target)
    where status = 'active';

-- ===== 2. 常态工具版本 =====
create unique index if not exists uq_eva_tool_versions_acct_name_ver
    on eva_tool_versions (account_id, name, version);

-- ===== 3. 审批：新增 tool_lifecycle 种类与 processing/superseded 状态 =====
-- processing：已被某个处理者认领（CAS），避免同一审批被并发执行两次；
-- superseded：审批所基于的父版本已不是当前版本，自动作废，需重新提交。
alter table eva_pending_approvals
    drop constraint if exists eva_pending_approvals_kind_check;
alter table eva_pending_approvals
    add constraint eva_pending_approvals_kind_check
    check (kind in ('charter_update', 'standing_tool', 'memory_batch',
                    'restore_replace', 'tool_lifecycle'));

alter table eva_pending_approvals
    drop constraint if exists eva_pending_approvals_status_check;
alter table eva_pending_approvals
    add constraint eva_pending_approvals_status_check
    check (status in ('pending', 'processing', 'approved', 'rejected', 'superseded'));

-- ===== 4. 审计只追加（BL-02 / AC-14）=====
-- 与 audit_log 同一形态：audit_writer 只能 insert/select，不能改也不能删。
do $$
begin
    if exists (select 1 from pg_roles where rolname = 'audit_writer') then
        revoke update, delete, truncate on table eva_tool_audit_logs from audit_writer;
        grant insert, select on table eva_tool_audit_logs to audit_writer;
    end if;
end $$;
