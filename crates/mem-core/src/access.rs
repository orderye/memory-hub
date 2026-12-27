//! 命名空间访问控制执行器
//!
//! 规则：
//! - token scope 决定"能不能做这类操作"（read/write/admin）；
//! - GrantStore 决定"能对哪个命名空间做"（owner / 显式授权）；
//! - 命名空间先按 `auth.account_id` 作用域化再查库：跨账户永远无匹配行；
//! - 首次写入新命名空间时，写入方自动成为 owner 并获得读写授权。

use crate::account_scope::scope_name;
use crate::infra::{AccessChecker, GrantStore};
use async_trait::async_trait;
use common::{AuthCtx, HubError, Result, Scope};
use std::sync::Arc;

/// 统一的读前置校验：token scope + 命名空间 ACL。
///
/// 四个业务服务（memory / working / chat / coding）都必须走这里，
/// 不允许各自手写 `has_scope` + `can_read`——漏一个就是越权。
/// `access = None` 只允许出现在未装配 ACL 的测试/本地模式；
/// 生产装配由 `with_access` 注入。
pub async fn ensure_read(
    access: Option<&dyn AccessChecker>,
    auth: &AuthCtx,
    namespace: &str,
) -> Result<()> {
    if !auth.has_scope(&Scope::Read) {
        return Err(HubError::InsufficientScope);
    }
    if let Some(access) = access {
        if !access.can_read(auth, namespace).await? {
            return Err(HubError::InsufficientScope);
        }
    }
    Ok(())
}

/// 统一的写前置校验：token scope + 命名空间 ACL。
pub async fn ensure_write(
    access: Option<&dyn AccessChecker>,
    auth: &AuthCtx,
    namespace: &str,
) -> Result<()> {
    if !auth.has_scope(&Scope::Write) {
        return Err(HubError::InsufficientScope);
    }
    if let Some(access) = access {
        if !access.can_write(auth, namespace).await? {
            return Err(HubError::InsufficientScope);
        }
    }
    Ok(())
}

/// 基于 GrantStore 的访问判定（账户沙箱内）
pub struct GrantChecker {
    store: Arc<dyn GrantStore>,
}

impl GrantChecker {
    pub fn new(store: Arc<dyn GrantStore>) -> Self {
        Self { store }
    }
}

#[async_trait]
impl AccessChecker for GrantChecker {
    async fn can_read(&self, auth: &AuthCtx, namespace: &str) -> Result<bool> {
        if namespace.contains(crate::account_scope::SCOPE_SEPARATOR) {
            // 用户可见命名空间不含 `/`；带分隔符的输入只会来自引擎内部键，
            // 一律拒绝，防止绕过作用域直接指定内部键。
            return Ok(false);
        }
        // 通配 ACL 只有 stdio 本地代理会话能拿到（令牌路径在 authz 里过滤掉
        // `*`），因此这里放行不会让已撤销的授权借令牌里的 ACL 复活。
        if auth.acl.read_namespaces.contains("*") {
            return Ok(true);
        }
        self.store
            .can_read(&scope_name(&auth.account_id, namespace), &auth.agent_id)
            .await
    }

    async fn can_write(&self, auth: &AuthCtx, namespace: &str) -> Result<bool> {
        if namespace.contains(crate::account_scope::SCOPE_SEPARATOR) {
            return Ok(false);
        }
        if auth.acl.write_namespaces.contains("*") {
            return Ok(true);
        }
        self.store
            .can_write(&scope_name(&auth.account_id, namespace), &auth.agent_id)
            .await
    }

    async fn is_owner(&self, auth: &AuthCtx, namespace: &str) -> Result<bool> {
        if namespace.contains(crate::account_scope::SCOPE_SEPARATOR) {
            return Ok(false);
        }
        // 通配管理员：只有 stdio 本地代理会话拿得到通配 ACL（令牌路径在 authz 里
        // 过滤掉 `*`），因此放行不会让外部 Agent 借此转授他人命名空间。
        // 这条路径让桌面端能把某个 Agent 写下的记忆转授给另一个 Agent——它们同属
        // 一个账户，但 owner 不是本地代理自己。判定仍按账户作用域查库，跨账户无匹配行。
        if auth.acl.read_namespaces.contains("*") {
            return Ok(true);
        }
        Ok(self
            .store
            .get_namespace(&scope_name(&auth.account_id, namespace))
            .await?
            .map(|info| info.owner_agent == auth.agent_id)
            .unwrap_or(false))
    }

    async fn ensure_write_access(&self, auth: &AuthCtx, namespace: &str) -> Result<bool> {
        if !auth.has_scope(&Scope::Write)
            || namespace.contains(crate::account_scope::SCOPE_SEPARATOR)
        {
            return Ok(false);
        }
        let scoped = scope_name(&auth.account_id, namespace);
        // 通配 ACL（仅本地桥）绕过 store.can_write：不能据此认定 namespaces 行已存在，
        // 否则全新命名空间写 memories 会撞外键。改为查一次 get_namespace 确认行在库中；
        // 非通配走 store.can_write（SELECT EXISTS），命中时外键已保证命名空间行存在。
        let fast_ok = if auth.acl.write_namespaces.contains("*") {
            self.store.get_namespace(&scoped).await?.is_some()
        } else {
            self.store.can_write(&scoped, &auth.agent_id).await?
        };
        if fast_ok {
            return Ok(true);
        }
        self.store
            .ensure_write_access(&auth.account_id, &scoped, &auth.agent_id)
            .await
    }

    async fn ensure_namespace(&self, auth: &AuthCtx, namespace: &str) -> Result<()> {
        let scoped = scope_name(&auth.account_id, namespace);
        let (_info, created) = self.store.ensure_namespace(&scoped, &auth.agent_id).await?;
        if !created {
            // 命名空间已存在：不得借 ensure 之名给后来者放权
            return Ok(());
        }
        // owner 隐式获得读写授权（仅新建时）
        let now = chrono::Utc::now();
        self.store
            .grant(&crate::domain::NamespaceGrantRecord {
                namespace: scoped,
                agent_id: auth.agent_id.clone(),
                can_read: true,
                can_write: true,
                granted_by: auth.agent_id.clone(),
                created_at: now,
            })
            .await
    }
}

/// 统一的首次写入授权前置：先校验 `Scope::Write` 与内部键分隔符，
/// 再走 `can_write` 快路径（单次只读查询、不做放行缓存，撤权立即生效），
/// 仅快路径未命中才进入首次创建慢路径。
/// `DefaultMemoryService.put` 与 `WorkingMemoryService` 共用本入口。
pub async fn ensure_namespace_write(
    access: Option<&dyn AccessChecker>,
    auth: &AuthCtx,
    namespace: &str,
) -> Result<()> {
    if !auth.has_scope(&Scope::Write) || namespace.contains(crate::account_scope::SCOPE_SEPARATOR) {
        return Err(HubError::InsufficientScope);
    }
    if let Some(access) = access {
        if !access.ensure_write_access(auth, namespace).await? {
            return Err(HubError::InsufficientScope);
        }
    }
    Ok(())
}

/// 命名空间名校验：非空、≤128 字符、仅小写字母/数字/`-`/`_`/`.`（禁止通配符 `*`，`*` 仅限备份保留使用）
pub fn validate_namespace(ns: &str) -> Result<()> {
    if ns.is_empty() {
        return Err(common::HubError::InvalidArgument(
            "namespace 不能为空".to_string(),
        ));
    }
    if ns == "*" {
        return Err(common::HubError::InvalidArgument(
            "namespace 不能为保留通配符 '*'".to_string(),
        ));
    }
    if ns.len() > 128 {
        return Err(common::HubError::InvalidArgument(
            "namespace 长度不得超过 128 字符".to_string(),
        ));
    }
    let ok = ns
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'));
    if !ok {
        return Err(common::HubError::InvalidArgument(format!(
            "namespace 只允许小写字母/数字/-/_/. ，当前为 {}",
            ns
        )));
    }
    Ok(())
}

/// key 校验：非空、≤128 字符
pub fn validate_key(key: &str) -> Result<()> {
    if key.trim().is_empty() {
        return Err(common::HubError::InvalidArgument(
            "key 不能为空字符串".to_string(),
        ));
    }
    if key.len() > 128 {
        return Err(common::HubError::InvalidArgument(
            "key 长度不得超过 128 字符".to_string(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_validate_namespace() {
        assert!(validate_namespace("default").is_ok());
        assert!(validate_namespace("team-x_1.y").is_ok());
        assert!(validate_namespace("*").is_err());
        assert!(validate_namespace("").is_err());
        assert!(validate_namespace("Team X").is_err());
        assert!(validate_namespace("团队").is_err());
        assert!(validate_namespace(&"a".repeat(129)).is_err());
    }

    #[test]
    fn test_validate_key() {
        assert!(validate_key("user:pref:lang").is_ok());
        assert!(validate_key("").is_err());
        assert!(validate_key("  ").is_err());
        assert!(validate_key(&"k".repeat(129)).is_err());
    }
}

#[cfg(test)]
mod gate_tests {
    use super::*;
    use crate::domain::{Namespace, NamespaceGrantRecord, NamespaceInfo};
    use async_trait::async_trait;
    use common::{AccountId, Acl};

    struct DenyWrite;

    #[async_trait]
    impl AccessChecker for DenyWrite {
        async fn can_read(&self, _auth: &AuthCtx, _namespace: &str) -> Result<bool> {
            Ok(true)
        }
        async fn can_write(&self, _auth: &AuthCtx, _namespace: &str) -> Result<bool> {
            Ok(false)
        }
        async fn is_owner(&self, _auth: &AuthCtx, _namespace: &str) -> Result<bool> {
            Ok(false)
        }
        async fn ensure_namespace(&self, _auth: &AuthCtx, _namespace: &str) -> Result<()> {
            Ok(())
        }
    }

    fn auth(scopes: Vec<Scope>) -> AuthCtx {
        AuthCtx {
            agent_id: "agent-a".to_string(),
            account_id: AccountId::from_u128(1),
            scopes,
            acl: Acl::default(),
        }
    }

    #[tokio::test]
    async fn gate_requires_scope_even_without_access_checker() {
        let a = auth(vec![]);
        assert!(matches!(
            ensure_read(None, &a, "ns").await,
            Err(HubError::InsufficientScope)
        ));
        assert!(matches!(
            ensure_write(None, &a, "ns").await,
            Err(HubError::InsufficientScope)
        ));

        let rw = auth(vec![Scope::Read, Scope::Write]);
        assert!(ensure_read(None, &rw, "ns").await.is_ok());
        assert!(ensure_write(None, &rw, "ns").await.is_ok());
    }

    #[tokio::test]
    async fn gate_applies_namespace_acl_verdict() {
        let checker = DenyWrite;
        let rw = auth(vec![Scope::Read, Scope::Write]);
        assert!(ensure_read(Some(&checker), &rw, "ns").await.is_ok());
        assert!(matches!(
            ensure_write(Some(&checker), &rw, "ns").await,
            Err(HubError::InsufficientScope)
        ));
    }

    /// 授权表一律拒绝的存储替身：用来证明 GrantChecker 的判定来自存储，
    /// 以及通配 ACL 是唯一的例外。
    struct DenyAllGrants;

    #[async_trait]
    impl GrantStore for DenyAllGrants {
        async fn ensure_namespace(
            &self,
            _namespace: &str,
            _owner: &common::AgentId,
        ) -> Result<(NamespaceInfo, bool)> {
            unimplemented!("本测试不注册命名空间")
        }
        async fn get_namespace(&self, _namespace: &str) -> Result<Option<NamespaceInfo>> {
            Ok(None)
        }
        async fn list_namespace_infos(&self) -> Result<Vec<NamespaceInfo>> {
            Ok(Vec::new())
        }
        async fn grant(&self, _record: &NamespaceGrantRecord) -> Result<()> {
            unimplemented!("本测试不写授权")
        }
        async fn revoke(&self, _namespace: &str, _agent_id: &common::AgentId) -> Result<()> {
            unimplemented!("本测试不撤销授权")
        }
        async fn grants_for(
            &self,
            _agent_id: &common::AgentId,
        ) -> Result<Vec<NamespaceGrantRecord>> {
            Ok(Vec::new())
        }
        async fn can_read(&self, _namespace: &str, _agent_id: &common::AgentId) -> Result<bool> {
            Ok(false)
        }
        async fn can_write(&self, _namespace: &str, _agent_id: &common::AgentId) -> Result<bool> {
            Ok(false)
        }
        async fn owned_namespaces(&self, _agent_id: &common::AgentId) -> Result<Vec<Namespace>> {
            Ok(Vec::new())
        }
    }

    fn auth_with_acl(scopes: Vec<Scope>, acl: Acl) -> AuthCtx {
        AuthCtx {
            agent_id: "agent-a".to_string(),
            account_id: AccountId::from_u128(1),
            scopes,
            acl,
        }
    }

    /// GrantChecker 只认存储里的授权行；唯一的例外是通配 ACL（stdio 本地代理）。
    /// 令牌里逐条列出的命名空间不算数，否则撤销要等令牌过期才生效。
    #[tokio::test]
    async fn grant_checker_follows_store_unless_acl_is_wildcard() {
        let checker = GrantChecker::new(Arc::new(DenyAllGrants));

        let plain = auth(vec![Scope::Read, Scope::Write]);
        assert!(!checker.can_read(&plain, "ns").await.unwrap());
        assert!(!checker.can_write(&plain, "ns").await.unwrap());
        assert!(!checker.is_owner(&plain, "ns").await.unwrap());

        let mut named = Acl::default();
        named.read_namespaces.insert("ns".to_string());
        named.write_namespaces.insert("ns".to_string());
        let listed = auth_with_acl(vec![Scope::Read, Scope::Write], named);
        assert!(!checker.can_read(&listed, "ns").await.unwrap());
        assert!(!checker.can_write(&listed, "ns").await.unwrap());

        let mut wildcard = Acl::default();
        wildcard.read_namespaces.insert("*".to_string());
        wildcard.write_namespaces.insert("*".to_string());
        let local = auth_with_acl(vec![Scope::Read, Scope::Write], wildcard);
        assert!(checker.can_read(&local, "ns").await.unwrap());
        assert!(checker.can_write(&local, "ns").await.unwrap());

        // 内部键（带作用域分隔符）仍然拒绝，通配也救不了
        let internal = format!("acc{}ns", crate::account_scope::SCOPE_SEPARATOR);
        assert!(!checker.can_read(&local, &internal).await.unwrap());
        assert!(!checker.can_write(&local, &internal).await.unwrap());
        assert!(!checker.is_owner(&local, &internal).await.unwrap());
    }

    /// 通配管理员（ADR-020）：只有通配 ACL 能转授他人拥有的命名空间。
    /// 令牌路径拿不到通配 ACL（authz 校验器丢弃 `*`），所以外部 Agent 提不了权。
    #[tokio::test]
    async fn is_owner_follows_store_unless_acl_is_wildcard() {
        // 命名空间存在但 owner 是别人：普通会话判否，通配管理员判是。
        struct ForeignOwned;

        #[async_trait]
        impl GrantStore for ForeignOwned {
            async fn ensure_namespace(
                &self,
                _namespace: &str,
                _owner: &common::AgentId,
            ) -> Result<(NamespaceInfo, bool)> {
                unimplemented!("本测试不注册命名空间")
            }
            async fn get_namespace(&self, _namespace: &str) -> Result<Option<NamespaceInfo>> {
                Ok(Some(NamespaceInfo {
                    namespace: "ns".to_string(),
                    owner_agent: "someone-else".to_string(),
                    created_at: chrono::Utc::now(),
                }))
            }
            async fn list_namespace_infos(&self) -> Result<Vec<NamespaceInfo>> {
                Ok(Vec::new())
            }
            async fn grant(&self, _record: &NamespaceGrantRecord) -> Result<()> {
                unimplemented!("本测试不写授权")
            }
            async fn revoke(&self, _namespace: &str, _agent_id: &common::AgentId) -> Result<()> {
                unimplemented!("本测试不撤销授权")
            }
            async fn grants_for(
                &self,
                _agent_id: &common::AgentId,
            ) -> Result<Vec<NamespaceGrantRecord>> {
                Ok(Vec::new())
            }
            async fn can_read(
                &self,
                _namespace: &str,
                _agent_id: &common::AgentId,
            ) -> Result<bool> {
                Ok(false)
            }
            async fn can_write(
                &self,
                _namespace: &str,
                _agent_id: &common::AgentId,
            ) -> Result<bool> {
                Ok(false)
            }
            async fn owned_namespaces(
                &self,
                _agent_id: &common::AgentId,
            ) -> Result<Vec<Namespace>> {
                Ok(Vec::new())
            }
        }

        let checker = GrantChecker::new(Arc::new(ForeignOwned));

        // 逐条授权不算数：令牌里列了 ns 也不能转授
        let mut named = Acl::default();
        named.read_namespaces.insert("ns".to_string());
        named.write_namespaces.insert("ns".to_string());
        let listed = auth_with_acl(vec![Scope::Admin], named);
        assert!(!checker.is_owner(&listed, "ns").await.unwrap());

        // 通配 ACL：本地代理可转授
        let mut wildcard = Acl::default();
        wildcard.read_namespaces.insert("*".to_string());
        let local = auth_with_acl(vec![Scope::Admin], wildcard);
        assert!(checker.is_owner(&local, "ns").await.unwrap());

        // 只有写通配不算：判定读 ACL，与 can_read 同源
        let mut write_only = Acl::default();
        write_only.write_namespaces.insert("*".to_string());
        let writer = auth_with_acl(vec![Scope::Admin], write_only);
        assert!(!checker.is_owner(&writer, "ns").await.unwrap());
    }

    struct RecordingGrants {
        namespace_exists: std::sync::Mutex<bool>,
        can_write_row: bool,
        slow_calls: std::sync::Mutex<usize>,
        fast_write_checks: std::sync::Mutex<usize>,
        get_ns_calls: std::sync::Mutex<usize>,
    }

    #[async_trait]
    impl GrantStore for RecordingGrants {
        async fn ensure_namespace(
            &self,
            _namespace: &str,
            _owner: &common::AgentId,
        ) -> Result<(NamespaceInfo, bool)> {
            *self.namespace_exists.lock().unwrap() = true;
            Ok((
                NamespaceInfo {
                    namespace: "ns".into(),
                    owner_agent: "agent-a".into(),
                    created_at: chrono::Utc::now(),
                },
                true,
            ))
        }
        async fn get_namespace(&self, _namespace: &str) -> Result<Option<NamespaceInfo>> {
            *self.get_ns_calls.lock().unwrap() += 1;
            let exists = *self.namespace_exists.lock().unwrap();
            Ok(exists.then(|| NamespaceInfo {
                namespace: "ns".into(),
                owner_agent: "someone".into(),
                created_at: chrono::Utc::now(),
            }))
        }
        async fn list_namespace_infos(&self) -> Result<Vec<NamespaceInfo>> {
            Ok(Vec::new())
        }
        async fn grant(&self, _record: &NamespaceGrantRecord) -> Result<()> {
            Ok(())
        }
        async fn revoke(&self, _namespace: &str, _agent_id: &common::AgentId) -> Result<()> {
            Ok(())
        }
        async fn grants_for(
            &self,
            _agent_id: &common::AgentId,
        ) -> Result<Vec<NamespaceGrantRecord>> {
            Ok(Vec::new())
        }
        async fn can_read(&self, _namespace: &str, _agent_id: &common::AgentId) -> Result<bool> {
            Ok(true)
        }
        async fn can_write(&self, _namespace: &str, _agent_id: &common::AgentId) -> Result<bool> {
            *self.fast_write_checks.lock().unwrap() += 1;
            Ok(self.can_write_row)
        }
        async fn ensure_write_access(
            &self,
            _account_id: &common::AccountId,
            namespace: &str,
            agent_id: &common::AgentId,
        ) -> Result<bool> {
            *self.slow_calls.lock().unwrap() += 1;
            self.ensure_namespace(namespace, agent_id).await?;
            Ok(self.can_write_row || *self.namespace_exists.lock().unwrap())
        }
        async fn owned_namespaces(&self, _agent_id: &common::AgentId) -> Result<Vec<Namespace>> {
            Ok(Vec::new())
        }
    }

    #[tokio::test]
    async fn fast_path_counts_and_wildcard_namespace_existence() {
        // 非通配且 store.can_write=true：只调 can_write 一次，不触发慢路径或额外查询
        let g = Arc::new(RecordingGrants {
            namespace_exists: std::sync::Mutex::new(true),
            can_write_row: true,
            slow_calls: std::sync::Mutex::new(0),
            fast_write_checks: std::sync::Mutex::new(0),
            get_ns_calls: std::sync::Mutex::new(0),
        });
        let checker = GrantChecker::new(g.clone());
        let rw = auth_with_acl(vec![Scope::Write], Acl::default());
        assert!(ensure_namespace_write(Some(&checker), &rw, "ns")
            .await
            .is_ok());
        assert_eq!(*g.fast_write_checks.lock().unwrap(), 1);
        assert_eq!(*g.slow_calls.lock().unwrap(), 0);
        assert_eq!(*g.get_ns_calls.lock().unwrap(), 0);

        // 通配 ACL + 新命名空间（get_namespace 为 None）：即使 can_write 因通配为 true 也必须走慢路径建行
        let g2 = Arc::new(RecordingGrants {
            namespace_exists: std::sync::Mutex::new(false),
            can_write_row: true,
            slow_calls: std::sync::Mutex::new(0),
            fast_write_checks: std::sync::Mutex::new(0),
            get_ns_calls: std::sync::Mutex::new(0),
        });
        let checker2 = GrantChecker::new(g2.clone());
        let mut wacl = Acl::default();
        wacl.write_namespaces.insert("*".to_string());
        let local = auth_with_acl(vec![Scope::Write], wacl);
        assert!(ensure_namespace_write(Some(&checker2), &local, "brand-new")
            .await
            .is_ok());
        assert_eq!(*g2.get_ns_calls.lock().unwrap(), 1);
        assert_eq!(
            *g2.slow_calls.lock().unwrap(),
            1,
            "通配 ACL 下命名空间行不存在时必须走慢路径建行"
        );

        // 通配 ACL + 已存在命名空间：只查一次 get_namespace，不走慢路径
        let g3 = Arc::new(RecordingGrants {
            namespace_exists: std::sync::Mutex::new(true),
            can_write_row: true,
            slow_calls: std::sync::Mutex::new(0),
            fast_write_checks: std::sync::Mutex::new(0),
            get_ns_calls: std::sync::Mutex::new(0),
        });
        let checker3 = GrantChecker::new(g3.clone());
        assert!(ensure_namespace_write(Some(&checker3), &local, "existing")
            .await
            .is_ok());
        assert_eq!(*g3.get_ns_calls.lock().unwrap(), 1);
        assert_eq!(*g3.slow_calls.lock().unwrap(), 0);
    }
}
