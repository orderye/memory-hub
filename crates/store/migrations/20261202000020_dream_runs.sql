-- 迁移 000020: Dreaming 运行审计与游标
--
-- 每轮回放写一行：输入游标、扫描会话数、产出 notes/提案数、模型、tokens、
-- 状态与错误。游标只在成功/部分成功后推进，失败可重试。
--
-- 不修改历史迁移；回滚：drop table if exists dream_runs;

create table if not exists dream_runs (
    id uuid primary key,
    namespace text not null references namespaces(namespace) on delete cascade,
    mode text not null check (mode in ('propose', 'auto')),
    model text,
    cursor_before text,
    cursor_after text,
    sessions_scanned int not null default 0 check (sessions_scanned >= 0),
    notes_created int not null default 0 check (notes_created >= 0),
    notes_updated int not null default 0 check (notes_updated >= 0),
    notes_uncertain int not null default 0 check (notes_uncertain >= 0),
    pages_built int not null default 0 check (pages_built >= 0),
    proposals_created int not null default 0 check (proposals_created >= 0),
    tokens_in bigint,
    tokens_out bigint,
    status text not null check (status in ('running', 'succeeded', 'partial', 'failed')),
    error text,
    started_at timestamptz not null,
    finished_at timestamptz
);

create index if not exists idx_dream_runs_namespace_started
    on dream_runs (namespace, started_at desc);

comment on table dream_runs is
  'Dreaming 运行审计：输入/输出游标、计数、模型、成本与错误；游标只在成功后推进';
