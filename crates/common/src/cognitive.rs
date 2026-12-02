//! 认知抽取器（Chat / Working 提炼）的部署模式
//!
//! 生产二进制只允许在**显式开启**时装配抽取器：
//! - `disabled`（默认）：不装配 `ChatCognitiveService`，`cognitive_chat_propose`
//!   返回 `E_METHOD_NOT_FOUND` 并说明未启用，不写证据、不产出提案；
//! - `mock`：装配 `MockChatCognitiveExtractor`（占位实现，**仅限开发/联调**），
//!   它会照常写证据与认知提案，但不会理解对话内容；
//! - `llm`：装配 `llm::LlmCognitiveExtractor`，调用显式配置的
//!   OpenAI-compatible `/chat/completions` 端点。配置端点即表示同意把
//!   会话正文发给该端点；默认仍为 `disabled`。

/// 认知抽取器部署模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CognitiveExtractorMode {
    /// 不装配抽取器（默认）：认知提炼入口明确不可用
    #[default]
    Disabled,
    /// 装配测试用占位抽取器（开发/联调专用）
    Mock,
    /// 装配真实 LLM 抽取器（OpenAI-compatible Chat Completions）
    Llm,
}

impl CognitiveExtractorMode {
    /// 稳定字符串标识（启动日志与文档统一使用）
    pub fn as_str(&self) -> &'static str {
        match self {
            CognitiveExtractorMode::Disabled => "disabled",
            CognitiveExtractorMode::Mock => "mock",
            CognitiveExtractorMode::Llm => "llm",
        }
    }

    /// 解析模式名；未知值返回可读错误，**不做静默猜测**
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "disabled" | "off" | "" => Ok(CognitiveExtractorMode::Disabled),
            "mock" => Ok(CognitiveExtractorMode::Mock),
            "llm" => Ok(CognitiveExtractorMode::Llm),
            other => Err(format!(
                "认知抽取器只支持 disabled | mock | llm，当前为 {}",
                other
            )),
        }
    }

    /// 中文标签（启动日志用）
    pub fn label_zh(&self) -> &'static str {
        match self {
            CognitiveExtractorMode::Disabled => "未启用（不装配抽取器）",
            CognitiveExtractorMode::Mock => "占位抽取器（仅限开发）",
            CognitiveExtractorMode::Llm => "LLM 抽取器（需显式配置端点）",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_disabled() {
        assert_eq!(
            CognitiveExtractorMode::default(),
            CognitiveExtractorMode::Disabled
        );
    }

    #[test]
    fn parses_known_values_case_insensitively() {
        assert_eq!(
            CognitiveExtractorMode::parse("DISABLED").unwrap(),
            CognitiveExtractorMode::Disabled
        );
        assert_eq!(
            CognitiveExtractorMode::parse(" mock ").unwrap(),
            CognitiveExtractorMode::Mock
        );
        assert_eq!(
            CognitiveExtractorMode::parse("").unwrap(),
            CognitiveExtractorMode::Disabled
        );
    }

    #[test]
    fn rejects_unknown_value() {
        assert_eq!(
            CognitiveExtractorMode::parse("llm").unwrap(),
            CognitiveExtractorMode::Llm
        );
        let err = CognitiveExtractorMode::parse("bogus").unwrap_err();
        assert!(err.contains("disabled | mock | llm"), "{err}");
    }
}
