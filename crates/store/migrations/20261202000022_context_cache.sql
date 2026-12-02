-- 迁移 000022: Injected Context 缓存
--
-- 目的：新会话开头的 `memory_context_get` 不现场调用模型，只做确定性排序与预算裁剪；
-- 结果按 (namespace, agent) 缓存短 TTL，写入/页面重建后可通过 refresh 立即重建。
--
-- 缓存不是事实源：payload 可以由 memories/pages 随时重算；过期即可删除。
-- 不修改历史迁移；回滚：drop table if exists memory_context_cache;

create table if not exists memory_context_cache (
    namespace text not null references namespaces(namespace) on delete cascade,
    agent_id text not null,
    payload jsonb not null,
    built_at timestamptz not null,
    expires_at timestamptz not null,
    primary key (namespace, agent_id)
);

create index if not exists idx_memory_context_cache_expiry
    on memory_context_cache (expires_at);

comment on table memory_context_cache is
  'Injected Context 短 TTL 缓存：由 memories/pages 确定性重算，不是事实源';
