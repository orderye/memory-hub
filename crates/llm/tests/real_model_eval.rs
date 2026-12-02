//! 真实模型评测（显式忽略，CI 不会调用外部端点）。
//!
//! 用法：
//! ```bash
//! HUB_REAL_LLM_ENDPOINT=https://.../v1/chat/completions \
//! HUB_REAL_LLM_MODEL=... HUB_REAL_LLM_API_KEY=... \
//! cargo test -p llm --test real_model_eval -- --ignored --nocapture
//! ```
//!
//! 这是“真实模型可用性 + JSON 契约 + 基本记忆判断”的冒烟，不是完整质量评测。
//! 完整指标（precision/recall、错误 supersede、成本）应接入固定剧本后单独扩展。

use llm::LlmCognitiveExtractor;
use mem_core::{ChatCognitiveExtractor, ChatCognitiveInput, ChatMessage, ChatRole};

#[tokio::test]
#[ignore = "需要真实 OpenAI-compatible LLM 端点与凭证"]
async fn real_model_extracts_structured_candidates() {
    let endpoint = match std::env::var("HUB_REAL_LLM_ENDPOINT") {
        Ok(v) if !v.trim().is_empty() => v,
        _ => {
            eprintln!("跳过：未设置 HUB_REAL_LLM_ENDPOINT");
            return;
        }
    };
    let model = std::env::var("HUB_REAL_LLM_MODEL").unwrap_or_else(|_| "test-model".to_string());
    let api_key = std::env::var("HUB_REAL_LLM_API_KEY").ok();

    let extractor =
        LlmCognitiveExtractor::new(endpoint, model, api_key, 30_000, 1024).expect("构造抽取器失败");
    let input = ChatCognitiveInput {
        namespace: "eval".into(),
        session_id: "eval-session".into(),
        messages: vec![
            ChatMessage {
                role: ChatRole::User,
                content: "以后我的文章不要用大词，尽量通俗；标题要具体，不要标题党。".into(),
                timestamp: None,
            },
            ChatMessage {
                role: ChatRole::Assistant,
                content: "明白。".into(),
                timestamp: None,
            },
            ChatMessage {
                role: ChatRole::User,
                content: "今天天气不错。".into(),
                timestamp: None,
            },
        ],
        occurred_at: None,
    };
    let candidates = extractor
        .extract_candidates(&input)
        .await
        .expect("真实模型调用失败");
    println!("真实模型候选: {candidates:#?}");
    assert!(!candidates.is_empty(), "模型至少应提炼出写作偏好，实际为空");
    assert!(
        candidates.iter().any(|c| c.content.contains("通俗")
            || c.content.contains("大词")
            || c.content.contains("标题")),
        "候选应覆盖写作偏好: {candidates:#?}"
    );
    assert!(
        candidates
            .iter()
            .all(|c| !c.content.contains("今天天气不错")),
        "不应把一次性寒暄写入记忆: {candidates:#?}"
    );
}
