# PLAN-0017 S6 验收记录

> 状态 **Accepted Candidate**，候选 `9ec4dd126c2bcbda3a7ebd12785c910fe38b1a97`，复核主干 `87a65ae219eca91c53538bfdb7ecdbec10f68a70`。基础闭环与性能证据为 `224c85a1fe2947fed6a226cbc32cfa90e140b5b7`，Outbox 后继候选为 `8f39c2f46e1f9a28411fbd0263bc52d7d9cfa273`。 [历史 Draft PR #27](https://github.com/jesenzhang/business-platform/pull/27) [基础闭环固定 CI](https://github.com/jesenzhang/business-platform/actions/runs/47999829678)

## 已关闭阶段

- S0 核对主干、历史 PR 和分支。PLAN-0018 的历史性能及具名覆盖仍待复验，归档保持 **BLOCKED**。 [主干事实基线](2026-12-04-S0-MAINLINE-BASELINE.md)
- S1 冻结合同字段、状态机、来源、权限、HTTP 和事件。S2–S4 已通过固定提交测试和独立复审。 [计划与阶段记录](../plans/archive/2026/PLAN-0017-contract-business-vertical-slice.md)
- S5 固定提交 `431ef0ed945c62e98d66d3967eedde7fb4f01a51` 的十项 CI 和两路独立复审均通过。真实 Chromium 执行了合同写入，证据包含 Edited 分支、刷新、Apply、签署、只读状态和窄屏历史。 [S5 审查记录](../reviews/2026-12-07-plan0017-s5-checkpoint-review.md) [CI 和四张截图](https://github.com/jesenzhang/business-platform/actions/runs/47954689055#artifacts)
- PLAN-0014 独立推进。A1、A2、A4 已逐项吸收，A3 保留固定树与专项证据，R2 继续 **BLOCKED**。 [成果迁移矩阵](2026-12-04-PLAN-0014-MIGRATION-MATRIX.md)

## S6 验收矩阵

| 门禁 | 当前证据与关闭条件 |
| --- | --- |
| Rust、前端、架构、API 和源码安全扫描 | **PASS**。固定候选 `224c85a` 十项 CI 全部通过，包含严格 Clippy、RustSec、Gitleaks、Trivy 文件系统扫描和 Chromium 写入。 [固定候选 CI](https://github.com/jesenzhang/business-platform/actions/runs/47999829678) |
| 实栈合同 E2E | **PASS**。固定候选的 `real_postgres_minio_separate_workers_review_apply_and_sign` 通过，使用实际 PostgreSQL、MinIO 和两类独立 Worker，AI Worker 使用确定性提取器。执行六个冻结样本及来源、权限、审阅、Apply 和签署负例。并发、幂等与已签版本保护的具名契约门禁同批通过。 [基础设施作业](https://github.com/jesenzhang/business-platform/actions/runs/47999829678/job/147251982222) |
| PostgreSQL 容量、延迟 | **PASS**。两个租户各 1,000 份合同，并发 50，每类预热 50 次、采样 200 次。首次 Release 的 Apply 612.96 ms 超出 500 ms。缩短租户 Audit 锁的持有范围后，固定候选 Release 的 List p95 46.89 ms、Detail 82.22 ms、Apply 332.64 ms，三项通过，所有请求零错误。 [原始计时和可执行文件 SHA-256](evidence/2026-12-08-plan0017-224c85a-performance.json) |
| API 崩溃后的合同读与重放 | **PASS**。DI Worker 停止时杀掉并重启两套 API，读取及同键重放耗时 656.51 ms。两租户共 2,000 份合同和 2,250 条版本逐条核对通过。 |
| 抽取 Worker 租约恢复 | **PASS**。终止已领用任务的 Worker，替代 Worker 在 10.42 秒后为同一 Job 生成预期候选。 |
| Outbox 发布恢复 | **PASS**。后继候选 `8f39c2f46e1f9a28411fbd0263bc52d7d9cfa273` 在隔离 PostgreSQL 与 JetStream 2.14.10 上分别终止领取后的实际 Worker 和 broker 确认后的实际 Worker，消费者在替代 Worker 启动后 15.327 秒与 15.161 秒观察到原事件。持久化消费者去重通过。配置不合规时不领取，其他上下文事件保持待发布。固定 SHA 独立运行与恢复复审通过。后继候选的 PR CI 十项全部通过，包含真实 Chromium。基础设施作业复跑两个场景分别为 15.224 秒和 15.227 秒。 [恢复日志](evidence/2026-12-08-plan0017-8f39c2f-outbox-recovery.log) [后继 Draft PR #29](https://github.com/jesenzhang/business-platform/pull/29) [后继固定 CI](https://github.com/jesenzhang/business-platform/actions/runs/48093366716) |
| 授权真实 AI Provider | **PASS**，独立 reviewer 已核对测试和运行日志。使用用户授权的 `qwen3_vl` 端点运行固定候选的真实 Provider smoke。TXT、Markdown、JSON 三个合成样本均通过，每个样本的标题、金额、生效日和到期日均有服务端复核的来源行证据。1 项测试通过，耗时 8.62 秒。组合实栈 CI 使用确定性提取器，真实 Provider smoke 直接通过 `ModelBackedExtractor` 执行。 [运行证据](evidence/2026-12-08-plan0017-224c85a-provider-smoke.log) |
| 许可证、镜像扫描 | Rust 元数据 455 个外部包和 npm 锁定 479 个包均有许可证声明。本轮完成清单检查，仓库未配置许可证准入策略。Trivy 0.74.0 扫描 Linux amd64 测试依赖镜像。PostgreSQL 16.4 为 236 HIGH、24 CRITICAL，MinIO 为 131 HIGH、7 CRITICAL。计数为扫描发现条目。上述结果属于旧镜像。替换后实栈和发布镜像复验见本报告末节。 |
| 独立最终验收 | `9a1b6ad` 独立验收 **CHANGES REQUIRED**，发现组合实栈、恢复、Outbox 和真实 Provider 证据缺口。`b6b666b` 因编译失败被拒绝，随后清除了测试构造器和严格 Clippy 问题。`224c85a` 组合接线静态复审 **PASS**，S6 整体验收 **BLOCKED**。 [早期失败 CI](https://github.com/jesenzhang/business-platform/actions/runs/47998843623) |

## 复现入口

- Release 测试先执行 `cargo build --locked --release -p business-api -p business-worker`。为测试提供专用 `CONTRACT_PERF_DATABASE_URL`，设置 `CONTRACT_PERF_SHA` 和 PostgreSQL 版本，再执行 `node scripts/test-contract-performance.mjs`。报告保存原始计时、失败、工作负载、运行配置和二进制 SHA-256。
- 授权真实 Provider 通过 `cargo test --locked -p ai-worker real_provider_smoke_extracts_verified_contract -- --ignored` 执行，地址、模型和凭据由进程环境传入。日志只记录样本媒体类型和校验结果。
- 已验收代码候选和测试证据随 PR #29 保存。

镜像扫描绑定 `postgres@sha256:e62fbf9d3e2b49816a32c400ed2dba83e3b361e6833e624024309c35d334b412` 与 `openebs/minio@sha256:bb04e41fc1b876c5f752ea3c5957a73db73a1fb7df49ce6bb95f722f0abfb1ba`。门禁关闭需要确定替代镜像及升级范围，重跑基础设施兼容、备份恢复和镜像扫描，并记录余项处置。

## 2026-12-09 固定候选复验

代码候选为 `9ec4dd126c2bcbda3a7ebd12785c910fe38b1a97`。十三项 CI 均通过。受限的生产配置 Outbox Worker 通过真实 TLS JetStream 发布原始事件。缺少 Stream Info 权限的 Worker 保持事件未领取，broker 拒绝该发布账号访问无关业务主题和 JetStream 管理主题。崩溃后恢复并观察到原事件的用时分别为 15.229 秒和 15.233 秒。真实 PostgreSQL + MinIO 的备份恢复复核了恢复库行、各表计数及恢复桶对象。 [固定 CI](https://github.com/jesenzhang/business-platform/actions/runs/48205657962) [集成日志](https://github.com/jesenzhang/business-platform/actions/runs/48205657962/job/147968797075)

三个 Linux amd64 业务镜像、PostgreSQL 16 测试镜像和实际运行的 MinIO 镜像均通过严格 Trivy 0.74.0 门禁。扫描数据库更新时间为 2026-12-08 19:09:48 UTC。以下为实际本地 OCI config digest，扫描报告与 CycloneDX 已随 CI 保存。Console 以 UID 101 提供 HTTP，独立 API 入口在缺少生产 OIDC 配置时拒绝启动。 [构建、扫描和 SBOM](https://github.com/jesenzhang/business-platform/actions/runs/48205657962#artifacts)

| 镜像 | OCI config digest | HIGH / CRITICAL | SBOM 组件 |
| --- | --- | --- | --- |
| API | `sha256:2b45557c765f4b30ede7e787244f36468ab9497f03735577a92273d3bb7e7906` | 0 / 0 | 20 |
| Rust runtime | `sha256:678b8e3a20486c254371ad9fff8b4ba5b8a595964b66923c5d7c77559f84a171` | 0 / 0 | 20 |
| Console | `sha256:5d71119fb153a709d6bd7d60352d06c6fd12cf059eb0b822c7fdd39812cff630` | 0 / 0 | 22 |
| PostgreSQL | `sha256:f793ce4a4ec21f0ed3a9ba02596951100765a00d7f046b93d77a36eaf35bf366` | 0 / 0 | 47 |
| MinIO | `sha256:ef684057ebabb2d0fe97b0550fddab9ddd4d38cfa828ab5d0093e9e55124a492` | 0 / 0 | 24 |

Rust 锁定元数据 460 个外部包与前端 npm 锁定的 479 个包均有许可证声明。许可证准入策略执行 **NOT RUN**，仓库当前无正式准入策略。容器 SBOM 记录可检测的镜像包，Rust 和前端锁定依赖另行核查。镜像发布、预生产部署及现场演练 **NOT RUN**。

独立 S6 规格和运行证据复审 **PASS**，镜像规范与产物独立复审 **PASS**。审查绑定候选 SHA、真实 PostgreSQL/MinIO/JetStream、Chromium 与五份镜像扫描产物。性能、API 崩溃恢复和真实 Provider 指标仍归属于原测量提交。ADR-0031 的本切片范围已独立验收。

主干 Gate-0 锁文件修复经授权由 PR #30 独立合入。`87a65ae219eca91c53538bfdb7ecdbec10f68a70` 的严格审计及十项主干 CI 通过。将该主干与固定候选做三方合并，结果树 `b5c17a7086eff7e90d5c20812e0fb415ed08ea` 与候选树相同。合同交付经授权从 PR #29 合入 `e9b85de0534baf1052c809fcc33f249dcb9ab7de`。合入树与通过十三项 CI 的 PR 最终提交 `555073b33307a366c484e32a30249590c95eb04e` 相同。 [合同合入后主干 CI](https://github.com/jesenzhang/business-platform/actions/runs/48257746730) [锁文件 PR](https://github.com/jesenzhang/business-platform/pull/30) [合入后主干 CI](https://github.com/jesenzhang/business-platform/actions/runs/48254195599)
