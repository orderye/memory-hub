-- 迁移 000025: Eva Phase 1（分层记忆字段、双治理模式、受控规程版本链、待审批队列、审计日志）

alter table memories
    add column if not exists provenance text not null default 'user_stated'
        check (provenance in ('user_stated', 'tool_verified', 'model_inferred')),
    add column if not exists pinned boolean not null default false,
    add column if not exists last_accessed_at timestamptz,
    add column if not exists spaced_access_count integer not null default 0 check (spaced_access_count >= 0),
    add column if not exists retention_tier text not null default 'L1'
        check (retention_tier in ('L0', 'L1', 'L2', 'L3'));

create index if not exists idx_memories_ns_tier_status
    on memories (namespace, retention_tier, status);

create table if not exists eva_governance_modes (
    account_id text primary key,
    mode text not null check (mode in ('strict_approval', 'delegated_autonomy')),
    initialized_by text not null,
    initialized_at timestamptz not null default now(),
    updated_by text not null,
    updated_at timestamptz not null default now(),
    reason text not null default ''
);

create table if not exists eva_charter_versions (
    id uuid primary key,
    account_id text not null,
    target text not null check (target in ('agent', 'redaction', 'forgetting_curve', 'baseline', 'anti_corruption')),
    version integer not null check (version >= 1),
    content text not null,
    sha256 text not null,
    policy_yaml text,
    reason text not null,
    status text not null default 'active' check (status in ('active', 'superseded', 'proposal', 'rolled_back')),
    parent_version_id uuid,
    created_by text not null,
    created_at timestamptz not null default now()
);

create index if not exists idx_eva_charter_acct_target_ver
    on eva_charter_versions (account_id, target, version desc);

create table if not exists eva_pending_approvals (
    id uuid primary key,
    account_id text not null,
    kind text not null check (kind in ('charter_update', 'standing_tool', 'memory_batch', 'restore_replace')),
    target text not null,
    payload jsonb not null,
    review_report jsonb,
    status text not null default 'pending' check (status in ('pending', 'approved', 'rejected')),
    requested_by text not null,
    created_at timestamptz not null default now(),
    resolved_by text,
    resolved_at timestamptz,
    resolution_note text
);

create index if not exists idx_eva_approvals_acct_status
    on eva_pending_approvals (account_id, status, created_at desc);

create table if not exists eva_tool_audit_logs (
    id uuid primary key,
    account_id text not null,
    session_id text,
    agent_id text not null,
    client_info text,
    tool_name text not null,
    status text not null,
    duration_ms bigint not null default 0 check (duration_ms >= 0),
    affected_ids jsonb,
    created_at timestamptz not null default now()
);

create index if not exists idx_eva_audit_acct_created
    on eva_tool_audit_logs (account_id, created_at desc);
