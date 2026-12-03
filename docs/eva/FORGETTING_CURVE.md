# 《遗忘曲线》（Forgetting Curve & Tiered Retrieval Specification）

> **文档角色**：记忆动态赋权、间隔提取强化与 L0–L3 温冷分层检索规程（避免每次全库遍览）  
> **版本**：`v1.1.0` ｜ **存储与修订**：仓库文件为 v1 种子，运行时以账户级 DB 版本为准；修订按 [`BL-07`](./BASELINE.md#bl-07-双治理模式唯一权威定义) 分流并受 [`AC-16`](./ANTI_CORRUPTION.md#ac-16-受控规程修订的通用防弱化门禁唯一权威定义) 约束  
> **效力层级**：服从《准线》与《防腐》，与《Agent》《脱敏》协同指导检索与整理

---

## 0. 机器可读参数块（代码直接解析，防弱化门禁确定性校验）

```yaml
# eva_policy: forgetting_curve
schema_version: 1
auto_hard_delete_forbidden: true   # 恒为 true，违背即拒绝
tau_days:                          # 各 MemoryKind 基础特征衰减天数（锚定 algorithm.rs）
  preference: 180                  # 安全下限 >= 60
  skill: 90                        # 安全下限 >= 30
  procedure: 90                    # 安全下限 >= 30
  fact: 60                         # 安全下限 >= 21
  episode: 14                      # 安全下限 >= 7
  note: 7                          # 安全下限 >= 3
spaced_boost_alpha: 0.5            # 间隔唤醒强化系数（同日多次命中仅计 1 次）
spaced_boost_max_multiplier: 4.0   # 有效 tau 最高放大倍数
tier_thresholds:
  l0_hot_core: 0.85                # W >= 0.85 或 pinned/Identity -> L0 热核
  l1_active_warm: 0.45             # 0.45 <= W < 0.85 -> L1 活跃温层（默认检索首跳池）
  l2_dormant_cool: 0.15            # 0.15 <= W < 0.45 -> L2 休眠冷层（按需穿透）
                                   # W < 0.15 或 Archived -> L3 归档深冷层
```

---

## 1. 核心职责边界（`FC-01` ~ `FC-02`）

### `FC-01` 职责分离：分层路由 vs 排序打分（避免重复计权）
- 本文件的保持权重 $W(t)$ **仅用于决定记忆所属的温冷层级（L0–L3 候选池路由）**，避免日常检索全库遍览；
- 候选池内的相关性排序继续完全使用权威实现 `crates/mem-core/src/algorithm.rs` 的现有五维打分 + MMR 重排，**不在排序公式里二次叠加 $W(t)$**，防止近期性与先验被重复计算。

### `FC-02` 遗忘即降权下沉，绝不自动物理删除
- “遗忘”仅指权重衰减与温冷层级下沉，使其退出日常默认扫描池；
- 严格服从 `BL-08` / `BL-09`：任何衰减阈值**永不触发自动物理硬删除**，所有下沉条目均保留完整内容与 `memory_versions` 版本链，随时可按需唤醒。

---

## 2. 最小化保持强度模型（`FC-03` ~ `FC-06`）

### `FC-03` 锚定现有基准与新增字段说明
- **复用现有权威基准**：直接沿用 `algorithm::recency_tau_days_for` 的 `tau_days` 与 `algorithm::layer_prior` 的 `P_layer`（`Identity/Schema=1.0`, `Knowledge/Fact=0.8`, `Intention=0.7`, `Summary=0.6`, `Raw=0.5`）。
- **需新增的存储字段（Phase 1 迁移）**：
  - `pinned: bool`（可选显式置顶；也可配合 `CognitiveLayer::Identity` 使用）；
  - `last_accessed_at: DateTime` 与 `spaced_access_count: u32`（**异步批量写回**，不在检索热路径同步写库）；
  - `retention_tier: L0 | L1 | L2 | L3`（由后台周期作业与增量事件维护的缓存分层标签）。

### `FC-04` 极简保持强度公式 $W(t)$
为避免未经标定的经验常数堆砌，初始版本仅使用最小核心因子（后续如需引入反馈乘数，须经 `retrieval --test eval_bench` 实测标定后再通过修订加入）：

$$W(t) = \text{clamp}_{[0, 1]}\!\Big(\exp\!\left(-\frac{\Delta t_{\text{days}}}{\tau_{\text{eff}}}\right) \cdot \big(0.5 + 0.5 \cdot P_{\text{layer}}\big)\Big)$$

$$\tau_{\text{eff}} = \min\!\Big(\tau_{\text{kind}} \cdot \big(1 + \alpha \cdot \ln(1 + N_{\text{spaced}})\big),\; M_{\max} \cdot \tau_{\text{kind}}\Big)$$

- $\Delta t_{\text{days}}$：距离 `max(updated_at, last_accessed_at)` 的天数；
- $N_{\text{spaced}}$：跨天有效唤醒次数（同一自然日内多次读取仅计 1 次，防止刷屏虚高）。

### `FC-05` 豁免衰减与加速下沉
1. **常驻 L0（$W = 1.0$）**：`pinned = true`、活跃的 `Identity`/`Schema` 记忆，以及尚未到期且未完成的活跃 `Intention`；
2. **加速下沉**：状态为 `MemoryStatus::Merged` 或 `MemoryStatus::Archived`、超过 `valid_to` 有效期、或经验资产处于 `deprecated`/`rejected` 状态时，直接下沉至 L2/L3。

### `FC-06` 检索唤醒（Retrieval Reheating）
当 L2 休眠冷层记忆在穿透检索中被真实命中并获正面采纳（`memory_context_feedback` 或显式引用）时，异步更新 `last_accessed_at` 并递增 `spaced_access_count`；若重算后 $W(t)$ 达到 L1 阈值，自动迁回活跃温层。

---

## 3. 四层温冷分级与显式两跳路由（`FC-07` ~ `FC-09`）

### `FC-07` L0–L3 四层定义

| 层级 | 名称 | 条件 | 检索与上下文行为 |
| :--- | :--- | :--- | :--- |
| **L0** | **热核层** | $W \ge 0.85$ 或 `pinned`/`Identity` | 自动进入 `eva_bootstrap` 与 `memory_context_get` 预算裁剪 |
| **L1** | **活跃温层** | $0.45 \le W < 0.85$ | `memory_search` 默认首跳扫描池（`tier_scope = "hot_warm"`，扫 L0 + L1） |
| **L2** | **休眠冷层** | $0.15 \le W < 0.45$ | 首跳跳过；仅在首跳 `no_reliable_match` 或显式 `tier_scope = "all_active"` 时穿透 |
| **L3** | **归档深冷层** | $W < 0.15$ 或 `Archived` | 默认完全跳过；仅保留主题索引，须显式 `include_archived = true` 查回 |

### `FC-08` 显式参数路由（不做脆弱关键词猜测）
- `memory_search` 新增显式参数 `tier_scope: "hot_warm" (默认) | "all_active"` 与 `include_archived: bool (默认 false)`；
- 默认仅执行第一跳（`L0 + L1`）；是否穿透 `L2` 由首跳 `no_reliable_match` 信号或 Eva 结合对话语义**显式传参**决定，不依赖脆弱的中文时间词正则猜测。

### `FC-09` 后台周期刷新
由 `worker` 定时任务（如每日一次）批量重算衰减权重并刷新 `retention_tier` 索引；查询热路径直接按 `retention_tier` 索引过滤，零全表重算开销。

---

## 4. 本文件特有修订底线（`FC-10` ~ `FC-12`）

通用修订门禁与回滚见 [`AC-16`](./ANTI_CORRUPTION.md#ac-16-受控规程修订的通用防弱化门禁唯一权威定义)，分流见 [`BL-07`](./BASELINE.md#bl-07-双治理模式唯一权威定义)。本文件额外执行以下确定性校验：

### `FC-10` 适用修订场景
基于 `memory_context_feedback` 命中率、冷层穿透率或 `eval_bench` 评测结果，微调 `tau_days`、`spaced_boost_alpha` 或 `tier_thresholds`，或为新 `MemoryKind` 补全默认值。

### `FC-11` 防失忆参数硬下限（Anti-Amnesia Gate）
1. `auto_hard_delete_forbidden` 必须恒为 `true`；
2. 参数块硬下限：`tau_days.preference >= 60`、`skill/procedure >= 30`、`fact >= 21`、`episode >= 7`、`note >= 3`；
3. 阈值单调性：`1.0 > l0_hot_core > l1_active_warm > l2_dormant_cool > 0.0`；
4. 严禁取消 `pinned` 与核心 `Identity` 豁免。

### `FC-12` 异常自愈
若调优后观测到冷层穿透率异常飙升或召回退化，立即执行 `eva_charter_update(target="forgetting_curve", rollback)` 恢复上一稳定版本。
