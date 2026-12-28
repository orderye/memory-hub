#![forbid(unsafe_code)]

//! 多智能体长期记忆服务 MCP 服务器主入口
//!
//! 装配链路：
//! 配置 → 脱敏日志 → 存储（PostgreSQL / 内存）→ 嵌入器 → 混合检索 →
//! 三大服务（存取 / 备份 / 整合）→ MCP 工具分发 → 传输层（HTTP + stdio）。

use anyhow::{anyhow, Result};
use async_trait::async_trait;
use common::{AppConfig, AuthCtx};
use consolidation::DefaultIntegrationService;
use mcp::transport::{mcp_router, run_stdio, BootstrapSessions, McpTransportState};
use mcp::ToolDispatcher;
use mem_core::{
    ChatCognitiveService, CodingMemoryService, CognitiveGovernanceMode, CognitivePolicy,
    DefaultBackupService, DefaultMemoryService, Embedder, GrantChecker, MemoryHubStore,
    TokenIntrospector, WorkingMemoryService,
};
use std::sync::Arc;
use store::{InMemoryHubStore, PostgresHubStore};
use tracing::{info, warn};

#[cfg(all(feature = "jemalloc", not(target_env = "msvc")))]
use tikv_jemallocator::Jemalloc;

#[cfg(all(feature = "jemalloc", not(target_env = "msvc")))]
#[global_allocator]
static GLOBAL: Jemalloc = Jemalloc;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let rt = common::build_runtime()?;
    rt.block_on(async_main())
}

async fn async_main() -> Result<(), Box<dyn std::error::Error>> {
    let mode = std::env::var("HUB_SERVE_MODE").unwrap_or_else(|_| "http".to_string());
    let is_stdio = mode == "stdio" || mode == "dual";
    // 强制脱敏日志（LOG_REDACTION=always，不可关闭；stdio 模式下输出定向至 stderr，防破坏 stdout 的 JSON-RPC 帧流）
    common::init_tracing_with_stdio(is_stdio);

    let cfg = AppConfig::from_env()?;
    info!(config = %cfg.redacted_summary(), "记忆中枢 MCP Server 启动中");
    info!(
        profile = %cfg.deployment_profile.as_str(),
        label = cfg.deployment_profile.label_zh(),
        embedding_enabled = cfg.embedding_enabled(),
        "部署模式"
    );

    // ===== 存储 =====
    let (store, dreaming_store, transcript_store, page_store, context_store, shared_rate_store) =
        build_store(&cfg).await?;
    info!(mode = %store::storage_mode_label(cfg_is_pg(&cfg)), "存储已就绪");

    // ===== 内嵌后台作业（可选，HUB_EMBEDDED_WORKER=1）=====
    // backup-worker 的常驻作业改在本进程内按同一 cron 与租约运行，
    // 部署从三进程收敛为两进程；不新增任何进程，lite 的清扫关闭默认值照常生效。
    // 内存存储由 EmbeddedJobs::new 拒绝（没有备份意义）。
    if cfg.embedded_worker {
        let rate_store = shared_rate_store.clone().ok_or_else(|| {
            anyhow!("内嵌作业需要 PostgreSQL 租约存储；内存模式不支持 HUB_EMBEDDED_WORKER=1")
        })?;
        let _jobs_handle = worker::embedded::spawn_embedded(
            store.clone(),
            Some(dreaming_store.clone()),
            Some(transcript_store.clone()),
            Some(page_store.clone()),
            rate_store,
            &cfg,
        )?;
    }

    // ===== 嵌入器 =====
    let embedder: Arc<dyn Embedder> = embed::build_from_config(&cfg)?;
    info!(provider = %cfg.embed_provider, dim = cfg.embed_dim, "嵌入器已就绪");

    // 语义能力未就绪必须**响亮**地声明：伪向量下检索退化为词法匹配，
    // 把它当成"语义检索已上线"会让验收结论失真（此前正是这个问题）。
    if !cfg.semantic_ready() {
        warn!(
            provider = %cfg.embed_provider,
            "语义检索能力未就绪：当前嵌入器为伪向量，检索退化为词法匹配，\
             语义召回与语义阈值均不可用；生产请配置 HUB_EMBED_PROVIDER=http 与真实嵌入服务"
        );
    }

    // ===== 访问控制 =====
    let access: Arc<dyn mem_core::AccessChecker> = Arc::new(GrantChecker::new(store.clone()));

    // ===== 检索与服务 =====
    let mut retriever = retrieval::HybridRetriever::new(
        store.clone(),
        embedder.clone(),
        cfg.retrieval_fts_k,
        cfg.retrieval_vec_k,
        cfg.score_weights,
        cfg.mmr_lambda,
        cfg.soft_timeout_ms,
    );
    if let Some(tau) = cfg.retrieval_recency_tau_days {
        retriever = retriever.with_recency_tau(tau);
    }
    let scene_mode = match cfg.retrieval_scene_mode.as_str() {
        "prefer" => mem_core::SceneMode::Prefer,
        _ => mem_core::SceneMode::Strict,
    };
    retriever = retriever.with_scene_mode(scene_mode);
    if !cfg.retrieval_scene_weight_profiles.is_empty() {
        let mut profiles = std::collections::HashMap::new();
        for (name, weights) in &cfg.retrieval_scene_weight_profiles {
            let scene = match name.as_str() {
                "chat" => mem_core::MemoryScene::Chat,
                "working" => mem_core::MemoryScene::Working,
                "coding" => mem_core::MemoryScene::Coding,
                other => {
                    return Err(format!("未知的场景权重 profile：{other}").into());
                }
            };
            profiles.insert(scene, *weights);
        }
        info!(
            profiles = cfg.retrieval_scene_weight_profiles.len(),
            "已启用分场景权重 profile"
        );
        retriever = retriever.with_scene_weight_profiles(profiles);
    }

    // ===== 默认拒绝阈值 =====
    // 0 表示显式关闭；否则在调用方未给 min_score 时生效，
    // 低于阈值的候选一律丢弃（无可信候选时返回"无可靠匹配"）。
    if cfg.retrieval_min_score > 0.0 {
        retriever = retriever.with_default_min_score(Some(cfg.retrieval_min_score));
        info!(
            min_score = cfg.retrieval_min_score,
            "已启用默认最小可信分（域外拒绝阈值）"
        );
    }
    if !cfg.retrieval_scene_min_scores.is_empty() {
        let mut profiles = std::collections::HashMap::new();
        for (name, value) in &cfg.retrieval_scene_min_scores {
            let scene = match name.as_str() {
                "chat" => mem_core::MemoryScene::Chat,
                "working" => mem_core::MemoryScene::Working,
                "coding" => mem_core::MemoryScene::Coding,
                other => {
                    return Err(format!("未知的场景阈值 profile：{other}").into());
                }
            };
            profiles.insert(scene, *value);
        }
        retriever = retriever.with_scene_min_scores(profiles);
    }

    info!(scene_mode = %cfg.retrieval_scene_mode, "检索场景模式");
    let retriever = Arc::new(retriever);
    // 访问事实异步写回（`FC-04`）：检索热路径只投递，写库由后台批处理
    let (access_telemetry, access_rx) = mem_core::AccessTelemetry::channel();
    {
        let writer_store = store.clone();
        tokio::spawn(async move {
            mem_core::run_access_writer(access_rx, move |namespace, ids, at| {
                let store = writer_store.clone();
                async move { store.record_access(&namespace, &ids, at).await }
            })
            .await;
        });
    }
    let memory_service = Arc::new(
        DefaultMemoryService::new(store.clone(), embedder.clone(), access.clone())
            .with_retriever(retriever)
            .with_context_cache(context_store.clone())
            .with_relations(store.clone())
            .with_write_gate(mem_core::WriteGate::parse(&cfg.eva_write_gate))
            .with_access_telemetry(access_telemetry),
    );
    let backup_service = Arc::new(DefaultBackupService::new(store.clone(), access.clone()));
    // 整合模式来自配置：默认纯本地规则整合，不会因为配置了检索 embedding 就自动启用向量整合
    let consolidation_mode = common::ConsolidationMode::parse(&cfg.consolidation_mode)
        .map_err(|e| anyhow::anyhow!("HUB_CONSOLIDATION_MODE 非法: {}", e))?;
    let consolidation_fallback = common::ConsolidationFallback::parse(&cfg.consolidation_fallback)
        .map_err(|e| anyhow::anyhow!("HUB_CONSOLIDATION_FALLBACK 非法: {}", e))?;
    let consolidation_limits = consolidation::CandidateLimits {
        max_embed_entries: cfg.consolidation_embed_top_k,
        ..consolidation::CandidateLimits::default()
    };
    info!(
        mode = %consolidation_mode.as_str(),
        fallback = %consolidation_fallback.as_str(),
        allow_mode_override = cfg.consolidation_allow_mode_override,
        embed_top_k = cfg.consolidation_embed_top_k,
        embed_min_similarity_calibrated = cfg.consolidation_embed_min_similarity.is_some(),
        "记忆整合候选策略已就绪"
    );
    let mut integration = DefaultIntegrationService::new(
        store.clone(),
        access.clone(),
        cfg.integrate_sim_threshold,
        cfg.integrate_max_proposals,
    )
    .with_mode(
        consolidation_mode,
        consolidation_fallback,
        consolidation_limits,
        cfg.consolidation_lexical_min_similarity,
    )
    // 有界扫描：单命名空间一次最多装载 N 条活跃条目（报告里标 truncated）
    .with_scan_limit(cfg.integration_scan_max_entries);
    // 向量模式必须真的拿到嵌入器，否则 memory_integrate_scan 的 hybrid 会**恒降级**
    // （此前只有 memory_consolidate 注入了嵌入器，两个整合入口能力不一致）。
    // 纯规则模式不受影响：引擎的 embedding_allowed() 在 Rules 下恒为 false。
    if cfg.embedding_enabled() {
        integration = integration.with_embedder(embedder.clone());
    }
    let integration_service = Arc::new(integration);

    let working_memory =
        Arc::new(WorkingMemoryService::new(store.clone()).with_access(access.clone()));
    let coding_memory =
        Arc::new(CodingMemoryService::new(store.clone()).with_access(access.clone()));
    // 认知抽取器默认**不装配**。三种模式：
    // - disabled：不构造 ChatCognitiveService，cognitive_chat_propose 明确不可用；
    // - mock：占位实现，仅限开发；
    // - llm：真实模型抽取，必须显式配置 HUB_LLM_ENDPOINT / HUB_LLM_MODEL。
    let cognitive_extractor_mode = common::CognitiveExtractorMode::parse(&cfg.cognitive_extractor)
        .map_err(|e| anyhow::anyhow!("HUB_COGNITIVE_EXTRACTOR 非法: {}", e))?;
    let extractor: Option<Arc<dyn mem_core::ChatCognitiveExtractor>> =
        match cognitive_extractor_mode {
            common::CognitiveExtractorMode::Disabled => {
                info!(
                mode = cognitive_extractor_mode.as_str(),
                "认知抽取器未启用：cognitive_chat_propose 将返回 E_METHOD_NOT_FOUND，不写证据/提案"
            );
                None
            }
            common::CognitiveExtractorMode::Mock => {
                warn!(
                    mode = cognitive_extractor_mode.as_str(),
                    "认知抽取器使用 MockChatCognitiveExtractor（占位实现，仅限开发）：\
                 它会写入证据与认知提案，但不理解对话内容"
                );
                Some(Arc::new(
                    mem_core::testing::MockChatCognitiveExtractor::new(),
                ))
            }
            common::CognitiveExtractorMode::Llm => {
                warn!(
                    mode = cognitive_extractor_mode.as_str(),
                    endpoint = cfg.llm_endpoint.as_deref().unwrap_or(""),
                    "认知抽取器使用真实 LLM：会话正文将发往配置的端点"
                );
                Some(Arc::new(
                    llm::LlmCognitiveExtractor::from_config(&cfg)?
                        .with_usage_sink(Arc::new(StoreUsageSink(context_store.clone()))),
                ))
            }
        };
    let transcript_sink = (cfg.dreaming_enabled && cfg.dreaming_transcripts == "ephemeral")
        .then(|| transcript_store.clone());
    let chat_cognitive: Option<Arc<ChatCognitiveService>> = extractor.clone().map(|extractor| {
        let mut service = ChatCognitiveService::new(
            store.clone(),
            extractor,
            CognitivePolicy {
                mode: CognitiveGovernanceMode::Manual,
                evidence_retention_days: cfg.evidence_retention_days,
                ..Default::default()
            },
        )
        .with_access(access.clone());
        if let Some(ts) = transcript_sink {
            service = service.with_transcript_buffer(ts, cfg.dreaming_transcript_ttl_days, 8_000);
        }
        Arc::new(service)
    });
    let dreaming_service: Option<Arc<mem_core::DreamingService>> = if cfg.dreaming_enabled {
        extractor.map(|extractor| {
            Arc::new(
                mem_core::DreamingService::new(
                    dreaming_store,
                    extractor,
                    cfg.dreaming_mode.clone(),
                    cfg.dreaming_max_sessions_per_run,
                    cfg.dreaming_max_notes_per_session,
                    cfg.evidence_retention_days,
                )
                .with_pages(page_store.clone())
                .with_context_cache(context_store.clone()),
            )
        })
    } else {
        None
    };

    let mut dispatcher = ToolDispatcher::new(
        memory_service,
        backup_service,
        integration_service,
        store.clone(),
    )
    .with_consolidation(mcp::ConsolidationParams {
        sim_threshold: cfg.integrate_sim_threshold,
        max_proposals: cfg.integrate_max_proposals,
        mode: consolidation_mode,
        fallback: consolidation_fallback,
        allow_mode_override: cfg.consolidation_allow_mode_override,
        embed_top_k: cfg.consolidation_embed_top_k,
        embed_min_similarity: cfg.consolidation_embed_min_similarity,
        lexical_min_similarity: cfg.consolidation_lexical_min_similarity,
        scan_max_entries: cfg.integration_scan_max_entries,
        stats_ttl_s: cfg.consolidation_stats_ttl_s,
    })
    .with_embedder(embedder.clone())
    .with_working_memory(working_memory)
    .with_coding_memory(coding_memory)
    .with_experience_governance(cfg.experience_verify_min_sources);
    if let Some(service) = dreaming_service {
        dispatcher = dispatcher.with_dreaming(service);
    }
    dispatcher = dispatcher.with_pages(Arc::new(
        mem_core::PageService::new(page_store).with_access(access.clone()),
    ));
    dispatcher = dispatcher.with_context(Arc::new(
        mem_core::ContextService::new(context_store, cfg.context_cache_ttl_s)
            .with_access(access.clone()),
    ));
    if let Some(service) = chat_cognitive {
        dispatcher = dispatcher.with_chat_cognitive(service);
    }
    let has_reviewer_llm =
        cfg.cognitive_extractor == "llm" && cfg.llm_endpoint.is_some() && cfg.llm_model.is_some();
    let mut eva_service = mem_core::EvaService::from_config(
        store.clone(),
        &cfg.eva_governance_mode,
        has_reviewer_llm,
    )
    .with_param_only_autonomy(cfg.eva_param_only_autonomy);
    // `AC-15`：独立评审器只能显式开启；开启后复用 LLM 端点，但每次请求都是独立上下文
    if cfg.eva_reviewer_llm {
        match (&cfg.llm_endpoint, &cfg.llm_model) {
            (Some(endpoint), Some(model)) => {
                let reviewer = llm::LlmCharterReviewer::new(
                    endpoint,
                    model,
                    cfg.llm_api_key.clone(),
                    cfg.llm_timeout_ms,
                    cfg.llm_max_tokens,
                )?;
                eva_service = eva_service.with_reviewer(Arc::new(reviewer));
                info!("Eva 独立评审 LLM 已启用（只回填主观项 10/11/12）");
            }
            _ => {
                return Err(
                    "HUB_EVA_REVIEWER_LLM=true 时必须同时配置 HUB_LLM_ENDPOINT 与 HUB_LLM_MODEL"
                        .into(),
                );
            }
        }
    }
    dispatcher = dispatcher.with_eva(Arc::new(eva_service));
    let dispatcher = Arc::new(dispatcher);

    // ===== 鉴权 =====
    let introspector: Arc<dyn TokenIntrospector> = Arc::new(BearerIntrospector::new(
        cfg.token_secret.clone(),
        cfg.auth_issuer.clone(),
        cfg.resource_uri.clone(),
    ));

    // ===== 限流 =====
    let rate_limiter = Some(build_rate_limiter(&cfg, shared_rate_store));

    // ===== 创界山智能接入层防腐中间件 =====
    #[cfg(feature = "adapter-cjs")]
    let interceptor: Option<Arc<dyn mcp::ToolInterceptor>> = {
        let cjs_cfg = mcp::CjsAdapterConfig::from_env();
        if cjs_cfg.enabled {
            info!(default_world = %cjs_cfg.default_world, "已装配创界山智能接入层防腐中间件");
            Some(Arc::new(mcp::CjsAdapter::new(cjs_cfg)))
        } else {
            None
        }
    };
    #[cfg(not(feature = "adapter-cjs"))]
    let interceptor: Option<Arc<dyn mcp::ToolInterceptor>> = None;

    let state = McpTransportState {
        dispatcher,
        introspector,
        allowed_origins: cfg.allowed_origins.clone(),
        max_request_bytes: cfg.max_request_bytes,
        rate_limiter,
        interceptor,
        capabilities: Arc::new(mcp::transport::CapabilityReport {
            deployment_profile: cfg.deployment_profile.as_str().to_string(),
            // 持久性只取决于存储后端：内存模式重启即失忆，不得对外声称"已持久化"
            storage_durable: cfg.is_postgres(),
            vector_path_enabled: cfg.embedding_enabled(),
            embed_provider: cfg.embed_provider.clone(),
            embed_model: cfg.embed_model.clone(),
            embed_dim: cfg.embed_dim,
            semantic_ready: cfg.semantic_ready(),
            semantic_reason: cfg.semantic_status_reason(),
            default_min_score: cfg.retrieval_min_score,
            scene_min_scores: cfg
                .retrieval_scene_min_scores
                .iter()
                .map(|(k, v)| (k.clone(), *v))
                .collect(),
            consolidation: mcp::transport::ConsolidationCapability {
                mode: consolidation_mode.as_str().to_string(),
                fallback: consolidation_fallback.as_str().to_string(),
                allow_mode_override: cfg.consolidation_allow_mode_override,
                vector_ready: cfg.semantic_ready(),
                threshold_calibrated: cfg.consolidation_embed_min_similarity.is_some(),
            },
        }),
        bootstrap_gate_enabled: cfg.eva_bootstrap_gate,
        bootstrapped_sessions: std::sync::RwLock::new(BootstrapSessions::new(
            std::time::Duration::from_secs(cfg.eva_bootstrap_ttl_s),
        )),
    };

    // ===== 启动方式 =====
    let mode = std::env::var("HUB_SERVE_MODE").unwrap_or_else(|_| "http".to_string());
    match mode.as_str() {
        "stdio" => {
            info!(bind = %cfg.mcp_bind, "以 stdio 模式运行（换行分隔 JSON-RPC）");
            run_stdio(Arc::new(state)).await?;
        }
        "dual" => {
            // 单进程同时服务 HTTP（外部 Agent）与 stdio（桌面本地桥）：
            // 两者共享一份存储/检索/服务图，但会话键按 channel 隔离。
            let state = Arc::new(state);
            let app = mcp_router(state.clone());
            let listener = tokio::net::TcpListener::bind(cfg.mcp_bind)
                .await
                .map_err(|e| anyhow!("绑定 {} 失败: {}", cfg.mcp_bind, e))?;
            info!(bind = %cfg.mcp_bind, "MCP Server 以 dual 模式运行（HTTP + stdio）");
            let http_server = std::future::IntoFuture::into_future(axum::serve(listener, app));
            tokio::pin!(http_server);
            tokio::select! {
                res = &mut http_server => {
                    res.map_err(|e| anyhow!("dual 模式 HTTP 服务退出: {}", e))?;
                }
                stdio_res = run_stdio(state) => {
                    // stdin EOF 或 stdio 本地错误只结束本地循环，不连带停掉外部 HTTP。
                    match stdio_res {
                        Ok(()) => warn!("dual 模式 stdio 通道已结束（stdin EOF），HTTP 继续服务"),
                        Err(e) => warn!(error = %e, "dual 模式 stdio 通道异常结束，HTTP 继续服务"),
                    }
                    http_server
                        .await
                        .map_err(|e| anyhow!("dual 模式 HTTP 服务退出: {}", e))?;
                }
            }
        }
        _ => {
            let app = mcp_router(Arc::new(state));
            let listener = tokio::net::TcpListener::bind(cfg.mcp_bind)
                .await
                .map_err(|e| anyhow!("绑定 {} 失败: {}", cfg.mcp_bind, e))?;
            info!(bind = %cfg.mcp_bind, "MCP Server 监听中（Streamable HTTP）");
            axum::serve(listener, app)
                .await
                .map_err(|e| anyhow!("HTTP 服务退出: {}", e))?;
        }
    }

    Ok(())
}

/// 布尔辅助：是否配置了 PostgreSQL 连接串
fn cfg_is_pg(cfg: &AppConfig) -> bool {
    cfg.db_url.starts_with("postgres://") || cfg.db_url.starts_with("postgresql://")
}

/// 选择限流桶存储：production 的 PG 后端使用共享桶，保证多副本配额一致；
/// lite（单机个人部署）使用进程内桶，省去每个带令牌请求一次 `rate_limit_buckets` upsert，
/// 同时避免同一 Agent 的并发请求在同一桶行上串行等锁。
///
/// 注意：`shared` 同时兼作内嵌后台作业的数据库租约存储，即使 lite 下不把它交给限流器，
/// 也不能在 `build_store` 里省略构造。
fn build_rate_limiter(
    cfg: &AppConfig,
    shared: Option<Arc<dyn common::RateLimitStore>>,
) -> Arc<mcp::transport::RateLimiter> {
    if cfg.deployment_profile.is_lite() {
        info!("限流桶使用进程内存储（lite 档位：单副本，配额不跨进程共享）");
        return mcp::transport::RateLimiter::new(cfg.rate_limit_per_agent_rps);
    }
    match shared {
        Some(shared) => {
            info!("限流桶使用 PostgreSQL 共享存储（多副本配额一致）");
            mcp::transport::RateLimiter::with_store(shared, cfg.rate_limit_per_agent_rps)
        }
        None => mcp::transport::RateLimiter::new(cfg.rate_limit_per_agent_rps),
    }
}

/// 构建存储：PostgreSQL 优先，连接失败时以显式环境变量开关决定是否退回内存。
///
/// 第二个返回值是限流桶的共享存储：PG 模式下复用主存储的同一个连接池，
/// 使多副本 `mcp-server` 对同一 Agent 的配额保持一致（进程内桶会让每个副本
/// 各自放行，等于限流失效）。内存模式返回 None，由调用方退回进程内桶。
async fn build_store(
    cfg: &AppConfig,
) -> Result<(
    Arc<dyn MemoryHubStore>,
    Arc<dyn mem_core::DreamingStore>,
    Arc<dyn mem_core::DreamTranscriptStore>,
    Arc<dyn mem_core::PageStore>,
    Arc<dyn mem_core::ContextStore>,
    Option<Arc<dyn common::RateLimitStore>>,
)> {
    if cfg_is_pg(cfg) {
        match PostgresHubStore::connect(
            &cfg.db_url,
            cfg.db_max_connections,
            cfg.db_statement_timeout_ms,
        )
        .await
        {
            Ok(pg) => {
                let shared: Arc<dyn common::RateLimitStore> =
                    Arc::new(store::PostgresRateLimitStore::from_pool(pg.pool()));
                info!("PostgreSQL 存储连接成功（含迁移执行）；限流桶使用共享库存储");
                let pg = Arc::new(pg);
                let dreaming: Arc<dyn mem_core::DreamingStore> = pg.clone();
                let transcripts: Arc<dyn mem_core::DreamTranscriptStore> = pg.clone();
                let pages: Arc<dyn mem_core::PageStore> = pg.clone();
                let context: Arc<dyn mem_core::ContextStore> = pg.clone();
                return Ok((pg, dreaming, transcripts, pages, context, Some(shared)));
            }
            Err(e) => {
                let allow_fallback = std::env::var("HUB_STORE_FALLBACK_MEMORY")
                    .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"))
                    .unwrap_or(false);
                if allow_fallback {
                    tracing::error!(
                        error = %e,
                        "PostgreSQL 连接失败，按 HUB_STORE_FALLBACK_MEMORY=true 退回内存存储（数据不持久！）"
                    );
                } else {
                    return Err(anyhow!(
                        "PostgreSQL 连接失败（可设 HUB_STORE_FALLBACK_MEMORY=true 退回内存）: {}",
                        e
                    ));
                }
            }
        }
    }
    info!("使用内存存储（开发/测试模式；重启即失忆）");
    let memory = Arc::new(InMemoryHubStore::new());
    let dreaming: Arc<dyn mem_core::DreamingStore> = memory.clone();
    let transcripts: Arc<dyn mem_core::DreamTranscriptStore> = memory.clone();
    let pages: Arc<dyn mem_core::PageStore> = memory.clone();
    let context: Arc<dyn mem_core::ContextStore> = memory.clone();
    Ok((memory, dreaming, transcripts, pages, context, None))
}

/// LLM 成本事件落到存储；失败只 WARN，不影响抽取。
struct StoreUsageSink(Arc<dyn mem_core::ContextStore>);

#[async_trait]
impl mem_core::LlmUsageSink for StoreUsageSink {
    async fn record(&self, event: mem_core::LlmUsageEvent) {
        if let Err(e) = self.0.record_llm_usage(&event).await {
            tracing::warn!(error = %e, "LLM 成本事件写入失败");
        }
    }
}

/// Bearer 令牌 → AuthCtx 的内省器（离线验签，无需回调授权服务器）
struct BearerIntrospector {
    tokens: auth_core::AccessTokenManager,
    validator: authz::TokenValidator,
}

impl BearerIntrospector {
    fn new(
        secret: impl Into<String>,
        issuer: impl Into<String>,
        audience: impl Into<String>,
    ) -> Self {
        let issuer: String = issuer.into();
        let audience: String = audience.into();
        Self {
            tokens: auth_core::AccessTokenManager::new(
                secret,
                issuer.clone(),
                audience.clone(),
                3600,
            ),
            validator: authz::TokenValidator::new(audience, issuer),
        }
    }
}

#[async_trait]
impl TokenIntrospector for BearerIntrospector {
    async fn introspect(&self, token: &str) -> common::Result<AuthCtx> {
        let claims = self.tokens.verify(token)?;
        self.validator.validate_claims(&claims)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cfg_is_pg_detection() {
        let pg: AppConfig = AppConfig {
            db_url: "postgresql://u:p@localhost/db".to_string(),
            ..Default::default()
        };
        assert!(cfg_is_pg(&pg));

        let pg2: AppConfig = AppConfig {
            db_url: "postgres://u:p@localhost/db".to_string(),
            ..Default::default()
        };
        assert!(cfg_is_pg(&pg2));

        let other: AppConfig = AppConfig {
            db_url: "sqlite::memory:".to_string(),
            ..Default::default()
        };
        assert!(!cfg_is_pg(&other));
    }

    #[tokio::test]
    async fn test_introspector_roundtrip() {
        let introspector = BearerIntrospector::new(
            "test-secret",
            "https://auth.example.com",
            "https://hub.example.com",
        );
        let token = introspector
            .tokens
            .issue(
                &"agent-a".to_string(),
                common::BOOTSTRAP_ACCOUNT_ID,
                vec![common::Scope::Read],
                vec![common::NamespaceGrant::read_only("ns")],
            )
            .unwrap();

        let ctx = introspector.introspect(&token).await.unwrap();
        assert_eq!(ctx.agent_id, "agent-a");
        assert!(ctx.can_read_namespace("ns"));

        // 伪造令牌必须被拒
        let forged = format!("{}.{}.{}", &token[..10], &token[11..15], &token[20..]);
        assert!(introspector.introspect(&forged).await.is_err());
    }

    #[tokio::test]
    async fn test_introspector_rejects_foreign_audience() {
        let introspector = BearerIntrospector::new(
            "test-secret",
            "https://auth.example.com",
            "https://hub.example.com",
        );
        // 用另一个受众签发的令牌
        let foreign = auth_core::AccessTokenManager::new(
            "test-secret",
            "https://auth.example.com",
            "https://other-resource.example.com",
            3600,
        );
        let token = foreign
            .issue(
                &"agent-a".to_string(),
                common::BOOTSTRAP_ACCOUNT_ID,
                vec![common::Scope::Read],
                vec![],
            )
            .unwrap();
        assert!(introspector.introspect(&token).await.is_err());
    }

    /// X-7：lite 下即使提供了 PG 共享桶也不写入它；production 下仍写入 PG 共享桶。
    /// 用计数替身捕获 `check` 落到的存储，避免依赖具体类型内省。
    #[tokio::test]
    async fn rate_limiter_uses_in_memory_store_only_for_lite_profile() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        struct CountingStore(AtomicUsize);
        #[async_trait::async_trait]
        impl common::RateLimitStore for CountingStore {
            async fn try_acquire_in_window(
                &self,
                _dimension: common::RateDimension,
                _key: &str,
                _capacity: u32,
                _window_seconds: u32,
            ) -> common::Result<bool> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(true)
            }
        }

        for (profile, shared_hit) in [
            (common::DeploymentProfile::Lite, 0),
            (common::DeploymentProfile::Production, 1),
        ] {
            let mut cfg = AppConfig::defaults_for(profile);
            cfg.rate_limit_per_agent_rps = 100;
            let counting = Arc::new(CountingStore(AtomicUsize::new(0)));
            let shared: Arc<dyn common::RateLimitStore> = counting.clone();
            let limiter = build_rate_limiter(&cfg, Some(shared));
            assert!(!limiter.is_disabled());
            let _ = limiter.check("agent-a").await;
            assert_eq!(
                counting.0.load(Ordering::SeqCst),
                shared_hit,
                "profile={} 的限流请求落到 PG 共享桶的次数不符",
                profile.as_str()
            );
        }
    }
}
