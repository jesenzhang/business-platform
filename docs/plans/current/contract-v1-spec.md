# PLAN-0017 Gate-1 合同 v1 实施契约

> 状态：候选，等待固定 SHA 的独立评审。
> 代码与 CI 基线：`15a2917dddf46fbd309603ef57b1309b0e86923d`，主干 CI 44706479222。
> 所有者：Contract Management。协作：Document Management、Document Intelligence、Policy、Identity、Organization、Audit 和 Business Console。

## 正式字段与版本

| 字段 | v1 规则 |
| --- | --- |
| `title` | 必填，去除前后空白后 1–200 Unicode 字符。拒绝控制字符。 |
| `amount` | 可选、整组更新。十进制字符串 `value` 与三位大写 `currency` 同时存在。金额非负，规范化为两位小数，最多十二位整数；v1 接受 CNY、USD、EUR。拒绝浮点输入、科学计数法和四舍五入。 |
| `effective_on`、`expires_on` | 可选 ISO `YYYY-MM-DD` 民用日期。两者均存在时起日不迟于截止日。 |
| 合同身份及范围 | `contract_id`、`tenant_id`、`organization_unit_id` 固定。聚合版本用于并发，内容版本按 1 开始递增。以服务器时钟记录业务时间，以可信主体记录操作者。 |

v1 的正式字段限于上表。相对方名称仍可出现在经授权的源文件中，Party 主数据及 `ContractParty` 引用待 Party Owner 契约。避免把抽取字符串当成 Party。文档、证据、提取及审阅 ID 是引用和出处，合同详情按权限返回。

- `CreateContract` 创建 Draft 与第一份内容快照，聚合版本与内容版本均为 1。组织必须为租户内可授权的活跃组织。
- `UpdateContractDraftFields` 与正式 Apply 追加内容版本，先做整份快照校验。显式手工更新使用完整正式字段 DTO。Apply 只替换选中有证据的字段，空选择、重复键、无实际变化均拒绝。
- `LinkDocumentRevision` 写合同当前 primary source 指针并递增聚合版本，Document Revision 由其 Owner 提供。链接快照随下一内容版本封存，现有历史版本的字段和出处保持原值。
- `RecordContractVersionSigned` 以 `expected_version` 与 `version_no` 绑定 Draft 的当前快照，要求存在已验证的当前来源，且该快照的文档引用与当前链接一致。签署仅记录经授权人员见证的既成签署事实，服务端保存 `signed_at` / `signed_by`，聚合版本递增，内容版本号保持。它不代签，也不声称验签或法务批准。
- v1 状态机为 Draft → Signed。Signed 禁止字段更新、重新关联及 Apply，原版本及来源不可覆盖或删除。补充协议与归档操作需下一切片新增业务意图及新版本。
- 空/非法 ID、版本溢出、无来源签署和非法状态操作均 fail-closed。读已签历史不依赖 DI Worker 在线。

## 来源、审阅与协调

Document Management 的 `DocumentRevisionRef` 包含 `document_id`、`revision_id`、`content_revision` 和 Owner 计算的 SHA-256。内部查询须包含租户，并验证该引用为可读活跃修订。Contract 只持有该引用和最小合同字段快照。应用时要求目标合同当前链接和 Document 当前活跃修订均与引用相等。

DI 的 `ReviewedCandidateRef` 绑定 `job_id`、`candidate_id`、`candidate_version`、`review_id`、审阅人和 Owner 确认的决定，并绑定同一不可变 Document Revision。证据引用为候选及其版本、字段键、该修订 ID、1-based inclusive 行范围。Apply 只接收字段键，服务器从 Owner 证据生成对应引用，验证规范化字段值与来源片段的对应关系。客户端不提交证据正文、来源行坐标或正式字段值。采用 `Accepted` 且版本匹配的审阅记录。 `Rejected` 和不能重新验证来源的通用 `Edited` 进入人工修正或重新处理路径。人工修正通过 Draft 用例审计，来源为手工录入。

现有真实 `ModelBackedExtractor` 的通用 prompt 只承诺自由形状 `fields`，解析后传入空 `Vec` 证据。确定性 extractor 只有标题/行计数等通用字段。DI 已提供证据行界校验、修订 ID、审阅与 durable UoW。S4 使用专用于受保护合同文档的版本化 profile `contract.fields.v1`，只请求上表字段的值和证据位置，确定性 fixture 使用同一规范化与证据校验。服务端从持久化文本复核位置及值，未证实字段不可选。保留 `document.generic.v1` 信封、通用抽取行为和固定六步管线。profile 与明确修订同 Job durable 元数据冻结，经 inline 与 separate AI 读取同一值和同一文本。已有 Job 缺 profile 时使用原行为。单行或连续行必须对值作确定性校验，JSON 用保留行号的字段定位，重复键、歧义金额/日期、越界或错源均不可用。正文、提示词、Provider 原始响应与存储位置不得进入日志或业务 DTO。

**动作边界**由同步应用用例和 Contract 本地 UoW 组成。人工通过现有 DI 创建和审阅 Job。Contract 的 Prepare 先从 DM、DI 和 Policy 取有效引用，存期望聚合版本、主体、选中字段的规范化补丁摘要、来源摘要和五分钟过期的单用途确认引用。Preview 返回该版本的字段差异，后端授权后才能读取。Confirm 是显式用户动作，在同一个 Execute 请求中确认绑定的准备结果。用例在执行阶段重新进行 Owner 查询及授权。获得新的授权决定前已经失效的权限必须拒绝。为避免读到相互不一致的快照，以授权决定前后读取的 Owner 版本及活动状态一致作为准入点，出现变更则拒绝并要求重新 Prepare。并发的权限/修订变更与 Apply 如果发生在该准入点之后，作为后续动作处理。测试在每个准入读前后注入变更，固定此时序。Contract CAS、凭据消费、幂等结果、Candidate 已应用唯一记录、版本、审计及 Outbox 同事务提交。并发中的失败方不写版本。依赖不可用时返回 503。完成通知使用现有 Outbox，首轮没有异步跨上下文写入、Inbox 消费或新流程引擎。确认事务前崩溃可以重试，事务后使用同幂等键读取同权限下原结果。

## 权限与内容边界

角色是由租户管理者经 PLAN-0013 创建与绑定的模板，S3 fixtures 通过同一生产途径设置。无默认业务授权和万能用户。

| 操作 | 权限与资源 |
| --- | --- |
| 列表/详情/版本 | `contract.read`，按角色绑定的 tenant、organization-unit、resource-type 或具体 contract。数据库先应用可见范围再分页，组织与租户状态由现有 Policy/Identity 决策。 |
| 新建 | `contract.create`，允许 tenant 或目标 organization-unit，创建前确认目标组织有效。 |
| 编辑、关联、Prepare 与 Execute | `contract.update`，具体合同范围。关联、Prepare 与 Execute 另需所涉 `document.read`。 |
| 记录已签署 | `contract.sign`，显式授予 Signer，具体合同授权同时需 `contract.read` 和来源 `document.read`。 |
| 提取与审阅 | 受管文档创建 Job 需 `contract.update` 与 `document.read`。读 Job/候选需 `contract.read` 与 `document.read`。写 DI Review 需 `contract.review` 与 `document.review`。 |
| 读内容预览 | `contract.read` 与 `document.read` 联合允许，历史版本须在访问的合同历史中存在同一修订引用。 |

激活受用例消费的 reserved 键，增加 `contract.sign`。保留 `contract.archive`。合同资料按 Confidential 处理。v1 接受在授权合同上传入口创建受管文档，由 Document Owner 在发布元数据前在同一事务持久化合同 `ResourceRef` 访问范围。历史普通文档若无该受管标记，不能直接关联。文档 Owner 以受管标记为准，旧的 document list/detail/upload、processing list/detail/candidate/review/cancel 及 CLI/MCP 可达路径也必须经过该边界，现行普通文档协议保持兼容。未授权的文档引用不出现在列表及候选中。应用的基线是活跃修订，预览授权则允许检查明确绑定的历史修订。状态不明时拒绝。相关协作作为跨上下文公开契约需要 [ADR-0030](../../adr/ADR-0030-contract-source-and-apply-authority.md)。

## Application 与 HTTP v1

路径均在 `/api/v1`，REST 采用现有成功/错误封套和可信上下文。租户及操作者无法被请求体覆盖。

| 命令 / 查询 | 端点及成功语义 |
| --- | --- |
| `CreateContract` / `ListContracts` | `POST /contracts` 201，输入 title、可选金额/日期、组织 ID；`GET /contracts` 200，过滤 status、organization_unit_id，最大 page_size 100，按 created_at 和 contract_id 稳定降序。 |
| `GetContractDetail` / `ListContractVersions` | `GET /contracts/{id}` 200，返回权限可见字段、状态、当前聚合及内容版本；`GET /contracts/{id}/versions` 200，分页返回版本、记录时间、字段快照、出处与签署记录。 |
| `UploadContractDocument` / `LinkDocumentRevision` | `POST /contracts/{id}/documents/upload` 201，沿用 multipart 上传限制并由 DM 返回受管文档修订；`POST /contracts/{id}/document-link` 200，输入 document_id、revision_id、content_revision、expected_version。 |
| `ReadContractDocumentPreview` | `GET /contracts/{id}/documents/{document_id}/revisions/{revision_id}/preview` 200。DM 验证内容完整性并返回授权的有界 UTF-8 内容，`text/plain; charset=utf-8`，`Cache-Control: no-store`，`X-Content-Type-Options: nosniff`。文件中 HTML 只按文字展示。单次上限 256 KiB，超限 413。 |
| `UpdateContractDraftFields` / `RecordContractVersionSigned` | `PATCH /contracts/{id}/draft` 200，完整字段和 expected_version；`POST /contracts/{id}/sign` 200，version_no、expected_version。 |
| `PrepareCandidateApply` / `PreviewCandidateApply` | `POST /contracts/{id}/candidate-applications` 201，job_id、candidate_id、candidate_version、selected_fields、expected_version；`GET /contracts/{id}/candidate-applications/{preparation_id}` 200，呈现正式值差异、候选来源和过期时间。 |
| `ApplyCandidate` | `POST /contracts/{id}/candidate-applications/{preparation_id}/confirm` 200，显式确认冻结预览与 expected_version，返回新版本。服务器验证准备单用途身份和摘要。 |

现有 DM/DI 路径继续使用 `POST /documents/{document_id}/processing-jobs`、`GET /processing-jobs/{job_id}`、`GET .../candidate`、`POST .../review`，其中创建与 Review 使用各自 Idempotency-Key。Read DTO 与 Owner 私有数据结构独立。cursor 封套绑定 tenant、过滤器、排序键、版本并经服务器校验。

- 每个 POST/PATCH 均接受并要求 `Idempotency-Key`，以 tenant、principal、用例、key 唯一，规范化请求指纹决定是否冲突。同 key+指纹返回已授权可重放的原状态和结果，保留 24 小时。正式 Apply 永久防重复键为 tenant、contract、candidate、candidate_version；命中后新键得到冲突。Prepare 过期单不可重启，创建新单需新键。
- 写入使用正整数 `expected_version`，第一次新建除外。确认凭据在执行和重放前都检查当前角色，留存结果不绕过访问控制。相同幂等请求成功后即便准备单过期仍可在保留期重放原响应。
- 401 未认证，403 当前主体缺公开操作权限，404 无权知道或不存在的资源。409 `CONTRACT_VERSION_CONFLICT`、`CANDIDATE_STALE`、`CONTENT_REVISION_MISMATCH`、`SIGNED_VERSION_IMMUTABLE`、`APPLY_ALREADY_COMMITTED`、`CONFIRMATION_EXPIRED`、`IDEMPOTENCY_KEY_REUSE`。422 `EVIDENCE_MISSING`、`CONTRACT_VALIDATION_FAILED`。依赖错误只见稳定的 503。请求及追踪 ID 按全局标准。
- 事件 `contract.created.v1`、`contract.document_revision_linked.v1`、`contract.version_created.v1`、`contract.fields_applied.v1`、`contract.version_signed.v1` 携带标准 envelope、contract_id、aggregate_version、version_no 和操作必要的结构化引用。拒绝属于保留审计事实，业务事件仅代表已提交变化。签署/候选拒绝审计只写安全 ID 和错误码。
- OpenAPI 与事件 schema 随 S3/S4 可调用契约提交，兼容门禁锁定已发布 v1 形状。S5 按已发布契约增补强类型客户端、使用 Astryx。不改现有请求头、载荷语义、主题状态、CSS 层级和确认绑定。等待实际 Apply、权限控制的内容预览、DI Review 完成再实现写入 UI。

## 验收与回滚

- S2 用纯 Domain 以及 Application Fake Port 证明状态、签署、重复及候选检查语义。S3 执行 PostgreSQL 真库契约（CAS、审计/Outbox 同事务、并发幂等）与 SQLite 单进程行为一致性。迁移仅追加各自 owner catalog 的新文件，保持已发布 SHA-256 和历史数据可读。
- S4 使用每种纯文本、Markdown 和 JSON 至少两份可共享脱敏/合成合同，其中每种包含一个成功字段应用样本和一个缺失或冲突负例。固定样本清单含 SHA-256、字段预期和明确证据行。故障测试含旧版本、旧修订、撤权、任一来源变更、已签保护与幂等重放。S6 在真正的 API、数据库、对象存储和两个 Worker 上复验，额外执行授权外部 Provider 小样本；单独记录 fixture 与真实 Provider 结果。未配置授权 Provider 时这一项 BLOCKED。
- 性能样本为两个租户各 1,000 合同，50 并发，预热后每个端点至少 200 个请求，记录 Runner/数据库配置和原始计时。List p95 ≤ 300 ms、Detail ≤ 200 ms、Apply（不含抽取时间）≤ 500 ms。DI 停止时列表/详情/历史版本仍可读。RPO 为进程故障后已提交合同零丢失。RTO 为故障注入后服务重启 60 秒内可读取已提交数据，Outbox 在 Worker 恢复后 120 秒内可被观察。并发/崩溃与租户隔离门禁详见计划 §8–12。
- 撤回路由发布或功能开关时保存合同版本、审阅和审计数据。仍受保护的文档继续执行访问约束。不会以回滚放宽历史文件访问。PR #19 的前端验证范围由 S5 接管，Web Office 编辑另行立项。
