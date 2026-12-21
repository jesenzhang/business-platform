# Business Platform

企业 AI 业务平台的 Rust 后端实现。系统以独立、可审计、可恢复的业务平台为核心；AI 文档处理属于平台能力，Agent/Workspace 是可选且可替换的产品入口。

## 当前状态

[平台基础设施清单](docs/reports/2026-12-21-PLATFORM-CAPABILITY-STATUS.md)按 10 个能力域列出已实现范围、缺口和证据。[主干收尾记录](docs/reports/2026-12-21-MAINLINE-CLOSURE.md)记录分支取舍、回归范围和未完成的验收。

**v0.1 预生产版本已发布**。发布基线为 PLAN-0012，annotated tag `v0.1` 指向 `2383651`。发布后的主干已集成 PLAN-0013 身份与授权、Astryx 控制台和 PLAN-0018 SQLx 迁移。2026-12-09，合同切片合入主干 `e9b85de`。[主干 CI](https://github.com/jesenzhang/business-platform/actions/runs/48257746730) · [事实基线](docs/reports/2026-12-04-S0-MAINLINE-BASELINE.md)

已具备的主要运行能力：

- business-api：真实 OIDC/JWT 认证（JWKS / issuer / audience / expiry，生产 fail-closed）、Document API、Review、Runtime Governance API、Prometheus /metrics。
- business-worker / ai-worker：固定 Document Intelligence Pipeline、Lease/Fence/Heartbeat/Retry/Crash Recovery、真实 OpenAI-compatible model provider、可观测指标。
- Document Management：Document Revision、processing binding、Artifact/Evidence 基础、PostgreSQL 权威状态、S3/MinIO 对象存储。
- Runtime Governance：Audit、Integrity Finding、Controlled Repair、Repair Ledger。
- 外部访问：REST/OpenAPI、CLI、React Business Console、窄范围 read-only MCP adapter。
- Identity / Organization / Policy：租户成员、组织与角色绑定、资源范围授权和管理 API（PLAN-0013）。控制台以 Astryx 为默认设计系统（ADR-0027）。
- Business Application Foundation：package/contribution/compiler/dry-plan/architecture fitness 基础已集成。
- 合同：已交付受管来源、候选复核、正式应用、版本历史和既成签署登记。

尚未完整实现的关键能力：

- **平台基础设施**：跨进程主体契约、商业权益与计量、密钥解析、模块独立发布、Webhook 和通知仍有缺口。
- **业务切片**：Finance、Approval、Legal、Project 未交付正式业务切片。
- **Enterprise AI Workspace**：Workspace/Turn/AgentRun/Capability/Observation 尚未实现；现有 MCP adapter 不等于完整 Agent Runtime。
- Analytics/Semantic Runtime、Knowledge/RAG、通用 Workflow、Generated App Sandbox 尚未实现。

[PLAN-0017 Contract Business Vertical Slice](docs/plans/archive/2026/PLAN-0017-contract-business-vertical-slice.md) 已集成并归档。合同业务已接入 Astryx 控制台，S6 固定候选已通过组合实栈、性能、恢复、镜像扫描及独立验收。PLAN-0014 继续推进 R2 质量治理，PLAN-0006 Revision 1 保持 Proposed / BLOCKED。

## 本地开发环境

安装 Docker Compose v2 或更新版本和 PowerShell 7，在仓库根目录执行下列命令。首次启动会构建 Rust 运行镜像，并检查 PostgreSQL 迁移、MinIO 私有桶、JetStream 和 API 就绪状态。

```powershell
./scripts/dev-infra.ps1 -Action Up
./scripts/dev-infra.ps1 -Action Check
./scripts/dev-infra.ps1 -Action Down
```

`Down` 保留数据。仅当确定可以清空本项目开发卷时，执行 `./scripts/dev-infra.ps1 -Action Reset -ConfirmReset`。开发栈的项目名固定为 `business-platform-dev`。它使用本机端口 3000、4222、5432、8222、9000、9001，内置凭据只适合本机。API 就绪地址为 `http://127.0.0.1:3000/health/ready`。只需基础设施时可单独使用 `deploy/dev/compose.yml`。带控制台和 Worker 的演示使用 `scripts/demo-up.ps1`。三者端口有重叠，请先停止已运行的栈。

本地开发栈显式配置了开发令牌、租户、用户和主体，可在没有外部身份提供方时启动。关闭开发认证后必须配置 OIDC 签发方。生产环境禁止开发认证和开发身份，必须配置 HTTPS 签发方及预期受众。

## 权威文档

文档入口为 [docs/README.md](docs/README.md)。核心文档包括：

- 架构状态：[docs/architecture/ARCHITECTURE_STATUS.md](docs/architecture/ARCHITECTURE_STATUS.md)
- 身份与授权：[docs/architecture/IDENTITY_AND_AUTHORIZATION_ARCHITECTURE.md](docs/architecture/IDENTITY_AND_AUTHORIZATION_ARCHITECTURE.md)
- 代码架构：[docs/architecture/CODE_ARCHITECTURE.md](docs/architecture/CODE_ARCHITECTURE.md)
- 持久化处理：[docs/architecture/DURABLE_DOCUMENT_PROCESSING_ARCHITECTURE.md](docs/architecture/DURABLE_DOCUMENT_PROCESSING_ARCHITECTURE.md)
- 安全：[docs/architecture/SECURITY_ARCHITECTURE.md](docs/architecture/SECURITY_ARCHITECTURE.md)
- 可观测性：[docs/architecture/OBSERVABILITY_ARCHITECTURE.md](docs/architecture/OBSERVABILITY_ARCHITECTURE.md)
- 运维：[docs/operations/RUNBOOK.md](docs/operations/RUNBOOK.md)
- 当前计划：[docs/plans/README.md](docs/plans/README.md)

## Workspace

~~~text
apps/
  business-api       对外业务 API（OIDC、业务/治理 API、/metrics）
  business-worker    文档处理 Worker（lease/fence、恢复、/metrics）
  ai-worker          AI 提取 Worker（model-provider、/metrics）
  agent-adapter      可选 read-only MCP/Agent 接入
  governance-worker  完整性/治理发现 Worker
  migration          数据库迁移工具
  business-console   React 前端

crates/
  document*          文档、Revision、持久化处理与 Evidence
  audit*             Runtime Audit
  data-integrity     Integrity Finding
  data-repair        Controlled Repair
  identity           身份与用户领域
  organization       组织与成员关系
  contract           合同聚合、版本与应用用例
  object-storage     local/S3 对象存储适配
  business-api-client / public-api-contracts / agent-integration
~~~

## 本地开发

必需依赖：Rust 1.94+。本地开发可使用 SQLite + local storage；真实多进程/生产语义以 PostgreSQL 为权威。

常用质量门禁：

~~~bash
cargo fmt --all -- --check
cargo check --workspace --all-targets --all-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
powershell -File scripts/check-architecture.ps1
powershell -File scripts/check-openapi.ps1
~~~

## 开发约束

1. UI、OpenAPI、后台任务、CLI、MCP 和 Agent 必须复用同一 Application Use Case / Published Contract。
2. 领域层不得依赖 Axum、SQLx、Reqwest、NATS 或供应商 SDK。
3. 外部 OIDC IdP 负责人员认证与凭证签发；Business Platform 负责租户、业务授权、Policy 和 Audit。
4. Agent 不直接访问数据库，不拥有通用 Shell、SQL、文件系统或任意 HTTP 工具。
5. AI 输出是候选结果，正式业务写入必须经过确定性校验与拥有者 Application Use Case。
6. PostgreSQL 是生产权威业务状态；对象存储只保存文件本体和大对象。
7. 初期采用模块化单体；只有出现明确部署/隔离/扩缩容需求时才拆微服务。
8. 指标标签只能使用有界值，禁止 tenant/document/correlation/用户输入进入指标标签。

面向编码 Agent 的执行要求见 [AGENTS.md](AGENTS.md)。
