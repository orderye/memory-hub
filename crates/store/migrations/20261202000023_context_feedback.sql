-- 迁移 000023: Injected Context 使用反馈
--
-- 记录调用方是否真的使用了注入的记忆/上下文；用于评估注入质量、调排序与成本面板。
-- 反馈是审计数据，不是事实源；删除记忆时 memory_id 置空但保留聚合行。

create table if not exists memory_context_feedback (
    id uuid primary key,
    namespace text not null references namespaces(namespace) on delete cascade,
    agent_id text not null,
    context_id uuid not null,
    memory_id uuid references memories(id) on delete set null,
    used boolean not null,
    note text,
    created_at timestamptz not null default now()
);

create index if not exists idx_context_feedback_ns_created
    on memory_context_feedback (namespace, created_at desc);

create index if not exists idx_context_feedback_context
    on memory_context_feedback (context_id);

comment on table memory_context_feedback is
  'Injected Context 使用反馈：上下文/记忆是否被实际使用，供质量与排序评估';
