# PLAN-0014 成果迁移与分支处置矩阵

> 2026-12-21 补充见[主干收尾与验收记录](2026-12-21-MAINLINE-CLOSURE.md)。A1、A2 和 A4 日志修复已有主干替代提交，A3 及相关双库回归按当前架构重新集成。历史 Wave 发布试点与清理脚本保留作复核材料。下文继续记录 12 月 4 日的状态，独立模块 R2 仍待验收。

> 状态：Active / Review-first；治理基线，2026-12-04
> 主干：`15a2917dddf46fbd309603ef57b1309b0e86923d`；[主干 CI 44706479222](https://github.com/jesenzhang/business-platform/actions/runs/44706479222) 10/10 成功。
> 范围：保留历史审阅和测试证据，逐项迁移安全性与正确性修复。Identity / Organization / Policy 的现有 R1 基础可复用；新模块 R2 准入仍为 BLOCKED。PLAN-0017 可独立推进。若当前主干复现会影响合同闭环的 C0/C1，按具体缺陷安排对应门禁。

## 分支与处置

统计采用 `git rev-list --left-right --count MAIN...REF` 和 `git diff --name-only MAIN...REF`，按候选可达提交和合并基点计算。文件数包括证据、日志与工件 fixture。

| 分支 | 固定 HEAD | 主干独有 / 分支独有提交 | 差异文件 | 处置 |
| --- | --- | ---: | ---: | --- |
| `feat/PLAN-0014-wave1-iam-policy-reference-conformance`（本地） | `5d3d2eb5cfe93aad6f8c5fe4d023d386d0a08b04` | 67 / 5 | 4 | 保留合并基点较新的审阅记录，用于更新 IAM 差距登记。 |
| `origin/feat/PLAN-0014-wave1-iam-policy-reference-conformance` | `881f3aa754acd73ab10ddbf1d146734dba13a3ac` | 68 / 5 | 4 | 保留历史。与本地 Wave 1 的差异涉及主干已保留的 ADR-0026、对应架构及 PLAN-0015，吸收结论时以主干文件为准。 |
| `feat/PLAN-0014-wave2-business-module-packaging-conformance`（本地） | `443a11cabdce1dd34006feaf08aa8be3382150c1` | 67 / 10 | 13 | 保留 canonical digest、release identity 及负例，分离纯 contract 候选。 |
| `feat/PLAN-0014-wave3-durable-audit-messaging-conformance`（本地） | `a4c2f74b5f0fbff5a9b0abde6319be33831e9890` | 67 / 21 | 122 | 保留真实 PostgreSQL 证据及历史兼容性修订。按取消事实、审计链、事件契约拆分。 |
| `codex/plan-0014-wave4-reference-conformance`（本地） | `9b05ccddb4964b363b0c9ae001c4303c1b7393db` | 67 / 29 | 217 | 优先提取 Document 租户隔离，独立收口存储和日志边界，保留 provider 能力差异。 |
| `codex/plan-0014-wave5a-local-release-pilot`（本地及远端） | `9c227d24907d229844ebea776a957d38d4e1f1b4` | 67 / 63 | 1,912 | 远端分支已包含 Wave 5B 历史。保留要求 Repair 2 的[独立审阅](https://github.com/jesenzhang/business-platform/blob/c73955ec30f46d839ff33d44776cef142b7d6d77/docs/reviews/2026-09-30-wave5a-repair1-independent-review.md)及其固定候选 `c22939f` 的[关闭证据](https://github.com/jesenzhang/business-platform/blob/c73955ec30f46d839ff33d44776cef142b7d6d77/docs/reviews/2026-09-30-wave5a-repair2-gates/F1-closure.md)。 |
| `codex/plan0014-wave5b-s1-rereview`（本地） | `afb72e49daa606fbb5e5b55caf3ee14896fd6e4e` | 67 / 64 | 900 | 保留复评提交，已是 PR #20 祖先。 |
| `codex/plan0014-wave5b-s1-cleanup-boundary`（本地及远端，[PR #20](https://github.com/jesenzhang/business-platform/pull/20)） | `86316de2bc57fa43e5703770cf5db3a57832bd43` | 31 / 72 | 901 | 保留为历史证据入口。以当前主干另建小范围候选按下表迁移，逐项登记替代提交后再评估关闭 PR。 |

PR #20 合并基点 `19672b0a76d4c5fa41958106a4558a55450ec41b`，相对合并基点为 98,452 行新增、161 行删除。历史 [清理边界复评](https://github.com/jesenzhang/business-platform/blob/86316de2bc57fa43e5703770cf5db3a57832bd43/docs/reviews/2026-11-19-wave5b-s1-cleanup-boundary-rereview.md) 的 PASS WITH COMMENTS 覆盖 `b4ccbe8` 两个脚本的有界修复。保留其 33/33 回归及 driver 113 例中 1 项 BLOCKED 的原口径。

## 成果迁移优先级

| 成果与固定来源 | 主干结论 | 最小迁移单元与关闭条件 |
| --- | --- | --- |
| Wave 1 IAM 基础与参考审阅，`5d3d2eb` / `881f3aa` | **已吸收**：PLAN-0013 的 Identity、Organization、Policy 已集成，主干 CI 已覆盖三者现有 PostgreSQL 契约。**仍有效**：G-01/G-02 属 R2 工件/固定候选证据；G-09 属 C2，Organization roster 退出与单独的 Policy RoleBinding 撤销仍是分别管理的语义。 | 迁移审阅结论与 gap 登记。新候选重跑真实 PostgreSQL 跨租户、吊销、重放、并发及角色范围测试。若实际消费者要求 roster 退出撤权，先冻结该产品语义再增补契约。 |
| Wave 4 Document 幂等重放租户隔离 D-W4-01，`6fb9487` | **仍有效，优先 C0**：主干 PostgreSQL 与 SQLite 的重放查找仍只以 Document ID 关联，外键也只约束 ID。遇到持久数据错绑时需要显式拒绝跨租户重放。现有证据是代码核对及历史测试记录，当前 SHA 的测试为 NOT RUN。 | **A1** 仅提取两适配器租户谓词、重放返回前租户校验及成对回归测试，使用主干 SQLx 0.9.1。验证正常重放语义保持、错绑记录不产生跨租户响应或新写入、审计和 Outbox 无副作用，SQLite 与真实 PostgreSQL 同时运行。D-W4-02 复合外键另行评审，并保留已发迁移摘要。 |
| Wave 3 取消事实、fencing 及审计链，`217e950` / `81640e7` / `2f9976e` / `8946e46` | **仍有效，C1 核验**：主干 Audit 有链字段，但其 canonical payload 仍包含时间值，且缺固定精度的历史修复与专门 PostgreSQL 回读测试。历史 PostgreSQL 证据显示精度问题，取消事实及 rollback 已有独立回归候选。 | **A2** 审计时间往返、历史 v1 兼容和完整性作为同一提交，并用真实 PostgreSQL 核验。SQLite 文档单模块 006 与旧链识别单列提交，覆测 Document-only / 已组合 / 迁移失败重试。**A3** 独立提取取消路径与 lease/fence 回归，覆盖请求、step、AI、reclaim、失败回滚及进程恢复。 |
| Wave 4 对象存储有效期、内部路径和日志，`6fb9487` / `8be1d1b` | **仍有效，C1 核验**：主干 local presign 仍会返回 `file://`，服务端 presign 尚无实际调用者。主干 `put_stream` 的 tracing 参数仍需要边界测试。大范围 telemetry 变更和 provider 替换没有当前迁移依据。 | **A4** 分离有效期/路径契约和日志边界，对日志与错误输出做窄修，保留旧 caller 兼容。若 PLAN-0017 采用 Document Owner 代理内容读取，复核实际调用面后仅纳入必要部分。 |
| Wave 2 G-201、Wave 5A G-202，`4ad7096` / `1e3a25b` / `c22939f` | **仍有效且需重新评估**：主干已有 manifests/compiler，缺 `verify_release_identity` 与独立发布工具。历史实现的声明 digest、artifact bytes 和外部 consumer 证据分属不同门禁。高体量工具和测试先缩小候选，供应链与迁移能力仍受阻。 | **B1** 先评估纯 release identity / canonical contract digest 接缝，覆盖公开 Agent contribution、版本边界及字段不符负例。**B2** 工具只保留固定 commit 来源、可复建工件、摘要、独立 consumer 真构建和失败守卫。Windows/Linux 验证与干净仓库外构建通过后，再讨论发布。 |
| Wave 3 D-G03 / D-G06 / A-G07，Wave 5B G-203 与 S1 cleanup | **有冲突 / 仍有设计价值**：pipeline pinning 和 envelope 的 ADR 未接受，离线目录与清理工具有历史证据，现有主干 runtime 仍只运行 host catalog。 | **B3** 先复审设计，按实际编号重新登记提案并核对主干 `018_processing_correlation_propagation.sql`。保留 offline 防误删回归。Runtime 迁移 ledger、工件绑定、既有库升级与空库冷安装分别验收。 |
| 旧 CI MinIO 标签、PLAN-0018 以前的锁与审计豁免、旧状态全文、其他分支临时产物 | **已过时 / 有冲突**：主干 CI 已恢复，依赖线已升级，旧状态与参考产物只用于保留出处。 | **B4** 新候选只带必需 CI lane，基于当前 workflow、锁、索引和 ADR；逐文件审阅差异。 |

A1–A4 是有边界的修复候选，每项从最新主干建独立提交并按固定 SHA 验证与评审。历史证据随 Git 引用保留，当前分支报告引用原候选和原范围。涉及公开契约、所有权或迁移边界的改动先进入相应 ADR 评审。

### A1 执行记录

独立分支 `codex/plan-0014-document-replay-tenant` 的首个固定候选 `2aa4d5cbbe7ba2f757319dfe8c042243e73a58e6`，基于任务起始主干 `15a2917`。只修改两个 Document 适配器与各自契约测试。基线中的错绑持久关系使新负例失败，加入租户关联谓词和重建后的租户复核后通过。SQLite 9 项通过，真实 PostgreSQL 18.4 的 `query_contracts` 两项通过。全仓格式、检查、Clippy、测试和 Architecture Fitness 通过。首次全仓测试遇到 Windows MSVC 链接错误，限制并行度为 2 后通过。独立代码复核核对了两个适配器的租户限定、失败时事务无新增副作用的断言和变更范围。

已将修复后的主干 `00c0ab5` 纳入该分支。更新候选 `6f416b3bfb4ca1621aeae9b8a2fbbe1dafbf21ce` 的四文件相对补丁经逐字节核对一致，当前严格审计 PASS。[Draft PR #26](https://github.com/jesenzhang/business-platform/pull/26) 的[固定候选 CI 47256535523](https://github.com/jesenzhang/business-platform/actions/runs/47256535523) 十项全部通过。A1 尚未集成，R2 独立安装、升级和回滚仍待实栈证据。

### A2 执行记录

在真实 PostgreSQL 上，主干可写入含纳秒的事件，数据库回读时截断至微秒，原链哈希校验失败。候选 `ffce5427f4959161ef1acef10018624682b38726` 的三个 PostgreSQL 写入点统一在计算哈希前采用数据库精度。真实 PostgreSQL 原负例转绿，五个审计单测和固定树 `d30dd34b2f78677647df553dc43d63fc681b0c7a` 的独立复审通过。SQLite 的历史签名、重新载入和迁移保持原字节。[Draft PR #28](https://github.com/jesenzhang/business-platform/pull/28) 的[候选 CI 47335015324](https://github.com/jesenzhang/business-platform/actions/runs/47335015324) 十项全部通过。S3 复用这个范围有限的修复，交付分支的独立移植提交为 `1a1a753`。

### 2026-12-07 执行增量

| 候选 | 独立验证 | 处置 |
| --- | --- | --- |
| A1 `2aa4d5cbbe7ba2f757319dfe8c042243e73a58e6` | Draft PR #26 的固定候选 CI 十项通过 | 交付分支以 `ab2d035` 移植同一修复，供 S4 受管上传复用。主干集成待独立处置。 |
| A3 固定树 `520045bb55ee853df2e228dda22cbedaff6a8285`，基于 A2 `ffce5427f4959161ef1acef10018624682b38726` | 独立复审 PASS。真实 PostgreSQL 与 SQLite 各 5 项通过，验证 Running/AI 取消的用户意图、System 异步终态及 PostgreSQL 封链。定向严格 Clippy 与 Architecture Fitness 通过。2026-12-08 在独立本地分支 `codex/plan-0014-cancellation-facts-repair` 固定为 `d9ea7e3fc092fdd27a0aaf67d84efae2d1e36edf`，提交树与已审阅树一致。 | 保留有界候选及旧证据。真实 PostgreSQL 失败注入、AI 与人工取消的竞争锁序、进程崩溃恢复及候选 CI 为 NOT RUN。独立关闭后再评估迁移，S4 无整分支依赖。 |
| A4 固定树 `860009293414195738c280523d6dadfa0b6a401f` | 独立复审 PASS。回归先证实 `put_stream` 的 tracing 含 bucket，再验证只记录 `content_length`，修复版 1 项通过。 | S4 受管上传复用同一对象存储写路径，候选中移植本项窄补丁。真实 MinIO 验收、独立完整 CI 与无调用者的 presign 契约为 NOT RUN。 |

R2 准入保持 BLOCKED，关闭条件见下文。各历史 PR 和分支继续保留。

## PR #20 CI 与冲突关闭条件

[CI 44480044968](https://github.com/jesenzhang/business-platform/actions/runs/44480044968) 在 PR head `86316de` 上为 8/10。失败日志已通过 GitHub Actions job API 查验。

| 检查 | 证据与关闭条件 |
| --- | --- |
| Unit tests | `module-release-tool --test verification_guards` 中 `the_pinned_revision_must_actually_contain_the_inputs_it_claims` 在 `verification_guards.rs:176` 失败。预期 `source-inputs-match-revision`，实际 `read-record`，因为 fixture 里的修订值非法。Unit checkout 无 `fetch-depth: 0`，而 fixture 要获取引入提交的父提交，也未检查 Git 子命令退出状态。候选须用显式存在的完整 SHA，校验 Git 解析成功，并确认缺源码的工件被预期校验拒绝。历史缺失负例另测。 [Unit job](https://github.com/jesenzhang/business-platform/actions/runs/44480044968/job/135409816385) |
| PostgreSQL + MinIO + E2E contracts | `S3 lane — cleanup fault scenarios` 在中断上传和同键 7 次上传场景中均列出 0 个 multipart upload。按已知 ID 的补偿成功，发现能力仍未验证。实跑时固定并记录容器 tag/digest 与运行版本。用精确 `(key, upload_id)` 集合、翻页和零残留作为关闭条件。Provider 缺能力时保持对应场景 BLOCKED。 [Integration job](https://github.com/jesenzhang/business-platform/actions/runs/44480044968/job/135409816360) |
| CI 配置 | 主干和 PR #20 service 已用 `openebs/minio:RELEASE.2024-12-18T13-15-44Z`。PR 加入的 provider 记录 step 仍硬编码旧 quay.io 标签，可能误归因。按当前主干配置逐项添加适用作业，保留真实服务及失败结论。 |
| 依赖与审计 | PR 当前树含 SQLx 0.8 / `libsqlite3-sys 0.30.1`，仍启用 `RUSTSEC-2026-0459` ignore。主干为 SQLx 0.9.1 / `libsqlite3-sys 0.40.0` 且 ignore 已移除。PR 的 reqwest 0.12、sha2 0.10、base64 0.22 均落后于主干 0.13、0.11、0.23。保留 PR #21–#24 基线，按候选最小修改重新生成锁，并运行严格 audit。 |
| ADR 编号 | 主干 ADR-0027 已分配给 Astryx 且为 Accepted；分支同号为 pipeline version pinning，状态为 Proposed。ADR-0028（envelope）和 ADR-0029（namespace / ledger）在主干固定 SHA 空缺，分支版本均为 Proposed。复审时重新核对编号，更新所有引用，保留历史报告的原编号与固定 SHA。 |
| 迁移编号 | 主干与 PR #20 的 PostgreSQL `migrations/001..019` 清单 blob 同为 `4591ab201fc4cc552f9e39a16e927cd002ac4249`，嵌入 runner 也一致。PR 新增的 SQLite Document 006 在同 catalog 未冲突，SQLite Processing 006 属另一个 catalog。PR 在 `migrations/modules/` 的 identity-management / policy 目录均声明依赖 `platform-baseline@19`，只有目录元数据及摘要，runner 未执行这些 catalog。保留已发迁移，任何新编号在提交前按 backend 和 catalog 核查。 |

## PostgreSQL R2 准入与复验

主干使用 `runtime-migration` 嵌入平面 catalog，`019_identity_authorization_foundation.sql` 同时承载三个上下文。候选先明确 host 依赖与可独立安装的边界。Wave 5B 目录和静态证明可作为 G-203 的一部分，真实单模块冷安装需要单独的最小依赖与模块自有初始化 catalog。现有库物理隔离另走 ADR 与运维审批。

2026-12-07 独立复核固定主干 `00c0ab5` 与 PR #20 `86316de`。主干已有模块声明和稳定标识编译器，发布身份验证和发布工具尚缺。B1 可先提取纯 `verify_release_identity` 与公开契约摘要校验，B2 的本地发布工具随后接受可复建工件和仓库外独立 consumer 验证。PR #20 的 `catalog-check` 只做离线验证，Identity 与 Policy 目录均只有元数据和空摘要清单。两个固定树的运行时都使用平面目录。真实 PostgreSQL 独立安装、升级和恢复依赖明确的 host 边界、owner SQL 和带 ledger 的执行、校验路径，当前复验为 NOT RUN。上述准入事项与 S4 独立。 [发布身份校验](https://github.com/jesenzhang/business-platform/blob/86316de2bc57fa43e5703770cf5db3a57832bd43/crates/business-application-compiler/src/lib.rs#L1408) [离线目录检查](https://github.com/jesenzhang/business-platform/blob/86316de2bc57fa43e5703770cf5db3a57832bd43/tools/module-release-tool/src/main.rs#L18) [主干运行时目录](https://github.com/jesenzhang/business-platform/blob/00c0ab53f2d4439a67bc86d998de5f5541262124/crates/runtime-migration/src/lib.rs#L6)

| 验收路径 | 关闭条件 | 本次状态 |
| --- | --- | --- |
| Host baseline 回归 | 在专用空库从固定 main SHA 使用 migration CLI 安装；验证 `001..019` 历史摘要及三套适配器真实契约。CI 与本地证据按来源分别登记。 | 本次本地 NOT RUN；主干 CI 通过现有 integration lane |
| Namespace runner 与 ledger | 在已有 host baseline 数据库验证每个 namespace 边界、双 runner 串行化、锁与原子提交、checksum/缺号/脏历史拒绝、crash 后只补未提交 revision，并检查越权与审计。 | BLOCKED，当前 runner 未实现 |
| 每模块独立冷安装 | 在各自专用空库使用固定 artifact 与明确依赖清单，验证仅创建归属对象、其他模块表缺席、重复安装无新增写入；从仓库外构建 consumer，核对 artifact 摘要与依赖解析。Identity 与 Policy 单独出具证据。 | BLOCKED，缺隔离 catalog 与独立冷安装 runner |
| 既有库升级 | 用固定 main SHA 建库并由真实适配器写入 fixtures，再运行候选。核对数据、授权关系、owner 对象、证据与审计链、旧 ledger 和兼容窗口。覆测并发升级与失败重试。 | BLOCKED，缺候选 runner 与升级验收 |
| 回滚或恢复 | 用同一 PostgreSQL 版本演练失败事务回滚、备份恢复、重放幂等与恢复后可用性。前向迁移用备份恢复加经审阅的补偿路径，记录结果与耗时。 | BLOCKED，缺候选 runner 与完整演练 |
| 最终准入 | 两个模块分别提交固定 SHA / artifact digest、可复建 release、独立 consumer、真实 install / upgrade / rollback 或 forward-only recovery、兼容、扫描、runbook 及独立评审；逐条结清 PLAN-0014 §10 的 C0/C1。 | R2 BLOCKED |

本轮对照 Git 对象与 GitHub Actions 锁定历史证据。当前 SHA 的迁移候选 Rust 门禁、真实数据库及 provider 复验均为 NOT RUN。
