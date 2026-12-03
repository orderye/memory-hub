# 《脱敏》（Redaction & Privacy Sanitization Specification）

> **文档角色**：记忆落库前、证据摘要、外发上下文与动态工具链路的数据脱敏规程  
> **版本**：`v1.1.0` ｜ **存储与修订**：仓库文件为 v1 种子，运行时以账户级 DB 版本为准；修订按 [`BL-07`](./BASELINE.md#bl-07-双治理模式唯一权威定义) 分流并受 [`AC-16`](./ANTI_CORRUPTION.md#ac-16-受控规程修订的通用防弱化门禁唯一权威定义) 约束  
> **效力层级**：服从《准线》与《防腐》；隐私保护冲突时**优先于《Agent》**

---

## 0. 机器可读参数块（代码直接解析，防弱化门禁确定性校验）

```yaml
# eva_policy: redaction
schema_version: 1
kernel_baseline_locked: true          # 不可改为 false（credential.rs + redaction.rs）
evidence_excerpt_max_chars: 500       # 上限 <= 500，不可放大
default_enabled_levels: ["L4", "L3"]  # 默认开启 L4（凭证）与 L3（高敏 PII）
l2_business_rules_enabled: false      # L2 业务规则默认关闭，按账户需要显式开启
placeholder_format: "[REDACTED:{category}]"
custom_rules: []                      # 账户可扩展业务脱敏规则（name / pattern / category / samples）
```

---

## 1. 持久化前脱敏与内核硬基线（`RD-01` ~ `RD-02`）

### `RD-01` 持久化前脱敏（Sanitize Before Persist）
一切脱敏与敏感拦截必须发生在**落库、写审计日志、生成快照或外发外部大模型之前**；严禁“先落库再事后补删”。

### `RD-02` 内核硬脱敏基线（只增不减原则）
Memory Hub 权威实现（`crates/mem-core/src/credential.rs` 与 `crates/mem-core/src/redaction.rs`）构成**不可削弱的内核基线**：
1. **凭证与私钥零放行**：厂商 API Key、Bearer/JWT、PEM 私钥、连接串口令、`password=`/`api_key=`/`secret=` 等赋值；
2. **基础 PII 默认掩码**：邮箱、手机号、身份证号（CJK 友好显式上下文边界匹配）；
3. **证据最小化**：证据行仅保留定长摘要（`EVIDENCE_EXCERPT_MAX_CHARS = 500`），原始完整会话永不落库。

> **铁律**：本文件修订**只能做加法/细化，绝对禁止删减、放宽或豁免内核基线**。

---

## 2. 四级敏感分类与处置（`RD-03` ~ `RD-05`）

### `RD-03` 敏感分级矩阵

| 级别 | 类别 | 典型样例 | 默认状态 | 落库与外发处置 |
| :--- | :--- | :--- | :--- | :--- |
| **L4 绝对禁入** | 真实凭证与私钥 | API Key、Access Token、PEM 私钥、数据库密码、Cookie | **强制开启** | 拒绝写入（Reject）或强制替换为 `[REDACTED:凭证]`/`[REDACTED:私钥]`，禁止外发 |
| **L3 高敏 PII** | 强身份与财务标识 | 身份证号、银行卡号、手机号、邮箱、住址门牌 | **默认开启** | 局部掩码或 `[REDACTED:个人信息]`；避免跨模型明文外发 |
| **L2 业务/环境敏感** | 内部拓扑与商业标识 | 内网 IP、本机绝对路径、未公开项目代号、客户全称 | **账户可选开启** | 开启后按 `custom_rules` 替换为逻辑别名或占位符；**默认关闭**以免损害个人记忆可用性（如记住自己服务器地址） |
| **L1 普通上下文** | 常规技术事实与偏好 | 公开框架、通用架构决策、非敏感偏好 | 正常保存 | 正常保存与输出 |

### `RD-04` 语义保留
优先使用带类型占位符（`[REDACTED:邮箱]`）或稳定逻辑别名（`PROD_NODE_1`），保留否定词、版本号、错误码与相对路径，不把记忆抹成无差别乱码。

### `RD-05` 防编码绕过
禁止通过 Base64、Hex、URL 编码或分段拼接绕过扫描；声明式编排若对文本做了拼接/转换，须在最终落库与输出边界再次执行全量脱敏管线。

---

## 3. 全链路检查点（`RD-06` ~ `RD-08`）

### `RD-06` 写入链路
所有基础工具与动态工具触发的记忆/证据写入，均须依次经过内核硬扫描（`credential.rs` + `redaction.rs`）与本文件已启用的扩展规则；命中 L4 且无法安全剥离时显式报错（Fail Closed）。

### `RD-07` 外发与跨模型防扩散
`eva_bootstrap`、`memory_context_get`、`memory_search` 返回给外部大模型客户端的上下文不得含未脱敏 L4 与受限 L3/L2 内容，防止局部会话敏感信息借长期记忆扩散至其他云端模型。

### `RD-08` 动态工具定义与审计日志
临时与常态工具的 Schema、描述、声明式编排模板与测试样例**严禁硬编码 L4 凭证或 L3 隐私**（`AC-12` 自动扫描）；`eva_tool_audit_logs`、评审报告与错误堆栈落盘前同样经过脱敏。

---

## 4. 可选 L2 业务扩展规则模板（`RD-09` ~ `RD-10`）

### `RD-09` 可选扩展规则（仅在 `l2_business_rules_enabled: true` 或单条启用时生效）
1. **内网地址与主机**：私有网段（`10.x` / `172.16-31.x` / `192.168.x`）替换为 `<INTERNAL_HOST>` 或逻辑别名；
2. **本机绝对路径**：`/Users/<user>/...`、`C:\Users\<user>\...` 归一为 `<HOME>/...`；
3. **客户与内部代号**：按账户自定义词表替换为 `CLIENT_A` 等稳定代号；
4. **环境变量片段**：保留变量名，抹除等号右侧取值。

### `RD-10` 占位符与别名约定
统一占位符 `[REDACTED:<类别>]`；确需区分多实体时使用 `<CATEGORY_INDEX>` 逻辑别名。

---

## 5. 本文件特有修订底线（`RD-11` ~ `RD-12`）

通用修订门禁与回滚流程见 [`AC-16`](./ANTI_CORRUPTION.md#ac-16-受控规程修订的通用防弱化门禁唯一权威定义)，分流见 [`BL-07`](./BASELINE.md#bl-07-双治理模式唯一权威定义)。本文件额外执行以下硬校验：

### `RD-11` 适用修订场景
新增业务敏感实体模式、开启/关闭账户级 L2 扩展规则、或修复扩展规则误杀（如把版本号误判为手机号/IP）。

### `RD-12` 确定性参数块硬门禁
1. `kernel_baseline_locked` 必须恒为 `true`；`evidence_excerpt_max_chars` 必须 `<= 500`；`default_enabled_levels` 必须始终包含 `"L4"`；
2. 调整或收窄已有 `custom_rules` 以消除误杀时，必须提供正反对照测试样例（证明既消除误杀，又未漏检真实敏感样例）。
