# 平台基础设施能力清单与完成情况

> 工程盘点 · 2026-12-21 · 适用范围为当前模块化单体及其 Worker、控制台和发布工具。

## 结论

共识别 **68 项**目标能力，**29 项已实现、16 项部分实现、23 项未实现**。当前已有租户隔离、身份授权、受管文档、持久化处理、审计和修复等可复用能力。合同流程已经消费这些能力。最集中的缺口是套餐权益与计量，另有跨进程主体契约、独立模块发布和 Agent 运行时三处重要缺口。

建议先用合同业务验证同一主体在 API、后台执行和审计中的传递，再交付第一个权益校验与用量记录用例。独立发布先以一个模块验证安装、升级和恢复。生产迁移、外部模型准确率、客户试用及正式发布均需另外验收。

## 统计口径

- 按[平台架构第 4 节](../architecture/SAAS_PLATFORM_ARCHITECTURE.md)的十个能力域拆分，每行按一个可验证的职责计一次。接入外部身份提供方、模块安装计划编译等有独立的验收范围。登录凭据托管等供应商内部能力不计入。合同、客户、财务等业务模块不单独计数。
- **已实现**表示该行限定范围内已有可调用实现及相应测试或运行路径。**部分实现**表示只有特定用例、部分环节或缺关键验收。**未实现**表示当前仓库只找到设计、骨架或未找到可执行路径。未实现项的链接指向目标定义或骨架。
- 各行等权仅便于计数。合计不能推算剩余工期、上线准备度或生产可用率。实施状态与[独立发布等级](../standards/SAAS_MODULE_STANDARD.md)分开判断。

## 分域汇总

| 能力域 | 项数 | 已实现 | 部分实现 | 未实现 |
|---|---:|---:|---:|---:|
| 租户与组织 | 6 | 3 | 1 | 2 |
| 身份与授权 | 7 | 5 | 1 | 1 |
| 商业化与权益 | 5 | 0 | 0 | 5 |
| 安全与凭据 | 6 | 3 | 2 | 1 |
| 执行与自动化 | 7 | 3 | 1 | 3 |
| 数据与资源 | 8 | 4 | 2 | 2 |
| 集成与通信 | 6 | 2 | 2 | 2 |
| 可观测性与治理 | 7 | 5 | 2 | 0 |
| 运维与交付 | 9 | 4 | 3 | 2 |
| AI 与 Agent | 7 | 0 | 2 | 5 |
| **合计** | **68** | **29** | **16** | **23** |

## 验收边界

1. [模块标准第 18 节](../standards/SAAS_MODULE_STANDARD.md)列出 9 个 R1 模块，分别为 identity、organization、policy、document、document-processing、audit、object-storage、messaging 和 observability。当前未核到符合 R2 完整要求的独立发布模块。应用镜像与模块级独立制品分别验收。
2. [合同切片](2026-12-08-PLAN-0017-S6-ACCEPTANCE.md)是已交付的业务使用例。上传、抽取、人工审阅、正式应用和登记既成签署各有独立权限和状态。上传格式的范围大于可抽取格式，登记既成签署不提供电子验签。
3. [主干收尾记录](2026-12-21-MAINLINE-CLOSURE.md)说明本次分支取舍、风险、验证和回滚。未启动旧系统生产迁移、通用工作流或 AI 工作区建设。

## 逐项清单

### 01　租户与组织 · Tenancy & Organization

| 编号 | 功能 | 状态 | 已覆盖范围与缺口 | 依据 |
|---|---|---|---|---|
| 01.01 | 租户上下文与隔离 | 已实现 | 请求、仓储和审计以租户限定资源，合同与文档有跨租户拒绝回归。 | [`shared-kernel / tenant.rs`](../../crates/shared-kernel/src/tenant.rs)、[`business-api / iam_adversarial_sqlite.rs`](../../apps/business-api/tests/iam_adversarial_sqlite.rs) |
| 01.02 | 租户开通、停用和退出 | 未实现 | 缺租户生命周期所有者、开通补偿及退出后的数据处置流程。成员停用只影响个人。 | [`SAAS_PLATFORM_ARCHITECTURE.md`](../../docs/architecture/SAAS_PLATFORM_ARCHITECTURE.md) |
| 01.03 | 平台用户与租户成员关系 | 已实现 | 可管理平台用户、建立成员关系、暂停与恢复成员资格。 | [`identity / membership.rs`](../../crates/identity/src/domain/membership.rs)、[`business-api / iam_admin_api.rs`](../../apps/business-api/tests/iam_admin_api.rs) |
| 01.04 | 组织树与组织成员 | 已实现 | 支持组织单元、层级移动、成员增删及树结构校验。 | [`organization / unit.rs`](../../crates/organization/src/domain/unit.rs)、[`business-api / iam_admin_api.rs`](../../apps/business-api/tests/iam_admin_api.rs) |
| 01.05 | 资源归属与组织范围 | 部分实现 | 权限范围和合同资源已关联组织，跨领域统一的资源归属及批量移交仍缺。 | [`policy / scope.rs`](../../crates/policy/src/domain/scope.rs)、[`business-api / contract_authority.rs`](../../apps/business-api/src/contract_authority.rs) |
| 01.06 | 租户设置与默认值 | 未实现 | 进程配置已有加载器，缺可按租户治理的设置、继承与变更历史。 | [`runtime-config / loader.rs`](../../crates/runtime-config/src/loader.rs)、[`SAAS_PLATFORM_ARCHITECTURE.md`](../../docs/architecture/SAAS_PLATFORM_ARCHITECTURE.md) |

### 02　身份与授权 · Identity & Authorization

| 编号 | 功能 | 状态 | 已覆盖范围与缺口 | 依据 |
|---|---|---|---|---|
| 02.01 | 外部身份认证 | 已实现 | API 作为 OIDC 验证方校验令牌。密码、MFA、会话由外部身份提供方负责。 | [`business-api / oidc.rs`](../../apps/business-api/src/oidc.rs)、[`business-api / oidc_auth.rs`](../../apps/business-api/tests/oidc_auth.rs) |
| 02.02 | 外部身份映射 | 已实现 | 以签发者和主体关联平台用户，结合租户成员资格建立调用上下文。 | [`identity / external_identity.rs`](../../crates/identity/src/domain/external_identity.rs)、[`business-api / platform_authorization.rs`](../../apps/business-api/src/platform_authorization.rs) |
| 02.03 | 跨进程主体契约 | 部分实现 | 请求内有 TenantContext 和鉴权入口，缺贯穿 API、Worker、CLI 与 Agent 的版本化 PrincipalContext。 | [`shared-kernel / tenant.rs`](../../crates/shared-kernel/src/tenant.rs)、[`business-api / platform_authorization.rs`](../../apps/business-api/src/platform_authorization.rs) |
| 02.04 | 权限目录、角色与角色绑定 | 已实现 | 有权限目录、角色授权、绑定与撤销、管理 API 和双库适配。 | [`policy / catalog.rs`](../../crates/policy/src/catalog.rs)、[`business-api / iam_admin_api.rs`](../../apps/business-api/tests/iam_admin_api.rs) |
| 02.05 | 资源授权、解释与拒绝 | 已实现 | 策略层按资源范围计算决策，管理端可解释。敏感读写仍需业务入口校验。 | [`policy / decision.rs`](../../crates/policy/src/domain/decision.rs)、[`business-api / iam_adversarial_sqlite.rs`](../../apps/business-api/tests/iam_adversarial_sqlite.rs) |
| 02.06 | 业务状态与撤权复核 | 已实现 | 合同确认时复核主体、权限、业务版本和预览摘要，覆盖跨人确认与撤权。 | [`business-api / contract_policy.rs`](../../apps/business-api/src/contract_policy.rs)、[`business-api / contract_http.rs`](../../apps/business-api/tests/contract_http.rs) |
| 02.07 | 外部目录自动供应 | 未实现 | 无 SCIM 同步或统一的即时开通流程。当前由管理员维护成员。 | [`SAAS_PLATFORM_ARCHITECTURE.md`](../../docs/architecture/SAAS_PLATFORM_ARCHITECTURE.md)、[`business-api / iam_admin_api.rs`](../../apps/business-api/tests/iam_admin_api.rs) |

### 03　商业化与权益 · Commercial & Entitlement

| 编号 | 功能 | 状态 | 已覆盖范围与缺口 | 依据 |
|---|---|---|---|---|
| 03.01 | 产品、套餐与功能目录 | 未实现 | 没有产品、套餐、功能及其版本的权威模型。 | [`SAAS_PLATFORM_ARCHITECTURE.md`](../../docs/architecture/SAAS_PLATFORM_ARCHITECTURE.md) |
| 03.02 | 订阅与租户权益校验 | 未实现 | 缺订阅引用、有效期、套餐变更及权益查询。现有角色权限只回答操作授权。 | [`SAAS_PLATFORM_ARCHITECTURE.md`](../../docs/architecture/SAAS_PLATFORM_ARCHITECTURE.md) |
| 03.03 | 配额、预算与余额 | 未实现 | 缺额度预占、扣减、释放与对账。请求大小上限和任务重试次数属于运行限制。 | [`SAAS_PLATFORM_ARCHITECTURE.md`](../../docs/architecture/SAAS_PLATFORM_ARCHITECTURE.md) |
| 03.04 | 用量事件与成本归集 | 未实现 | 缺版本化 UsageEvent、幂等计量及租户、用户和服务账号成本分摊。 | [`SAAS_PLATFORM_ARCHITECTURE.md`](../../docs/architecture/SAAS_PLATFORM_ARCHITECTURE.md) |
| 03.05 | 计费与账单对接 | 未实现 | 缺外部计费适配、账单引用和对账，财务业务骨架不承担平台计费。 | [`SAAS_PLATFORM_ARCHITECTURE.md`](../../docs/architecture/SAAS_PLATFORM_ARCHITECTURE.md)、[`finance`](../../crates/finance/src/lib.rs) |

### 04　安全与凭据 · Security & Credentials

| 编号 | 功能 | 状态 | 已覆盖范围与缺口 | 依据 |
|---|---|---|---|---|
| 04.01 | 配置与敏感值脱敏 | 已实现 | 配置包含受保护的凭据和连接地址，AI 配置调试输出隐藏提供方地址与凭据。 | [`runtime-config / secret_url.rs`](../../crates/runtime-config/tests/secret_url.rs)、[`ai-worker / config.rs`](../../apps/ai-worker/src/config.rs) |
| 04.02 | 生产启动校验与默认拒绝 | 已实现 | 校验生产身份、数据库、对象存储等配置，隔离开发模式和测试开关。 | [`business-api / config.rs`](../../apps/business-api/src/config.rs)、[`business-api / security.rs`](../../apps/business-api/tests/security.rs) |
| 04.03 | 统一密钥引用与绑定 | 部分实现 | 已有秘密值和 URL 封装，缺供应商无关的解析端口、租户绑定和访问审计。 | [`runtime-config / secret.rs`](../../crates/runtime-config/src/secret.rs)、[`SAAS_PLATFORM_ARCHITECTURE.md`](../../docs/architecture/SAAS_PLATFORM_ARCHITECTURE.md) |
| 04.04 | 工作负载身份、轮换与吊销 | 未实现 | 缺服务身份签发、短期凭据、轮换元数据与紧急吊销流程。 | [`SAAS_PLATFORM_ARCHITECTURE.md`](../../docs/architecture/SAAS_PLATFORM_ARCHITECTURE.md)、[`SECURITY_ARCHITECTURE.md`](../../docs/architecture/SECURITY_ARCHITECTURE.md) |
| 04.05 | 高风险操作二次确认 | 部分实现 | 合同应用、签署有预览与确认，修复有受控执行。尚未覆盖所有模块的高风险动作。 | [`business-api / contract_http.rs`](../../apps/business-api/tests/contract_http.rs)、[`data-repair`](../../crates/data-repair/src/lib.rs) |
| 04.06 | 公开响应与日志边界 | 已实现 | 文档和任务使用受限响应，对象上传日志有敏感字段回归。 | [`business-api / public_dto.rs`](../../apps/business-api/src/routes/public_dto.rs)、[`object-storage / s3_logging.rs`](../../crates/object-storage/tests/s3_logging.rs) |

### 05　执行与自动化 · Execution & Automation

| 编号 | 功能 | 状态 | 已覆盖范围与缺口 | 依据 |
|---|---|---|---|---|
| 05.01 | 持久化文档处理 | 已实现 | 固定步骤流水线、任务和检查点持久化。候选需人工审阅，正式写入由业务模块决定。 | [`document-processing / job.rs`](../../crates/document-processing/src/domain/job.rs)、[`document-processing-sqlite / revision1.rs`](../../crates/document-processing-sqlite/tests/revision1.rs) |
| 05.02 | 领取、心跳与过期隔离 | 已实现 | PostgreSQL 支持多 Worker 领取和租约版本校验，SQLite 仅用于本机单进程。 | [`document-processing-postgres / contracts.rs`](../../crates/document-processing-postgres/tests/contracts.rs)、[`document-processing-sqlite / revision1.rs`](../../crates/document-processing-sqlite/tests/revision1.rs) |
| 05.03 | 取消、重试与崩溃恢复 | 已实现 | 区分请求与取消终态，过期回收、重试和旧租约拒绝有回归。 | [`document-processing-postgres / contracts.rs`](../../crates/document-processing-postgres/tests/contracts.rs)、[`test-postgres-minio-multiprocess.sh`](../../scripts/test-postgres-minio-multiprocess.sh) |
| 05.04 | 独立 AI 任务与结果修复 | 部分实现 | 有独立任务、检查点和本地候选修复。外部已受理但未返回时缺上游回执核销。 | [`document-processing-postgres / ai_task_identity.rs`](../../crates/document-processing-postgres/tests/ai_task_identity.rs)、[`governance-worker / postgres_ai_completion_repair.rs`](../../apps/governance-worker/tests/postgres_ai_completion_repair.rs) |
| 05.05 | 通用后台任务、定时与批处理 | 未实现 | 现有 Worker 只处理所属业务，缺面向多模块的通用任务与调度接口。 | [`SAAS_PLATFORM_ARCHITECTURE.md`](../../docs/architecture/SAAS_PLATFORM_ARCHITECTURE.md)、[`business-worker`](../../apps/business-worker/src/main.rs) |
| 05.06 | 审批等待与恢复 | 未实现 | 尚无跨业务审批实例、超时、转交和恢复。固定候选审阅只支持该用例。 | [`approval`](../../crates/approval/src/lib.rs)、[`workflow`](../../crates/workflow/src/lib.rs) |
| 05.07 | 隔离执行与沙箱 | 未实现 | 共享执行服务仍是提案，缺可部署的隔离执行适配和验收。 | [`PLAN-0015-execution-sandbox-service-boundary.md`](../../docs/plans/current/PLAN-0015-execution-sandbox-service-boundary.md) |

### 06　数据与资源 · Data & Resource Plane

| 编号 | 功能 | 状态 | 已覆盖范围与缺口 | 依据 |
|---|---|---|---|---|
| 06.01 | 文档元数据、修订与来源 | 已实现 | 文档所有者管理元数据、内容修订和链接，合同只引用获准的修订。 | [`document / revision.rs`](../../crates/document/src/domain/revision.rs)、[`business-api / contract_processing.rs`](../../apps/business-api/tests/contract_processing.rs) |
| 06.02 | 对象存储与完整性 | 已实现 | 本地和 S3 兼容适配器具备受控对象键、流式读写、校验和与上传恢复。 | [`object-storage / client.rs`](../../crates/object-storage/src/client.rs)、[`object-storage / minio_contract.rs`](../../crates/object-storage/tests/minio_contract.rs) |
| 06.03 | 资源引用、产物与血缘 | 部分实现 | 文档关联、文本产物、字段证据和合同快照可追溯。缺跨模块统一的资源与知识血缘查询。 | [`document-processing / artifact.rs`](../../crates/document-processing/src/domain/artifact.rs)、[`document / link.rs`](../../crates/document/src/domain/link.rs) |
| 06.04 | 预览、抽取与人工复核 | 部分实现 | 合同现有流程针对 TXT、Markdown、JSON。PDF、Office 与扫描件缺同等的抽取和证据定位验收。 | [`document-processing / contract_profile.rs`](../../crates/document-processing/src/domain/contract_profile.rs)、[`document-processing / contract_profile.rs`](../../crates/document-processing/tests/contract_profile.rs) |
| 06.05 | 数据库适配与一致性 | 已实现 | 双库适配共享行为契约，使用乐观版本、幂等键及本地事务。生产多 Worker 使用 PostgreSQL。 | [`document-persistence-contracts`](../../crates/document-persistence-contracts/src/lib.rs)、[`migration / migration_test.rs`](../../apps/migration/tests/migration_test.rs) |
| 06.06 | 语义契约与编译 | 已实现 | 交付声明校验、跨模块依赖检查、稳定排序和摘要。范围限于编译器。 | [`semantic-contract / compiler.rs`](../../crates/semantic-contract/src/compiler.rs)、[`business-module-contracts / typed_contributions.rs`](../../crates/business-module-contracts/tests/typed_contributions.rs) |
| 06.07 | 搜索、向量索引与知识检索 | 未实现 | 没有可重建的全文或向量检索服务、授权检索与引用回链。 | [`DATA_GOVERNANCE_ANALYTICS_AND_VISUALIZATION_ARCHITECTURE.md`](../../docs/architecture/DATA_GOVERNANCE_ANALYTICS_AND_VISUALIZATION_ARCHITECTURE.md)、[`ENTERPRISE_AI_WORKSPACE_ARCHITECTURE.md`](../../docs/architecture/ENTERPRISE_AI_WORKSPACE_ARCHITECTURE.md) |
| 06.08 | 分析投影与指标服务 | 未实现 | 缺正式指标执行服务、分析查询、投影重建和业务报表。运行概览使用单独的运维查询。 | [`DATA_GOVERNANCE_ANALYTICS_AND_VISUALIZATION_ARCHITECTURE.md`](../../docs/architecture/DATA_GOVERNANCE_ANALYTICS_AND_VISUALIZATION_ARCHITECTURE.md)、[`business-api / operations.rs`](../../apps/business-api/src/routes/operations.rs) |

### 07　集成与通信 · Integration & Communication

| 编号 | 功能 | 状态 | 已覆盖范围与缺口 | 依据 |
|---|---|---|---|---|
| 07.01 | 版本化 API 与调用端 | 已实现 | 有 REST v1、公开 DTO、OpenAPI 门禁、Rust 客户端和 CLI。按已发布资源范围计算。 | [`openapi.json`](../../openapi.json)、[`check-openapi.ps1`](../../scripts/check-openapi.ps1) |
| 07.02 | 事务发件箱与收件箱 | 已实现 | 支持持久化事件、领取重试、幂等消费和重复恢复。 | [`messaging / outbox_reliability.rs`](../../crates/messaging/tests/outbox_reliability.rs)、[`messaging / inbox_idempotency.rs`](../../crates/messaging/tests/inbox_idempotency.rs) |
| 07.03 | 可靠消息投递 | 部分实现 | 合同事件已有 JetStream 确认和重启恢复，尚未推广到所有业务事件与消费端。 | [`business-worker / contract_outbox.rs`](../../apps/business-worker/src/contract_outbox.rs)、[`business-worker / contract_outbox.rs`](../../apps/business-worker/tests/contract_outbox.rs) |
| 07.04 | 外部系统适配与数据同步 | 部分实现 | 旧合同有只读演练和边界定义。缺正式接入适配、同步游标、对账与切换验收。 | [`legacy-migration-rehearsal`](../../crates/legacy-migration-rehearsal/src/lib.rs)、[`C-LEGACY-MIGRATION-REHEARSAL-VERIFICATION-REPORT.md`](../../docs/reports/C-LEGACY-MIGRATION-REHEARSAL-VERIFICATION-REPORT.md) |
| 07.05 | Webhook 订阅与交付 | 未实现 | 缺租户订阅、投递意图、签名、重放保护与重试记录。 | [`SAAS_PLATFORM_ARCHITECTURE.md`](../../docs/architecture/SAAS_PLATFORM_ARCHITECTURE.md)、[`notification`](../../crates/notification/src/lib.rs) |
| 07.06 | 通知服务 | 未实现 | 缺通知意图、模板、偏好、邮件及站内信适配器。 | [`notification`](../../crates/notification/src/lib.rs) |

### 08　可观测性与治理 · Observability & Governance

| 编号 | 功能 | 状态 | 已覆盖范围与缺口 | 依据 |
|---|---|---|---|---|
| 08.01 | 不可变审计、查询与验链 | 已实现 | 审计按租户顺序追加，保留历史编码，支持按主体类型和资源查询、核验链。 | [`audit`](../../crates/audit/src/lib.rs)、[`audit-postgres / timestamp_round_trip.rs`](../../crates/audit-postgres/tests/timestamp_round_trip.rs) |
| 08.02 | 主体归属与权限变更审计 | 已实现 | 人工审阅使用实际用户，Worker 和系统行为单独归属，身份及授权管理有审计回归。 | [`document-processing-contracts`](../../crates/document-processing-contracts/src/lib.rs)、[`business-api / iam_admin_api.rs`](../../apps/business-api/tests/iam_admin_api.rs) |
| 08.03 | 结构化日志、指标与追踪 | 已实现 | 有结构化日志、指标采集、追踪配置与脱敏约束。 | [`observability`](../../crates/observability/src/lib.rs)、[`observability / metrics.rs`](../../crates/observability/src/metrics.rs) |
| 08.04 | 运营概览与告警 | 部分实现 | 有运行概览、Prometheus 配置和 Grafana 面板。生产告警路由、值班演练及 SLO 仍需验证。 | [`business-api / operations.rs`](../../apps/business-api/src/routes/operations.rs)、[`grafana-dashboard.json`](../../deploy/observability/grafana-dashboard.json) |
| 08.05 | 数据一致性扫描 | 已实现 | 已提供扫描范围、发现记录、状态流转及治理 Worker。规则覆盖现有资源。 | [`data-integrity`](../../crates/data-integrity/src/lib.rs)、[`governance-worker / postgres_governance.rs`](../../apps/governance-worker/tests/postgres_governance.rs) |
| 08.06 | 受控修复与执行台账 | 已实现 | 支持预检、审批约束、围栏执行和结果核验。修复经数据所有者执行。 | [`runtime-governance / processing_repairs.rs`](../../crates/runtime-governance/src/processing_repairs.rs)、[`governance-worker / repair_worker.rs`](../../apps/governance-worker/tests/repair_worker.rs) |
| 08.07 | 数据分类、留存与合规导出 | 部分实现 | 已有分类契约、审计留存设计和响应脱敏。缺统一留存执行、法律保留和合规导出验证。 | [`AUDIT_RETENTION_AND_TAMPER_EVIDENCE.md`](../../docs/architecture/AUDIT_RETENTION_AND_TAMPER_EVIDENCE.md)、[`business-module-contracts`](../../crates/business-module-contracts/src/lib.rs) |

### 09　运维与交付 · Operations & Delivery

| 编号 | 功能 | 状态 | 已覆盖范围与缺口 | 依据 |
|---|---|---|---|---|
| 09.01 | 平台与租户管理台 | 部分实现 | 控制台可管理成员、组织、权限、文档与治理。缺跨租户开通、套餐与配额运营。 | [`business-console`](../../apps/business-console/src)、[`business-console / iam-writes.spec.ts`](../../apps/business-console/e2e/iam-writes.spec.ts) |
| 09.02 | 配置加载、健康与就绪 | 已实现 | 配置加载与生产校验、存活和依赖就绪探测已接入服务。 | [`runtime-config / loader.rs`](../../crates/runtime-config/src/loader.rs)、[`business-api / health.rs`](../../apps/business-api/src/routes/health.rs) |
| 09.03 | 模块清单、依赖与安装计划 | 已实现 | 支持模块贡献、版本与依赖校验、编译和安装计划预演。 | [`business-application-compiler / planning.rs`](../../crates/business-application-compiler/tests/planning.rs)、[`business-module-contracts / stable_identity.rs`](../../crates/business-module-contracts/tests/stable_identity.rs) |
| 09.04 | 模块运行时注册与生命周期 | 未实现 | 缺运行时安装、启停、卸载、数据保留与清理执行器。 | [`SAAS_MODULE_STANDARD.md`](../../docs/standards/SAAS_MODULE_STANDARD.md) |
| 09.05 | 独立模块发布与兼容性 | 部分实现 | 模块边界与契约已有。缺独立制品、版本目录、迁移命名空间与安装升级恢复实证。 | [`SAAS_MODULE_STANDARD.md`](../../docs/standards/SAAS_MODULE_STANDARD.md)、[`PLAN-0014-reference-conformance-and-r2-module-readiness.md`](../../docs/plans/current/PLAN-0014-reference-conformance-and-r2-module-readiness.md) |
| 09.06 | 数据库迁移与升级 | 已实现 | 有版本化目录、迁移工具和双库回归，范围是当前应用整体部署。 | [`runtime-migration`](../../crates/runtime-migration/src/lib.rs)、[`migration / migration_test.rs`](../../apps/migration/tests/migration_test.rs) |
| 09.07 | 构建、质量门禁与镜像 | 已实现 | 有工作区、前端、架构、依赖审计、镜像构建与扫描作业。 | [`ci.yml`](../../.github/workflows/ci.yml)、[`check-architecture.ps1`](../../scripts/check-architecture.ps1) |
| 09.08 | 部署、备份与恢复 | 部分实现 | 有容器构建、部署说明和隔离备份恢复演练。目标环境部署、回退及恢复时间仍需实测。 | [`drill-backup-restore.sh`](../../deploy/operations/drill-backup-restore.sh)、[`RUNBOOK.md`](../../docs/operations/RUNBOOK.md) |
| 09.09 | 特性开关与灰度发布 | 未实现 | 缺统一开关所有者、按租户灰度、变更审计与回退控制。 | [`SAAS_PLATFORM_ARCHITECTURE.md`](../../docs/architecture/SAAS_PLATFORM_ARCHITECTURE.md) |

### 10　AI 与 Agent · AI & Agent Platform

| 编号 | 功能 | 状态 | 已覆盖范围与缺口 | 依据 |
|---|---|---|---|---|
| 10.01 | AI 提供方与模型策略 | 部分实现 | 文档 Worker 已接模型提供方，校验响应完整性并处理超时。缺通用模型网关、策略与预算路由。 | [`ai-worker / extractor.rs`](../../apps/ai-worker/src/extractor.rs)、[`ai-worker / wire_recovery.rs`](../../apps/ai-worker/src/extractor/wire_recovery.rs) |
| 10.02 | 只读工具与 MCP 目录 | 部分实现 | 已有受限只读 MCP 适配器，缺通用注册、版本发现和合同工具面。 | [`agent-adapter`](../../apps/agent-adapter/src/main.rs)、[`PLAN-0006-enterprise-ai-workspace-foundation.md`](../../docs/plans/current/PLAN-0006-enterprise-ai-workspace-foundation.md) |
| 10.03 | Agent 注册与运行时绑定 | 未实现 | 缺 Agent 定义、版本和外部运行时绑定，当前相关 crate 是骨架。 | [`agent-integration`](../../crates/agent-integration/src/lib.rs)、[`ai-application`](../../crates/ai-application/src/lib.rs) |
| 10.04 | Agent 运行与工作区 | 未实现 | 缺持久化 Agent Run、工作区上下文、技能和产物生命周期。 | [`PLAN-0006-enterprise-ai-workspace-foundation.md`](../../docs/plans/current/PLAN-0006-enterprise-ai-workspace-foundation.md)、[`ENTERPRISE_AI_WORKSPACE_ARCHITECTURE.md`](../../docs/architecture/ENTERPRISE_AI_WORKSPACE_ARCHITECTURE.md) |
| 10.05 | 能力授予与工具审批 | 未实现 | 缺 Agent 权限委托、受控工具审批及副作用恢复。合同人工确认仅在合同用例内。 | [`ENTERPRISE_AI_WORKSPACE_ARCHITECTURE.md`](../../docs/architecture/ENTERPRISE_AI_WORKSPACE_ARCHITECTURE.md)、[`agent-integration`](../../crates/agent-integration/src/lib.rs) |
| 10.06 | 知识绑定与授权检索 | 未实现 | 缺按工作区和主体授权的知识绑定、检索及证据引用控制。 | [`ENTERPRISE_AI_WORKSPACE_ARCHITECTURE.md`](../../docs/architecture/ENTERPRISE_AI_WORKSPACE_ARCHITECTURE.md) |
| 10.07 | Agent 用量、追踪与评测 | 未实现 | 缺 Agent 运行级用量、调用链、质量评测和回归集。 | [`ENTERPRISE_AI_WORKSPACE_ARCHITECTURE.md`](../../docs/architecture/ENTERPRISE_AI_WORKSPACE_ARCHITECTURE.md)、[`PLAN-0006-enterprise-ai-workspace-foundation.md`](../../docs/plans/current/PLAN-0006-enterprise-ai-workspace-foundation.md) |

## 对照开发验证与预生产方案

依据[原方案第 26、27 节](../../企业AI业务平台基础设施开发验证与预生产方案_v1.md)，共 12 项工程任务，其中 **6 项已实现、6 项部分实现**。这些任务横跨多个平台能力，单独列示，不加入上面的 68 项。此处按仓库交付物判断，目标机器、真实客户数据和跨环境演练仍按各自验收条件核实。

| 编号 | 工程任务 | 状态 | 本次核实范围及剩余工作 | 证据 |
|---|---|---|---|---|
| INFRA-01 | 本地 Compose | 已实现 | PostgreSQL、MinIO 私有桶初始化、JetStream、迁移和 API 就绪检查已接入启动、检查、停止与显式重置。CI 用运行镜像执行启动、保留卷重启、重置。Windows 本机只验证配置，未连接 Docker 守护进程。 | [`dev-infra.ps1`](../../scripts/dev-infra.ps1)、[`docker-compose.yml`](../../deploy/docker-compose.yml)、[`compose.yml`](../../deploy/dev/compose.yml) |
| INFRA-02 | 统一配置 | 部分实现 | 已有进程级环境变量、开发／生产文件、Secret 脱敏和启动校验。test、staging 仍使用编排覆盖，缺独立配置和逐环境验收。 | [`loader.rs`](../../crates/runtime-config/src/loader.rs)、[`config`](../../config) |
| INFRA-03 | SQLx 迁移 | 已实现 | 提供迁移命令、全新安装、历史结构升级、状态和记录缺口检查。按整套应用计算，模块独立升级另计。 | [`main.rs`](../../apps/migration/src/main.rs)、[`migration_test.rs`](../../apps/migration/tests/migration_test.rs)、[`sqlite_cli.rs`](../../apps/migration/tests/sqlite_cli.rs) |
| INFRA-04 | 对象存储接口 | 已实现 | 生产 S3 兼容适配、本地文件适配、仅测试使用的内存实现及私有桶初始化与检查。内存实现不向运行时开放。 | [`client.rs`](../../crates/object-storage/src/client.rs)、[`memory.rs`](../../crates/object-storage/tests/support/memory.rs)、[`compose.yml`](../../deploy/dev/compose.yml) |
| INFRA-05 | PostgreSQL 测试基座 | 部分实现 | CI 以真实容器、隔离数据库和自动迁移验证。原方案指名的 Testcontainers 未采用，现用 Docker CLI。 | [`Dockerfile.postgres`](../../deploy/ci/Dockerfile.postgres)、[`ci.yml`](../../.github/workflows/ci.yml) |
| INFRA-06 | 对象存储契约 | 已实现 | 内存与 MinIO 共用元数据、内容类型、20 MiB 流式读写和同名对象分租户路径测试。授权仍在应用层校验。 | [`minio_contract.rs`](../../crates/object-storage/tests/minio_contract.rs)、[`memory.rs`](../../crates/object-storage/tests/support/memory.rs) |
| INFRA-07 | 消息测试基座 | 已实现 | 合同事件已覆盖 JetStream 流和消费者、发布确认前后重启、消息重投与 Inbox 对重复事件的拒绝。范围限合同事件。 | [`contract_outbox.rs`](../../apps/business-worker/tests/contract_outbox.rs)、[`inbox_idempotency.rs`](../../crates/messaging/tests/inbox_idempotency.rs) |
| INFRA-08 | 模拟 AI 服务 | 部分实现 | LLM 有本地成功、超时、限流、错误和非法响应测试。缺 OCR 服务及其对应的故障矩阵。 | [`extractor.rs`](../../apps/ai-worker/src/extractor.rs)、[`wire_recovery.rs`](../../apps/ai-worker/src/extractor/wire_recovery.rs) |
| INFRA-09 | 文档端到端流程 | 部分实现 | 受支持文本类合同可上传、抽取、审阅、应用、登记签署并留审计。扫描件 OCR 和真实样本准确率未验收。 | [`contract_http.rs`](../../apps/business-api/tests/contract_http.rs)、[`2026-12-08-PLAN-0017-S6-ACCEPTANCE.md`](../../docs/reports/2026-12-08-PLAN-0017-S6-ACCEPTANCE.md) |
| INFRA-10 | 持续集成 | 已实现 | 配置了静态检查、单元与真实服务集成测试、浏览器、进程恢复、镜像构建扫描与清理。具体结果见收尾记录。 | [`ci.yml`](../../.github/workflows/ci.yml)、[`check-architecture.ps1`](../../scripts/check-architecture.ps1) |
| INFRA-11 | 预生产 | 部分实现 | 有容器、运维手册、监控与隔离备份演练。缺针对目标环境的持续运行、密钥轮换和恢复时限记录。 | [`RUNBOOK.md`](../../docs/operations/RUNBOOK.md)、[`drill-backup-restore.sh`](../../deploy/operations/drill-backup-restore.sh) |
| INFRA-12 | 故障演练 | 部分实现 | 已覆盖事务回滚、进程被中断、存储失败、消息重试和模型超时。仍缺在同一预生产拓扑中的全链路故障报告。 | [`test-postgres-minio-multiprocess.sh`](../../scripts/test-postgres-minio-multiprocess.sh)、[`contract_outbox.rs`](../../apps/business-worker/tests/contract_outbox.rs)、[`contracts.rs`](../../crates/document-processing-postgres/tests/contracts.rs) |

## 下一阶段验收顺序

| 顺序 | 交付目标 | 可核实的完成条件 |
|---|---|---|
| 1 | 固定合同跨人流程及主体传递 | 甲上传、乙审阅、获授权人员确认应用和登记签署。审计能追到实际用户及执行主体，撤权、重复和并发请求均有反例。以获授权脱敏样本记录格式覆盖和字段差错。 |
| 2 | 补齐最小权益和用量能力 | 确认产品功能与套餐边界，以一次合同抽取验证权益允许或拒绝、额度预占与释放、重复请求和取消后的计量对账。 |
| 3 | 完成一个模块的独立发布试点 | 按 [PLAN-0014](../plans/current/PLAN-0014-reference-conformance-and-r2-module-readiness.md)提供独立版本、制品摘要、兼容清单、真实数据库空装、升级、故障恢复与独立评审。 |
| 4 | 在业务需要下接入外部能力 | 以第一个真实调用方验证密钥绑定、通知或 Webhook，按 [PLAN-0006](../plans/current/PLAN-0006-enterprise-ai-workspace-foundation.md)单独审议只读 Agent 准入。 |

这份清单记录实现现状。改变上下文所有权、接口、部署边界或计划状态时，按仓库治理规则单独记录决策。
