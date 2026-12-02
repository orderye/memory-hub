-- 迁移 000019: Dreaming 回放缓冲（opt-in、短期保留）
--
-- 目的：为“空闲时回放会话、整理记忆”提供完整上下文。
--
-- 与 memory_evidence 的边界：
-- - memory_evidence 是写入后不可改的**成因摘要**（默认 500 字、脱敏、可审计）；
-- - dream_transcripts 是**可回放缓冲**（完整轮次、脱敏、TTL 到期硬删、默认不进备份）。
--
-- 默认关闭：只有显式开启 HUB_DREAMING_TRANSCRIPTS=ephemeral 的部署才会写入。
-- 不修改历史迁移；回滚：drop table if exists dream_transcripts;

create table if not exists dream_transcripts (
    id uuid primary key,
    namespace text not null references namespaces(namespace) on delete cascade,
    session_id text not null,
    turn_index int not null check (turn_index >= 0),
    role text not null check (role in ('user', 'assistant', 'system', 'tool')),
    content text not null check (char_length(content) > 0),
    content_hash text not null,
    source_agent text not null,
    occurred_at timestamptz not null,
    expires_at timestamptz not null,
    created_at timestamptz not null default now(),
    -- 同一会话同一轮同一内容只保留一份：网络重试/重复提交幂等
    unique (namespace, session_id, turn_index, content_hash)
);

create index if not exists idx_dream_transcripts_session
    on dream_transcripts (namespace, session_id, turn_index);

create index if not exists idx_dream_transcripts_expiry
    on dream_transcripts (expires_at);

comment on table dream_transcripts is
  'Dreaming 回放缓冲：脱敏后的会话轮次；opt-in、TTL 硬删、默认不进备份';
