# PLAN-0017 Gate-1 合同 v1 实施契约

> 状态：已冻结，固定契约 SHA `20e0163148475c38b6cec4d2961766fdfe647113` 的[两项独立评审通过](../../reviews/2026-12-04-plan0017-activation-review.md)。实施状态以 PLAN-0017 门禁为准。
> 代码与 CI 基线：`15a2917dddf46fbd309603ef57b1309b0e86923d`，主干 CI 44706479222。
> 所有者：Contract Management。协作：Document Management、Document Intelligence、Policy、Identity、Organization、Audit 和 Business Console。

## 正式字段与版本

| 字段 | v1 规则 |
| --- | --- |
| `title` | 必填，去除前后空白后 1–200 Unicode 字符。拒绝控制字符。 |
| `amount` | 可选、整组更新。十进制字符串 `value` 与三位大写 `currency` 同时存在。金额非负，规范化为两位小数，最多十二位整数；v1 接受 CNY、USD、EUR。拒绝浮点输入、科学计数法和四舍五入。 |
| `effective_on`、`expires_on` | 可选 ISO `YYYY-MM-DD` 民用日期。两者均存在时起日不迟于截止日。 |
| 合同身份及范围 | `contract_id`、`tenant_id`、`organization_unit_id` 固定。聚合版本用于并发，内容版本按 1 开始递增。以服务器时钟记录业务时间，以可信主体记录操作者。 |

v1 的正式字段限于上表。相对方名称仍可出现在经授权的源文件中，Party 主数据及 `ContractParty` 引用待 Party Owner 契约。避免把抽取字符串当成 Party。文档、证据、提取及审阅 ID 都是出处引用，由来源 Owner 授权。

- `CreateContract` 创建 Draft 与第一份内容快照，聚合版本与内容版本均为 1。组织必须为租户内可授权的活跃组织。
- `UpdateContractDraftFields` 与正式 Apply 追加内容版本，先做整份快照校验。显式手工更新使用完整正式字段 DTO 并封存当前关联来源。手工更新只要正式字段或封存来源有变化即可追加。Apply 只替换选中有证据的字段，空选择、重复键、无实际变化均拒绝。
- `LinkDocumentRevision` 写合同当前 primary source 指针并递增聚合版本，Document Revision 由其 Owner 提供。链接快照随下一内容版本封存，现有历史版本的字段和出处保持原值。
- `RecordContractVersionSigned` 经 Prepare、Preview、Confirm 和 Execute 以 `expected_version` 与 `version_no` 绑定 Draft 的当前快照。签署校验取 Contract 已封存的出处与 DM 当前状态，要求快照的文档引用、当前链接和 DM 活跃修订一致。即使该快照由候选生成，签署也无须查询 DI、最新 Job、当前候选或审阅状态，DI Worker 下线不阻断签署。记录经授权人员见证的既成签署事实，服务端保存 `signed_at` / `signed_by`，聚合版本递增，内容版本号保持。代签、电子验签和法务批准均在范围外。
- v1 状态机为 Draft → Signed。Signed 禁止字段更新、重新关联及 Apply，原版本及来源不可覆盖或删除。补充协议与归档操作需下一切片新增业务意图及新版本。
- 空/非法 ID、版本溢出、无来源签署和非法状态操作均 fail-closed。读已签历史不依赖 DI Worker 在线。

## 来源、审阅与协调

Document Management 的 `DocumentRevisionRef` 包含 `document_id`、`revision_id`、`content_revision` 和 Owner 计算的 SHA-256。内部查询以 `(tenant_id, contract_id, document_id, revision_id)` 限定，仅接受不可变的 DM 保护引用 `(tenant_id, kind=contract, resource_id=contract_id)` 与目标完全一致的资源。同租户内另一合同的文档也返回 404。Link、Apply、Sign 均要求引用为 Owner 确认的 Active / Present 最新修订。Contract 只持有该引用和最小合同字段快照。Apply 和 Sign 还要求目标合同当前链接与引用相等。

Document Owner 以受管标记作为保留依据，写入它后即以业务引用拒绝 Trash / Purge，包括已签快照和历史版本。受管标记 v1 只增不删，未关联上传的待清理对象须经过后续明确的保留策略。Archive 仅改变生命周期，版本和字节仍保留。普通文档生命周期通过既有途径执行。受管文档若有新修订，旧字节与引用保留，Link / Apply / Sign 只能使用新活跃修订，已签版本的明确历史引用仍允许在 Present 状态经授权读取。

DI 的 `ReviewedCandidateRef` 绑定 `job_id`、`candidate_id`、`candidate_version`、`review_id`、审阅人和 Owner 确认的决定，并绑定同一不可变 Document Revision。证据引用为候选及其版本、字段键、该修订 ID、1-based inclusive 行范围。Apply 只接收字段键，服务器从 Owner 证据生成对应引用，验证规范化字段值与来源片段的对应关系。客户端不得提交证据正文、来源行坐标或正式字段值。采用 `Accepted` 且版本匹配的审阅记录。`Rejected` 和无法重新验证来源的通用 `Edited` 进入人工修正或重新处理路径。人工修正通过 Draft 用例审计，来源标记为手工录入。

DI 在受管修订内给新建 Job 分配持久、单调的运行序号。Prepare 和 Execute 只接受该修订下最新序号 Job 的成功且已接受的候选。创建新 Job 后，旧 Job 的候选立即失效。新 Job 正在运行、失败或取消时也拒绝回落到旧候选。Job 重试保留序号。版本、审阅或最新 Job 不匹配返回 `CANDIDATE_STALE`，无证据的选中字段返回 `EVIDENCE_MISSING`。

现有真实 `ModelBackedExtractor` 的通用 prompt 只承诺自由形状 `fields`，解析后传入空 `Vec` 证据。确定性 extractor 只有标题/行计数等通用字段。DI 已提供证据行界校验、修订 ID、审阅与 durable UoW。S4 使用专用于受保护合同文档的版本化 profile `contract.fields.v1`，只请求上表字段的值和证据位置，确定性 fixture 使用同一规范化与证据校验。服务端从持久化文本复核位置及值，未证实字段不可选。保留 `document.generic.v1` 信封、通用抽取行为和固定六步管线。profile 与明确修订同 Job durable 元数据冻结，经 inline 与 separate AI 读取同一值和同一文本。已有 Job 缺 profile 时使用原行为。单行或连续行必须对值作确定性校验，JSON 用保留行号的字段定位，重复键、歧义金额/日期、越界或错源均不可用。正文、提示词、Provider 原始响应与存储位置不得进入日志或业务 DTO。

**动作边界**由同步应用用例和 Contract 本地 UoW 组成。人工通过现有 DI 创建和审阅 Job。Apply / Sign 在 Prepare 持久化相同的准备记录形状，包含 tenant、principal、contract、目标内容版本、期望聚合版本、动作、风险 `high`、预计影响、来源摘要、操作摘要、五分钟过期时间、一次性随机 nonce、原始 request_id 与 trace_id。nonce 作为内部受限字段保存，只有通过权限重检且与准备主体匹配的 Preview 才返回。服务端按固定类型字段序列生成 SHA-256 摘要，字段选择排序、金额及日期规范化，绑定全部上述字段。Preview 返回准备结果的差异或签署影响、确认摘要与 nonce，并设置 `Cache-Control: no-store`。显式 Confirm 与 Execute 是同一次写请求。端口在最新 Owner 状态上重新计算影响与摘要。目标、主体、版本或来源改变时准备记录不可沿用。

**最后准入与时间**。Identity、Organization、Policy、DM 和 DI 公开所需的权威只读业务视图及单调版本。以每个 Owner 本地事务内关联变更的版本作为栅栏，覆盖主体启用/成员资格、绑定与角色权限、组织范围、DM 受管标记/修订/可用性、DI 最新 Job/候选与审阅。范围包含集合成员变化，版本不可复用。执行先读取所有适用 Owner 的版本，再读取相应视图并计算授权与来源，然后记录暂定的 `admitted_at` 并重新读取所有适用 Owner 的版本。只有全部首尾版本一致，暂定时间才成为有效的共同准入点。任何已观察到的版本变化都导致拒绝，即使变化发生在暂定时间之后。只有在最终校验全通过时，发生于有效准入点之后且未被此次尾读观察到的变更才可按后续动作排序。Policy 结果绑定 tenant、principal、操作、权限键、Contract 及 Document 的真实资源范围，以及该快照中最早的授权时间边界（包括身份凭据与角色绑定到期）。若不存在时间限制，则以准备过期时间为上限。依赖读失败返回 503，视图改变或授权过期时明确拒绝，客户端重新 Prepare。Apply 始终验证 DI。签署始终使用 Contract 已封存的出处与当前 DM 修订，来源校验不包含 DI。S4 使用实际适配器交错测试首读与决策之间、暂定时间与受影响 Owner 尾读之间发生的撤权/失效/修订推进，以及版本确认后未被尾读观察到的后续变更。各 Owner 独立维护本地事务及私有数据边界。

DI 的受管候选读取契约先对照持久化的 Job、租户、候选和内容版本，再从 Job 的不可变来源取出精确修订 ID。Provider 响应仅提供字段值和证据位置。

Contract 在本地事务中按 `expected_version` 做 CAS，并在条件更新消费确认凭据前检查数据库时钟早于准备和授权到期时间。凭据、幂等结果、Candidate 已应用唯一记录、版本/签署、审计与 Outbox 原子提交。并发中的失败方不写版本。事务前崩溃可重试，事务后使用同幂等键经重新授权读取原结果。完成通知通过现有 Outbox；首轮只需这一用途，无异步跨上下文写入、Inbox 消费或新流程引擎。日志、事件和审计不保存 nonce 或 Preview digest 可重放凭据。

## 权限与内容边界

角色由租户管理者通过 PLAN-0013 创建与绑定，S3 fixtures 通过同一生产途径设置。v1 模板为 Viewer（`contract.read`、`document.read`）、Editor（Viewer 权限加 `contract.create`、`contract.update`）、Reviewer（Viewer 权限加 `contract.review`、`document.review`）、Signer（Viewer 权限加 `contract.sign`）。每个相关资源都必须独立满足权限和 scope。Tenant 或组织范围按绑定生效，`resource-type` 或精确 `resource` 分别使用 `contract` 与 `document` 资源类型。组织范围用于受管文件时只采用服务器从同一受管合同获得的组织。无默认业务授权，兼容治理权限桥不授予这些键。

| 操作 | 权限与资源 |
| --- | --- |
| 列表/详情/版本 | `contract.read`，按角色绑定的 tenant、organization-unit、resource-type 或具体 contract。数据库先应用可见范围再分页，组织与租户状态由现有 Policy/Identity 决策。符合合同读取权限即可读取正式字段与版本，来源字段另按下文过滤。 |
| 新建 | `contract.create`，允许 tenant 或目标 organization-unit。创建前确认目标组织有效。新建的幂等结果按该组织范围重检，且对返回的合同检查 `contract.read`。 |
| 编辑、受管上传 | `contract.read` 与 `contract.update`，具体合同范围。文件由 DM 创建，上传仅要求目标 Draft 的读取与更新授权。 |
| 关联 | `contract.read` 与 `contract.update`，加目标受管文档 `document.read`。 |
| Apply 的 Prepare、Preview、Confirm / Execute 和幂等重放 | `contract.read` 与 `contract.update`，加来源 `document.read`。Preview、确认和重放严格绑定原主体，即使同租户同权限的其他人也不可读取原准备。 |
| Sign 的 Prepare、Preview、Confirm / Execute 和幂等重放 | `contract.read` 与 `contract.sign`，加来源 `document.read`。同样绑定原准备主体。 |
| 提取、取消与审阅 | 受管 Job 创建和取消需 `contract.read`、`contract.update`、`document.read`。列表、Job 和候选读取需 `contract.read`、`document.read`。写 DI Review 需 `contract.read`、`contract.review`、`document.read`、`document.review`。 |
| 读内容预览 | `contract.read` 与 `document.read` 联合允许。来源须是当前关联或已授权读取的合同历史中的同一修订。 |

激活受用例消费的 reserved 键，增加 `contract.sign`。`contract.archive` 保持 reserved。合同资料按 Confidential 处理。v1 在授权的合同上传入口创建受管文档，由 DM 在原有文档元数据本地事务内持久化合同 `ResourceRef`。历史普通文档必须经受管上传才能作为 v1 来源。既有文档列表、详情、上传和 DI Job 列表、详情、候选、审阅、取消均走同一受管权限路径，CLI/MCP 经同一公开应用入口执行。失败的受管上传幂等重放不应退回至普通上传查询。DM/DI 负责对应读模型的范围约束。

`/operations/overview` 的文档总数、近期 Job、状态计数、Finding 和审计摘要按调用者可见范围计算，在 limit、count 及分页前执行过滤。一般审计与治理的公开入口同样先满足原权限，且对含受管资源引用的输出执行 Contract/Document 范围检查。找不到可信受管范围时隐藏该项。普通历史文档未声明受管时沿用原授权协议；受管路由和存在关联的资源在无法判断状态时 fail-closed。受管资源旁路测试覆盖普通 API、列表/总览统计、审计引用、CLI/MCP、同租户错主体与错合同。相关协作作为跨上下文公开契约需要 [ADR-0030](../../adr/ADR-0030-contract-source-and-apply-authority.md)。

合同读模型把正式字段和出处拆开。Document 引用与修订标识只在满足该来源的 `document.read` 和受管范围时返回。Processing Job、候选、证据、审阅 ID 及相关出处只在同一 Document 来源可读且满足 DI 的相应只读授权时返回。任一来源不存在、访问被拒绝或无法安全确定时，合同列表、详情和版本读请求仍返回同样形状的正式合同结果，并完全省略对应可选出处字段。响应不添加隐藏计数、占位字段、授权错误或原因来区分这些情况。测试对比仅具 `contract.read` 的主体读取有隐藏出处及无出处的版本，且验证源端点仍按自身授权返回 403/404。

治理扫描的可选资源类型固定为 `processing_job`。按 Job 扫描时先解析并授权实际 Job 范围，历史扫描按旧适配器实际查询到的 Job 范围显示。返回租户范围扫描与审计链验证结果还要求调用者持有覆盖整个租户的 Contract 和 Document 读取权限。权限判定独立于租户里是否已存在受管合同文档。

已授权读取的受管 DI Job 增量返回 `contract_run`，包含 `run_no`、持久化 `review_decision`（可空）和本运行的 `apply_eligible`。页面通过 `GET /contracts/{id}/documents/{document_id}/revisions/{revision_id}/latest-run` 获取由 DI Owner 按运行序号选出的单条结果。此查询沿用来源预览授权，没有运行时返回 `data: null`，响应为 `no-store`。普通 Job 省略 `contract_run`。该投影只反映该运行的审阅资格，Apply 仍对最新运行、证据、资源授权与聚合版本执行正式重检。

## Application 与 HTTP v1

路径均在 `/api/v1`，REST 采用现有成功/错误封套和可信上下文。租户及操作者无法被请求体覆盖。

| 命令 / 查询 | 端点及成功语义 |
| --- | --- |
| `CreateContract` / `ListContracts` | `POST /contracts` 201，输入 title、可选金额/日期、组织 ID；`GET /contracts` 200，过滤 status、organization_unit_id，最大 page_size 100，按 created_at 和 contract_id 稳定降序。 |
| `GetContractDetail` / `ListContractVersions` | `GET /contracts/{id}` 200，返回权限可见字段、状态、当前聚合及内容版本；`GET /contracts/{id}/versions` 200，分页返回版本、记录时间、字段快照、出处与签署记录。 |
| `UploadContractDocument` / `LinkDocumentRevision` | `POST /contracts/{id}/documents/upload` 201，沿用 multipart 上传限制并由 DM 返回受管文档修订；`POST /contracts/{id}/document-link` 200，输入 document_id、revision_id、content_revision、expected_version。 |
| `ReadContractDocumentPreview` | `GET /contracts/{id}/documents/{document_id}/revisions/{revision_id}/preview` 200。DM 验证内容完整性并返回授权的有界 UTF-8 内容，`text/plain; charset=utf-8`，`Cache-Control: no-store`，`X-Content-Type-Options: nosniff`。文件中 HTML 只按文字展示。单次上限 256 KiB，超限 413。 |
| `UpdateContractDraftFields` | `PATCH /contracts/{id}/draft` 200，完整字段和 `expected_version`。 |
| `PrepareCandidateApply` / `PreviewCandidateApply` | `POST /contracts/{id}/candidate-applications` 201，`job_id`、`candidate_id`、`candidate_version`、`selected_fields`、`expected_version`；`GET /contracts/{id}/candidate-applications/{preparation_id}` 200，返回冻结的准备单预览。 |
| `ApplyCandidate` | `POST /contracts/{id}/candidate-applications/{preparation_id}/confirm` 200，确认体见下文，返回 `{ contract_id, aggregate_version, version_no, applied_fields }`。 |
| `PrepareContractSignature` / `PreviewContractSignature` | `POST /contracts/{id}/signatures` 201，`version_no`、`expected_version`；`GET /contracts/{id}/signatures/{preparation_id}` 200，返回冻结的准备单预览。 |
| `RecordContractVersionSigned` | `POST /contracts/{id}/signatures/{preparation_id}/confirm` 200，确认体见下文，返回 `{ contract_id, aggregate_version, version_no, signed_at, signed_by }`。 |

现有 DM/DI 路径包括 `POST /documents/{document_id}/processing-jobs`、`GET /processing-jobs/{job_id}`、`GET .../candidate`、`POST .../review`、`POST .../cancel`。创建、审阅和取消保留各自已发布写入形状，增加受管授权检查。Read DTO 与 Owner 私有数据结构独立。cursor 封套绑定 tenant、过滤器、排序键、版本并经服务器校验。

- Prepare 201 响应为 `{ preparation_id, expires_at }`。Preview 200 为 `{ preparation_id, action, contract_id, version_no, expected_version, risk, impact, expires_at, preview_digest, confirmation_nonce }`。`action` 为 `apply` 或 `sign`，`risk` 恒为 `high`。`impact` 的 Apply 形状为 `{ kind: "apply", candidate_id, candidate_version, review_id, changes }`，`changes` 是按字段键排序的 `{ field, from, to, evidence: { revision_id, line_start, line_end } }` 数组。`from` / `to` 使用该字段正式类型或 `null`。Sign 形状为 `{ kind: "sign", revision_id, from: "draft", to: "signed" }`。
- Confirm JSON 精确为 `{ expected_version, preview_digest, confirmation_nonce }`。`preview_digest` 是小写十六进制 SHA-256，`confirmation_nonce` 是 32 字节 CSPRNG 值的无填充 base64url。摘要域为 `contract_action_preview.v1`，哈希输入是由域、动作、准备 ID、租户、主体、合同 ID、`version_no`、`expected_version`、风险、预计影响、来源摘要、UTC 到期时间、nonce 摘要（原始 32 字节的 SHA-256）、原始 request_id、trace_id 构成的紧凑 UTF-8 JSON 数组。`impact` 使用上面固定键顺序和已规范化字段。来源摘要为 `contract_action_source.v1`、`document_id`、`revision_id`、`content_revision`、Document SHA-256 和 DI 项的紧凑 UTF-8 JSON 数组 SHA-256。Apply 的 DI 项为 `[job_id, run_no, candidate_id, candidate_version, review_id]`。Sign 从所选 Contract 快照读取已封存的 Document 引用，与当前 DM 状态核验后计算摘要，DI 项恒为 `null`。服务端从持久化记录和新 Owner 读结果自行计算，并恒定时间校验 nonce 与摘要。客户端只回送 Preview 返回值。错误摘要或 nonce 返回 `CONFIRMATION_MISMATCH`，未消耗记录。准备 ID 与主体不匹配返回 404。
- 新合同 API 的所有 POST/PATCH 均要求 `Idempotency-Key`，以 tenant、principal、命令、key 唯一。请求指纹绑定租户、主体、用例名、合同/文档/准备等路径 ID 及规范化请求体，multipart 将内容 SHA-256、文件名和 MIME 加入指纹。相同 key 与指纹在授权重检后返回原状态及结果，保留 24 小时。正式 Apply 永久防重复键为 tenant、contract、candidate、candidate_version；换 key 重复应用返回冲突。已使用的 Sign 准备单换 key 重放也返回冲突。Prepare 过期后必须使用新 key 创建。
- 合同聚合写入与 Apply/Sign 两个 Prepare 使用正整数 `expected_version`，由已有源快照检查，确认时重新 CAS。`CreateContract` 创建版本 1。`UploadContractDocument` 仅写 DM，检查目标可授权的 Draft 状态，无 `expected_version`；并发签署后即使已上传文件也不能再关联或影响已签版本。原 DM/DI 路径继续使用各自已发布的并发契约。命中已有幂等结果时重检当前权限与来源可读范围，重放不会再次执行原命令，即便准备单过期。撤权、主体变化或来源访问失效时不能通过重放获得结果。
- 401 未认证，403 当前主体缺公开操作权限，404 无权知道或不存在的资源。409 `CONTRACT_VERSION_CONFLICT`、`CANDIDATE_STALE`、`CONTENT_REVISION_MISMATCH`、`SIGNED_VERSION_IMMUTABLE`、`APPLY_ALREADY_COMMITTED`、`CONFIRMATION_EXPIRED`、`CONFIRMATION_CONSUMED`、`CONFIRMATION_MISMATCH`、`AUTHORITY_STATE_CHANGED`、`IDEMPOTENCY_KEY_REUSE`。422 `EVIDENCE_MISSING`、`CONTRACT_VALIDATION_FAILED`。413 `PREVIEW_TOO_LARGE`。依赖不可用返回 503 `CONTRACT_DEPENDENCY_UNAVAILABLE`。请求及追踪 ID 按全局标准。
- OpenAPI 与事件 schema 随 S3/S4 可调用契约提交，兼容门禁锁定已发布 v1 形状。S5 按已发布契约增补强类型客户端、使用 Astryx。保持现有请求头、载荷语义、主题状态、CSS 层级和确认绑定。实际 Apply、权限控制的内容预览、DI Review 完成后实现写入 UI。

### Contract 事件 v1

每个事件使用标准 envelope，`schema_version = 1`，`producer = "contract"`，`subject_ref` 为目标 Contract ResourceRef，`occurred_at` 为 RFC 3339，标识为 UUID 及正整数版本。公共 payload 必填字段为 `contract_id: UUID`、`aggregate_version: i64`、`version_no: i64`。表内字段均为该公共 payload 的新增必填字段。`changed_fields` 是按键排序的正式字段枚举数组，成员仅为 `title`、`amount`、`effective_on`、`expires_on`。`source_kind` 为 `initial`、`manual` 或 `candidate`。

| 命令 | 事件和基数 | 额外 payload |
| --- | --- | --- |
| 创建 | `contract.created.v1` × 1 | `organization_unit_id: UUID` |
| 创建 | `contract.version_created.v1` × 1 | `source_kind: "initial"` |
| 关联 | `contract.document_revision_linked.v1` × 1 | `document_id: UUID`, `revision_id: UUID`, `content_revision: i64` |
| 手工更新 | `contract.version_created.v1` × 1 | `source_kind: "manual"` |
| 应用 | `contract.version_created.v1` × 1 | `source_kind: "candidate"` |
| 应用 | `contract.fields_applied.v1` × 1 | `candidate_id: UUID`, `candidate_version: i64`, `review_id: UUID`, `revision_id: UUID`, `changed_fields: string[]` |
| 签署 | `contract.version_signed.v1` × 1 | `document_id: UUID`, `revision_id: UUID`, `signed_at: RFC 3339` |

受管上传由 Document Owner 发布 `document.contract-source.created.v1`，payload 为 `document_id`、`contract_id` 与 `revision_id`。普通文档沿用 `document.created` v1 契约。准备、预览、拒绝及幂等重放不新发 Contract 事件。每个已提交命令在本地事务生成冻结的一组 event_id。Outbox 允许至少一次投递，重投同 event_id 不造成重复效果。事件按 Confidential 受控访问，仅携带上述引用。审计记录关联原始与执行 request/trace、版本、候选/审阅/修订标识和稳定拒绝码，字段值、正文、nonce、摘要凭据及存储位置不进入审计和事件。拒绝不得伪装为正式业务事件。机器可读定义见 [OpenAPI 的 ContractEventV1 和 ManagedDocumentCreatedV1 schema](../../../openapi.json)。

合同事件的 Worker 接线、JetStream 主题、确认和回滚见 [ADR-0031](../../adr/ADR-0031-contract-outbox-jetstream.md)。

## 验收与回滚

- S2 用纯 Domain 以及 Application Fake Port 证明状态、签署、重复及候选检查语义。S3 执行 PostgreSQL 真库契约（CAS、审计/Outbox 同事务、并发幂等）与 SQLite 单进程行为一致性。PostgreSQL 延用部署共享 `migrations/` 运行目录，只增同目录的新 owner 迁移。SQLite 按 Context 保留各自适配器的本地目录与单进程写入边界。保持既有迁移字节、校验清单历史项和历史数据可读。
- S4 使用[固定合成样本](contract-v1-fixtures/README.md)，覆盖纯文本、Markdown、JSON 各一个成功字段应用样本和一个缺失或冲突负例。清单绑定 SHA-256、字段预期和证据行。故障测试含旧合同版本、同修订旧 Job、旧来源修订、撤权、授权到期、错合同、错主体、任一来源变更、伪造预览确认、已签保护、拒绝 purge 与幂等重放。S6 在真正的 API、数据库、对象存储和两个 Worker 上复验，额外执行授权外部 Provider 小样本。单独记录 fixture 与真实 Provider 结果。未配置授权 Provider 时该项 BLOCKED。
- 性能样本为两个租户各 1,000 合同，50 并发，预热后每个端点至少 200 个请求，记录 Runner/数据库配置和原始计时。List p95 ≤ 300 ms、Detail ≤ 200 ms、Apply（不含抽取时间）≤ 500 ms。DI 停止时列表/详情/历史版本仍可读。RPO 为进程故障后已提交合同零丢失。RTO 为故障注入后服务重启 60 秒内可读取已提交数据，Outbox 在 Worker 恢复后 120 秒内可被观察。并发/崩溃与租户隔离门禁详见计划 §8–12。
- 撤回路由发布或功能开关时保存合同版本、审阅和审计数据。仍受保护的文档继续执行访问约束。不会以回滚放宽历史文件访问。PR #19 的前端验证范围由 S5 接管，Web Office 编辑另行立项。
