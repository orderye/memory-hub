-- 迁移 000028: Eva 审计版本与工具回滚指针
--
-- 1. `eva_tool_audit_logs.tool_version`：审计能回答"当时跑的是哪个版本"（AC-14）；
-- 2. `eva_dynamic_tools.previous_version`：常态工具保留上一稳定版本，支持回滚（BL-09）；
-- 3. `eva_governance_modes.constitution_sha256`：账户确认过的宪法指纹（BL-13，
--    二进制升级带来宪法变更时要求重新确认）。

alter table eva_tool_audit_logs
    add column if not exists tool_version text;

alter table eva_dynamic_tools
    add column if not exists previous_version text;

alter table eva_governance_modes
    add column if not exists constitution_sha256 text;
