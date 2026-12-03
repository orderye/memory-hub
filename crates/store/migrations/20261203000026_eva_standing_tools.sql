-- 迁移 000026: Eva Phase 3（常态工具注册表、版本快照与 12 项独立评审记录）

create table if not exists eva_dynamic_tools (
    id uuid primary key,
    account_id text not null,
    name text not null,
    active_version text not null,
    origin text not null default 'eva_standing' check (origin in ('builtin_standing', 'eva_standing')),
    status text not null default 'active' check (status in ('active', 'deprecated', 'suspended', 'retired')),
    call_count bigint not null default 0 check (call_count >= 0),
    fail_count bigint not null default 0 check (fail_count >= 0),
    last_called_at timestamptz,
    created_by text not null,
    created_at timestamptz not null default now(),
    updated_at timestamptz not null default now(),
    unique (account_id, name)
);

create index if not exists idx_eva_tools_acct_status
    on eva_dynamic_tools (account_id, status);

create table if not exists eva_tool_versions (
    id uuid primary key,
    tool_id uuid not null,
    account_id text not null,
    name text not null,
    version text not null,
    description text not null,
    input_schema jsonb not null,
    pipeline_def jsonb not null,
    test_cases jsonb not null,
    status text not null default 'submitted' check (status in ('submitted', 'active', 'superseded', 'rejected')),
    created_by text not null,
    created_at timestamptz not null default now()
);

create index if not exists idx_eva_tool_versions_acct_name
    on eva_tool_versions (account_id, name, created_at desc);

create table if not exists eva_tool_reviews (
    id uuid primary key,
    account_id text not null,
    target_kind text not null,
    target_name text not null,
    version text not null,
    deterministic_passed boolean not null,
    dry_run_passed boolean not null,
    review_items jsonb not null,
    verdict text not null check (verdict in ('PASS', 'REJECT', 'PENDING_HUMAN')),
    reviewer_kind text not null check (reviewer_kind in ('llm', 'deterministic_only')),
    created_at timestamptz not null default now()
);

create index if not exists idx_eva_reviews_acct_target
    on eva_tool_reviews (account_id, target_name, created_at desc);
