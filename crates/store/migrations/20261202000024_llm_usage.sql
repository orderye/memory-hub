-- 迁移 000024: LLM 调用成本事件
--
-- 每次认知抽取/未来 Dreaming 模型调用记录 tokens、耗时、模型、成功/错误。
-- 供 memory_cost_status 成本面板聚合；不记录 prompt/会话正文。

create table if not exists llm_usage (
    id uuid primary key,
    namespace text not null references namespaces(namespace) on delete cascade,
    agent_id text not null,
    operation text not null,
    model text not null,
    prompt_tokens bigint not null default 0 check (prompt_tokens >= 0),
    completion_tokens bigint not null default 0 check (completion_tokens >= 0),
    latency_ms bigint not null default 0 check (latency_ms >= 0),
    ok boolean not null,
    error_code text,
    created_at timestamptz not null default now()
);

create index if not exists idx_llm_usage_ns_created
    on llm_usage (namespace, created_at desc);

create index if not exists idx_llm_usage_model_created
    on llm_usage (model, created_at desc);

comment on table llm_usage is
  'LLM 调用成本事件：tokens/耗时/模型/成功失败；不含 prompt 与会话正文';
