use super::*;
use mem_core::PageStatus;

impl ToolDispatcher {
    /// 列出主题页（派生视图；只读）。
    pub(super) async fn memory_pages_list(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            namespace: String,
            #[serde(default)]
            status: Option<String>,
            #[serde(default = "default_page_limit")]
            limit: usize,
            #[serde(default)]
            offset: usize,
        }
        fn default_page_limit() -> usize {
            20
        }
        let req = match serde_json::from_value::<Req>(args) {
            Ok(req) => req,
            Err(e) => return invalid_args("memory_pages_list", e),
        };
        let status = match req.status.as_deref() {
            None | Some("") => None,
            Some(raw) => match PageStatus::parse(raw) {
                Some(s) => Some(s),
                None => {
                    return ToolCallResult::error(&HubError::InvalidArgument(format!(
                        "不支持的主题页状态: {raw}"
                    )))
                }
            },
        };
        let Some(service) = &self.pages else {
            return ToolCallResult::error(&HubError::MethodNotFound("主题页服务未装配".into()));
        };
        match service
            .list(
                auth,
                &req.namespace,
                status,
                req.limit.clamp(1, 100),
                req.offset,
            )
            .await
        {
            Ok(pages) => ToolCallResult::success(json!({ "pages": pages })),
            Err(e) => ToolCallResult::error(&e),
        }
    }

    /// 读取单页与链接的 memory id。
    pub(super) async fn memory_page_get(&self, auth: &AuthCtx, args: Value) -> ToolCallResult {
        #[derive(Deserialize)]
        struct Req {
            namespace: String,
            slug: String,
        }
        let req = match serde_json::from_value::<Req>(args) {
            Ok(req) => req,
            Err(e) => return invalid_args("memory_page_get", e),
        };
        let Some(service) = &self.pages else {
            return ToolCallResult::error(&HubError::MethodNotFound("主题页服务未装配".into()));
        };
        match service.get(auth, &req.namespace, &req.slug).await {
            Ok((page, links)) => ToolCallResult::success(json!({
                "page": page,
                "links": links,
            })),
            Err(e) => ToolCallResult::error(&e),
        }
    }
}
