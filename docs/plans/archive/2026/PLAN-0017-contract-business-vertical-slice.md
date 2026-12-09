# PLAN-0017 — Contract Business Vertical Slice

> 文档 ID：PLAN-0017
> 版本：0.2（S1 契约评审稿）
> 状态：**Integrated / Archived，2026-12-09**。交付由 [PR #29](https://github.com/jesenzhang/business-platform/pull/29) 合入 `e9b85de0534baf1052c809fcc33f249dcb9ab7de`。S6 固定候选 `9ec4dd126c2bcbda3a7ebd12785c910fe38b1a97` 通过独立验收。 [合入后主干 CI](https://github.com/jesenzhang/business-platform/actions/runs/48257746730) [S6 验收记录](../../../reports/2026-12-08-PLAN-0017-S6-ACCEPTANCE.md)
> 日期：2026-12-04
> 责任模块：Contract Management（正式字段与版本所有者）；协同：Document Management、Document Intelligence（`document-processing`）、Policy/IAM、Audit、Business Console Frontend
> 计划基线：`origin/main` @ `00c0ab53f2d4439a67bc86d998de5f5541262124`。[S0 独立复审](../../../reports/2026-12-04-S0-MAINLINE-BASELINE.md)固定到 `7d10b5510f9093d9e24cb08a070da9ebeedd23a0`。初稿保留在 `73c5caa`。
> 实施契约：[合同 v1（Gate-1 评审对象）](../../current/contract-v1-spec.md)。
> 权威输入（冲突时按 AGENTS.md §1）：`ENTERPRISE_BUSINESS_DOMAIN_ARCHITECTURE.md`（§5 合同领域基线）、`BOUNDED_CONTEXT_MAP.md`（§8/§12/§13）、`DATA_OWNERSHIP_AND_CONSISTENCY.md`、`SERVER_BACKEND_ARCHITECTURE.md`、`CODE_ARCHITECTURE.md`、`SECURITY_ARCHITECTURE.md`、`FRONTEND_DESIGN_SYSTEM_STANDARD.md`、`API_AND_EVENT_CONTRACT_STANDARD.md`、`ARCHITECTURE_FITNESS_FUNCTIONS.md`、`DOCUMENT_MANAGEMENT.md`、ADR-0010/0011/0012/0013/0019/0022/0024/0027
> 关联计划：PLAN-0014（Active / Review-first，**非本计划准入条件**）、PLAN-0006（Proposed / BLOCKED，另行评审）、PLAN-0008（已归档，文档修订与证据基础）、[PR #19 前端候选重评估](../../../reviews/2026-11-19-pr19-contract-frontend-recheck.md)
> 编号说明：0017 已登记给 Contract；已归档的 [PLAN-0016](PLAN-0016-astryx-frontend-design-system-adoption.md) 属于 Astryx 前端设计系统，编号不可复用

## 1. 定位与状态

任务顺序为 S0 核查治理，S1 契约冻结与激活，S2–S6 按阶段提交和独立验收固定 SHA。既有计划初审为 PASS WITH COMMENTS，S1 评审范围为可执行的完整契约。

- 合同切片**无需等待 PLAN-0014 的 R2 准入**即可并行编制与评审；PLAN-0014 的 review/test 工作不替代本合同链路验证。
- **实施准入**：审计补丁已集成，主干固定 SHA 的十项 CI 全部通过。Gate-1 两项独立契约复审通过。
- PLAN-0006 保持 BLOCKED，PLAN-0009 保留既有只读 rehearsal。候选按固定 SHA 获取 CI，不自动合并高风险实现。
- 本计划不改变任何长期边界；新增跨上下文访问与 Apply 规则由 [ADR-0030](../../../adr/ADR-0030-contract-source-and-apply-authority.md) 共同评审。

## 2. 目标与非目标

### 2.1 目标

以**一个固定闭环**验证平台现有 Document / Processing / Policy / Audit / Frontend 基础，并交付合同领域第一个真实业务垂直切片：

```text
合同列表与详情
  → 文档修订（Document Management 拥有的内容修订）
  → 抽取与证据（document-processing 的 Candidate + Evidence）
  → 人工审阅（CandidateReview 决定，仍不是业务事实）
  → 应用候选（Contract Management 的 Application Use Case）
  → 生成合同新版本（ContractVersion，正式字段与版本由 Contract 拥有）
```

该闭环必须同时证明：租户隔离、幂等、版本冲突、已签版本保护、审计追溯五项验收；证明跨上下文协作只通过 Application API + 事件 + 幂等，不使用共享事务。

### 2.2 非目标

- 不实现 Approval / Finance / Legal / Business Assurance / Party 主数据的完整业务闭环；PartyId 只作为引用。
- 不扩展抽取流水线：`ValidateSource → DetectType → ExtractText → ExtractFields → ValidateCandidate → AwaitReview` 固定管线不变；不引入通用 DAG、调度器、Workflow Designer、OCR 平台、Model Gateway。
- 不在首轮处理 PDF / Office / 图片：现有 `crates/document-processing/src/domain/pipeline.rs` 仅接受 `text/plain`、`text/markdown`、`application/json`，并强制严格 UTF-8。
- 不新增 Bounded Context、数据库、进程或部署单元。合同 Outbox 的主题及 broker 接入由 [ADR-0031](../../../adr/ADR-0031-contract-outbox-jetstream.md) 界定。S3 可以按现有依赖方向增加仅服务 Contract 的 PostgreSQL/SQLite 适配器 crate。
- 可追加新端点的强类型客户端，保持 `apps/business-console/src/api.ts` / `src/contracts.ts` 中已发布接口语义，禁止引入页面级全局 CSS，不改变 Astryx/Tailwind 层级与主题单一状态来源（见 AGENTS.md §17、ADR-0027）。
- 不把 Candidate Review accepted、ProcessingJob Completed 或 UI 提交成功表述为合同正式写入成功。
- 不使用真实客户合同、密钥、生产 URL 或未脱敏样本。

## 3. 目标 Bounded Context、数据所有者与统一语言

### 3.1 唯一权威所有者

| 数据 / 事实 | 唯一所有者 | 其他上下文允许方式 |
|---|---|---|
| Contract、ContractVersion、ContractTerm、Amount/Period、ContractLifecycleState、ContractParty（引用 PartyId）、合同侧文档关系 | **Contract Management** | ContractId/Version 引用、公开 Query、版本化事件；不得直接写私有表 |
| Document、DocumentVersion / DocumentRevision、文件字节与存储引用、内容访问授权、文档生命周期 | **Document Management** | DocumentId + 明确 Revision 引用；公开内容授权 API；不得复用或覆盖其他上下文写入 |
| ProcessingJob、步骤/checkpoint、AI Task、ExtractionCandidate、CandidateEvidence、CandidateReview、Worker lease/fence/retry 业务记录 | **Document Intelligence**（`document-processing`） | 公开候选/审阅 Query 与应用命令；返回带来源 Revision/Evidence 的候选，不返回 raw text |
| Lease、fence、重试、取消、恢复的**执行机制** | Durable Task Execution | 仅为 DI 提供机制，不成为第二业务状态所有者（AGENTS.md §15 / ADR-0010/0011） |
| Principal、TenantContext、RoleBinding、ResourceScope、Policy Decision | Identity / Organization / Policy | 进入 Application 前建立；业务上下文拥有“何种状态下允许何种操作” |
| Runtime AuditEvent、Outbox 发布事实 | Audit / 基础设施适配 | 应用用例产生审计意图；与业务事件可关联但不可互相替代 |
| Party 主数据 | Party & Counterparty | ContractParty 仅保存 PartyId 引用；本切片不写 Party |

### 3.2 统一语言与关键不变量

- **Candidate 不是正式业务事实**。候选只表达“抽取系统认为可能是什么”，必须带 `content_revision`、证据行号/片段来源、pipeline version 与生成主体。
- **ProcessingJob Completed ≠ 业务完成**。执行状态的成功不自动推进合同状态；只有 Contract Application 在校验权限、版本、冲突、业务规则后写入才形成正式事实。
- **修订绑定**：合同只能引用明确的 Document Revision；新修订不得静默复用旧修订的 OCR/抽取结果；证据必须能追溯到该 Revision。
- **已签版本不可覆盖**：任何字段应用、修订替换、删除都不得修改已签署 ContractVersion；变更必须生成新版本并保留历史。
- **Reference + Snapshot**：跨上下文长期结论保存 SourceRef（context、aggregate_id、resource_version、observed_at）与最小 Snapshot（字段、来源版本、checksum），不只是指向“当前值”。
- **Review 与 Apply 分离**：审阅决定留在 DI；正式字段写入由 Contract Use Case 执行，使用 Prepare → Preview → Confirm → Execute，确认绑定主体、租户、目标版本、nonce、过期时间。

## 4. 架构影响

- **模块边界**。沿用模块化单体。S2 在 `crates/contract` 内实现 Domain、Application 与端口。S3/S4 在外层加入存储适配器与 Delivery，Contract 迁移沿用自身命名空间。
- **依赖方向**：Domain 不依赖 Axum/SQLx/Reqwest/SDK/`apps/*`；Application 只依赖 Domain 与端口；API 只做协议转换；Infrastructure 实现端口；`apps/*` 作为 composition root 装配。核心层不得引用 Document Management / document-processing 的私有 Row。
- **跨上下文方式**：Contract ↔ Document Management ↔ Document Intelligence 仅通过公开 Application API、版本化集成事件、幂等消费者；同一上下文内使用本地事务 + Outbox；**禁止跨上下文共享写事务、私有表 FK、任意 JOIN 或共享可变 BusinessBase 表**。
- **进程编排**：首个闭环通过同步 Application 用例、Contract 单用途准备记录与本地事务协调。DI 继续独立运行固定 durable 工作流，Outbox 发布已发生的事实。
- **持久化**：PostgreSQL 是多 Worker 生产权威；SQLite 仅本地单进程（`BEGIN IMMEDIATE`），不得用于生产、并行或多 AI 配置。写命令与 Outbox 在同一本地事务提交；消费端按至少一次交付设计。
- **前端**：仅表现层。PR #19 的前端候选需在 Astryx 基线（ADR-0027 / PLAN-0016 已归档 / STD-FRONTEND-001）下重评估，作为本计划**受门禁的前端工作包**，不单独形成合同 E2E 声明；见配套重评估笔记。
- **ADR**：ADR-0030 登记受管合同文档范围、签署授权和应用边界。状态以固定 SHA 评审的实际结果为准。

## 5. 公开 Application API 与事件

[合同 v1 实施契约](../../current/contract-v1-spec.md#application-与-http-v1)定义命令、查询、权限、路径、响应、幂等和错误码。新增端点的 OpenAPI 和事件 schema 随 S3/S4 提交。Document 与 DI 的既有公开端点及 Worker 契约走兼容路径。

## 6. 一致性、幂等、并发与补偿

- Contract 本地事务提交业务版本、幂等、一次性确认消费、审计和 Outbox。乐观锁与候选唯一约束共同保护重复及并发执行。Contract 读路径支持读己之写。
- Contract 应用用例从 DM 和 DI 公共查询验证受管文档的活跃修订与已审阅版本。最终检查及并发语义按[实施契约](../../current/contract-v1-spec.md#来源审阅与协调)。依赖不可用或不一致时 fail-closed。
- 已签版本不可覆盖。首轮签署仅记录被授权人员确认已有签署，后续补充协议需要另行实现可追踪新版本。
- 保留失败/拒绝的安全审计元数据及来源引用。进程重启可重放未确认事务与已提交幂等结果。文档生命周期与对象协调归 Document Owner。

## 7. 身份、租户、授权与数据分类

外部 OIDC 建立身份，服务端从可信上下文获取主体和租户。现有 PLAN-0013 Policy 提供权限、组织范围、资源级角色绑定与撤销。详细键、角色模板及资源定义见[实施契约](../../current/contract-v1-spec.md#权限与内容边界)。合同数据和受管文档均按 Confidential 处理。内容预览经过双资源授权，响应正文取自指定 Document Revision，存储位置、提示词和 Worker 凭据保持内部。

## 8. 质量属性与可测量验收

| 属性 | 可测量场景 / 验收阈值 |
|---|---|
| 租户隔离 | 负向用例矩阵覆盖跨租户 list/detail/processing-job/candidate/review/apply/preview；**越权成功次数 = 0**，全部返回 403/404；Repository、ObjectKey、Cache、Event、日志均带 tenant 约束 |
| 幂等 | 同一 `Idempotency-Key` 重放 N 次：正式 ContractVersion 新增数 = 1，响应一致；相同键不同摘要 100% 返回 409；事件重复投递不产生第二个版本 |
| 版本冲突 | 两个 concurrent Apply 使用同一 `expected_version`：恰好 1 成功、1 冲突；无 lost update；`CANDIDATE_STALE` / `CONTENT_REVISION_MISMATCH` 可复现 |
| 已签版本保护 | 对所有写命令尝试修改已签版本：成功次数 = 0；每次尝试均有审计事实；原版本 checksum/引用不变，签署后的变更不在 v1 公开协议内 |
| 审计追溯 | 每个成功 Apply 可沿 `ContractVersion → Candidate(id/version) → Evidence(content_revision + line) → Reviewer principal → decision → event_id → trace_id` 完整追溯；E2E 样本追溯完整率 = 100%，任一缺失即失败 |
| 首轮样本与格式 | [固定验收集](../../current/contract-v1-fixtures/README.md)的纯文本、Markdown、JSON 各一正一负，含 SHA-256、预期字段和出处。另覆盖不支持类型、非法 UTF-8、超长内容、修订不匹配及缺证。PDF/Office/图片仍为 NOT RUN。 |
| 性能/容量 | 测试环境 1,000 contracts/tenant：List p95 ≤ 300 ms、Detail p95 ≤ 200 ms、Apply 排除处理时间 p95 ≤ 500 ms；超出阈值记录实测值并由 Owner 决定调整，不宣称通过 |
| 可用性/故障隔离 | DI Worker 停摆时 Contract list/detail/已存版本查询仍可用；ProcessingJob 状态查询不依赖业务写入；故障注入下过期确认令牌仍被拒绝、目标版本变化后确认失效、权限与版本校验不被绕过 |
| 恢复与 RPO/RTO | 已提交逻辑事件不丢且 event_id 唯一，传输可重投，消费效果幂等。lease 过期由新 Worker fence 接管。RPO 为已提交合同零丢失。重启后读取 RTO 60 秒，Worker 恢复后 Outbox 观测 RTO 120 秒 |
| API/Event 兼容 | 现有端点无破坏性差异；OpenAPI/JSON Schema 差异检测进入 CI；未知事件字段可忽略；历史消息重放测试通过 |
| 前端（受门禁 WP） | 仅表现层变更；`npm run lint/typecheck/test/build/test:e2e`、`npx astryx doctor`、`tests/styles.test.ts` 通过；附真实 Chromium 截图与交互证据；既有 API/DTO 语义保持兼容 |

## 9. Fitness Functions（架构门禁）

- 依赖方向：`scripts/check-architecture.ps1` 或等价检查证明 Domain 无 Axum/SQLx/Reqwest/供应商 SDK/`apps/*`；Application 不依赖 API/Infrastructure；基础设施类型不进入核心接口。
- 数据所有权：静态检查证明无跨上下文私有表写入、无跨 Context Repository 引用、无任意 JOIN 后直接写回；migration 文件标注所属上下文。
- 契约：Rust OpenAPI 生成 + 破坏性差异检测；事件 JSON Schema 校验；公开 DTO 中 `object_key|storage_key|bucket|raw_text|prompt|credential|lease` 关键字/字段的负向测试。
- 安全：未认证、跨租户、IDOR、Mass Assignment、重复/过期确认、Secret 泄漏、生产 fail-closed 配置测试。
- 幂等/版本：相同键重放、摘要冲突、`expected_version` 冲突、已签版本不可变、事件重复/乱序/重放的自动化用例。
- 长任务：ProcessingJob 崩溃、重复、重试、取消、lease/fence recovery 与 SQLite 生产配置拒绝用例。
- 文档同步：计划索引、ADR 索引、OpenAPI/Schema、迁移清单与本文状态一致；Review 记录引用实际 commit/CI。
- 前端：`styles.test.ts` 仅允许外壳类、无新增页面级全局 CSS；Astryx doctor 与 Chromium 证据齐备。
- 提交前门禁：`cargo fmt --all -- --check`、`cargo check --workspace --all-targets --all-features`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、`cargo test --workspace --all-features`；无法执行时记录 `NOT RUN` / `BLOCKED`，不得宣称通过。

## 10. 测试分层

1. **Domain 纯单元测试**：Contract 状态机、已签版本不可变、Candidate/Evidence 绑定不变量、版本号递增、拒绝非法转换；无 DB/网络/Tokio Runtime。
2. **Application + Fake Ports**：Create/List/Detail/Link/Update/Apply/Sign 用例；幂等记录、expected_version、Outbox 写入、授权决策、同步协调及失败时序。
3. **真实 PostgreSQL + MinIO 契约测试**：Repository、Outbox 多 Worker、lease/fence/崩溃恢复、取消与重放、对象一致性扫描、迁移 status（仅允许明确缺失 migration table 的忽略）；CI 必须 `--include-ignored`，本地无 DB 时带原因 `#[ignore]`。
4. **API 安全测试**：OIDC/租户/资源权限、403/404 无枚举、错误码、无内部 key/正文泄漏、opaque cursor、幂等与乐观锁、OpenAPI 兼容。
5. **审计测试**：业务写入与 Audit/Outbox 原子性、追溯链完整、审计与 Runtime Audit 可关联但不互相替代。
6. **E2E（首轮脱敏样本）**：固定闭环全链路；纯文本/Markdown/JSON 各自成功路径 + 负例；重复事件、审阅冲突、旧版本提交、已签保护；前端 Playwright 需真实或确定性授权 fixture，否则记 `BLOCKED/NOT RUN`。
7. **依赖/安全扫描**：secret、漏洞、许可证、镜像扫描；前端依赖 lockfile/license 记录。

S1 的独立评审范围为实施契约。各实现阶段按 §11 记录合同业务测试与其他实际门禁的证据。

## 11. 分阶段步骤与依赖门禁

| 阶段 | 步骤 | 门禁 / 证据 | 状态 |
|---|---|---|---|
| Gate-0（P0） | 验证当前 `origin/main` 与安全审计 | [PR #25](https://github.com/jesenzhang/business-platform/pull/25) 完成激活时的修复。[PR #30](https://github.com/jesenzhang/business-platform/pull/30) 修复后续审计发现。恢复 Gate-0 的主干提交 `87a65ae219eca91c53538bfdb7ecdbec10f68a70` 的严格审计和[十项 CI](https://github.com/jesenzhang/business-platform/actions/runs/48254195599) 通过。 | **PASS** |
| Gate-1（S1） | 独立评审合同 v1 实施契约及 ADR-0030 | 两位 reviewer 复审 `20e0163148475c38b6cec4d2961766fdfe647113` 均通过，[评审记录](../../../reviews/2026-12-04-plan0017-activation-review.md) | **PASS** |
| 阶段 2 | Contract Domain + Application 用例与端口（不接 HTTP、不启 Worker） | 固定 `dc3ff44` 的 14 项合同测试、全仓门禁和[两项独立复审](../../../reviews/2026-12-04-plan0017-s2-review.md)通过 | **PASS** |
| 阶段 3 | 合同 PostgreSQL / SQLite 适配器、增量迁移与 PLAN-0013 授权；Outbox、幂等存储、版本并发 | `29cde5d` 的真实数据库契约、迁移、全仓门禁及[独立复审](../../../reviews/2026-12-04-plan0017-s3-review.md)通过，[固定提交 CI](https://github.com/jesenzhang/business-platform/actions/runs/47520250733) 十项成功 | **PASS** |
| 阶段 4 | 公开 Contract List/Detail、LinkDocumentRevision、ApplyCandidate、Sign；与 DM/DI 公开 API 和事件集成 | [两项独立复审](../../../reviews/2026-12-07-plan0017-s4-checkpoint-review.md)通过。[固定提交 CI](https://github.com/jesenzhang/business-platform/actions/runs/47762491217) 十项成功，包含真实 PostgreSQL、MinIO 与 E2E。 | **PASS** |
| 阶段 5（受门禁前端 WP） | 按 Astryx 基线完成合同列表、详情、文档关联、抽取审阅和字段应用 | 既有客户端和 DTO 语义兼容，无页面级全局 CSS，全部前端门禁 + Chromium 证据。合同 Apply、预览及 DI Review 已通过真实 API 验证。固定提交 `431ef0e` 获得两项独立复审通过，[CI 十项成功并保存真实 Chromium 截图](https://github.com/jesenzhang/business-platform/actions/runs/47954689055)。 | **PASS** |
| 阶段 6（收口） | 脱敏样本 E2E、全部门禁、文档同步、独立验收评审、计划状态迁移 | 固定候选 CI、组合 E2E、Release 性能、进程恢复、真实 Provider smoke、JetStream TLS 权限与投递恢复、备份恢复及五个镜像扫描通过。固定候选十三项 CI 和独立复审通过。 [独立验收记录](../../../reports/2026-12-08-PLAN-0017-S6-ACCEPTANCE.md) | **Accepted Candidate** |

**依赖规则**：PLAN-0014 R2 准入不是本计划前置条件；PLAN-0006 必须继续 BLOCKED；Gate-0 与独立通过的 Gate-1 是阶段 2–6 的硬门禁；阶段 5 依赖阶段 4 的 Owner 契约发布。

**阶段 4 执行记录，2026-12-07**。受管上传、修订预览、抽取 Job 序号、Apply/Sign 应用入口和 Owner 版本核验已接线。新增真实 OIDC、持久化与对象读取入口的 [HTTP 契约测试](../../../../apps/business-api/tests/contract_http.rs)，以及 [OpenAPI 和事件 schema](../../../../openapi.json)。SQLite 与真实 PostgreSQL 已验证 Policy 撤权读写的三种排序和受管文档抽取序号。真实 PostgreSQL 验证了到期上传预约不能提交且可重试回收。固定提交 `6d65a9783f1c022fbc851fcaa35313aeef5ff9e8` 独立规格及规范复审均为 **PASS**，通过完整 CI 后开放 S5。阶段 5 通过后开始 S6 整体验收。 [检查点审查与关闭条件](../../../reviews/2026-12-07-plan0017-s4-checkpoint-review.md)

## 12. 回滚与完成定义

### 12.1 回滚

- 迁移先兼容扩展、再迁数据、再切换读取、最后清理；禁止修改历史迁移文件；保留旧读路径与兼容窗口。
- 提供按用例关闭的开关/路由下线能力：关闭新增 Contract 端点或前端入口不影响既有 Document/Processing 行为；已写入数据不物理删除。
- 已发布事件不可撤回：出错以新事件与新业务动作补偿（拒绝/重新应用/新版本），Dead Letter 不自动成为终态；保留 Candidate、Evidence、Review 与审计事实。
- 回滚需同时回滚 OpenAPI/Schema、权限绑定、前端入口与 Runbook；回滚后重跑契约与安全门禁。

### 12.2 完成定义（DoD）

- [x] Gate-0 当前主干 CI 全绿且有固定 SHA / run ID 证据，当前严格审计无未处理发现。
- [x] 实施候选的 Rust 门禁与架构 Fitness 全绿（固定候选 CI）。
- [x] 固定闭环六步 E2E 在 API/服务层通过；首轮脱敏纯文本/Markdown/JSON 样本与负例均有结果记录。
- [x] 五项验收（租户隔离、幂等、版本冲突、已签版本保护、审计追溯）有可复现测试与证据。
- [x] API/Event、OpenAPI、Schema、错误码、权限键、迁移清单与本文同步；需要 ADR 的变更已接受。
- [x] 前端受门禁工作包完成且 Astryx 门禁与 Chromium 证据齐备；若阶段 5 为 `BLOCKED`，则不得宣称含 UI 的合同端到端闭环完成，并在 DoD 中记录 `BLOCKED` 项与 Owner 承诺。
- [x] Gate-0 与 Gate-1 均通过，计划转为 Active。
- [x] S6 固定候选通过独立验收后标记 Accepted Candidate。

## 13. 风险与后续证据

- **供应链更新**：固定 SHA 的历史 CI 和当前 RustSec 数据库观测分别记录。锁文件修复保持现有 ignore，主干恢复后重新核查。
- **受管来源与证据**：主干普通 Document/DI 路由以租户为边界，现有真实 extractor 也未生成证据。S4 需要所有既有入口的受管范围测试、受管上传、授权预览及合同字段 profile。S5 依赖 S4 的真实后端。
- **最终确认风险**：在预览与正式执行之间撤权、换修订、换候选或签署均有具名拒绝场景。并发时序和实际提交记录绑定到固定测试样本。
- **样本与运行环境**：可共享样本足以验证技术与业务契约。外部 Provider、实栈与性能结论须有真实执行记录。
- **PR #19**：合同前端范围由 S5 接管。早期编号冲突与合并风险见 [S0 处置](../../../reports/2026-12-04-S0-MAINLINE-BASELINE.md#分支与-pr-处置)。

2026-11-19 初稿和初审的意见保留在 Git 和[独立初审](../../../reviews/2026-11-19-plan0017-independent-review.md)。

## 14. 归档结论

- 业务交付由 [PR #29](https://github.com/jesenzhang/business-platform/pull/29) 合入 `e9b85de0534baf1052c809fcc33f249dcb9ab7de`。完整合同闭环、Outbox TLS 与主题权限、故障恢复及五份严格镜像扫描均通过独立验收。 [固定候选 CI](https://github.com/jesenzhang/business-platform/actions/runs/48205657962)
- 镜像发布、预生产部署和现场演练 **NOT RUN**。许可证声明已盘点，策略执行 **NOT RUN**。这些事项由后续发布流程记录。
- PLAN-0014 独立跟踪模块 R2。PLAN-0006 的激活需另行审核。合同 PDF、Office 和图片抽取留待后续业务计划。
