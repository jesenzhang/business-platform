# S0 主干事实基线与分支处置

> 核查日期：2026-12-04
>
> 代码基线：`15a2917dddf46fbd309603ef57b1309b0e86923d`
>
> 范围：Git refs、PR、固定 SHA 的 GitHub Actions、计划与 ADR 现状

## 主干与工作区

执行 `git fetch --all --tags` 后，`git ls-remote --heads origin` 的 `refs/heads/main`、本地 `main`、`origin/main` 和工作区起始 `HEAD` 都解析到上面的 SHA，与任务给定的已知参考点相同。起始工作区干净。实施从该 SHA 创建本地 `codex/plan-0017-contract-delivery`，主干指针和现有工作树不动。附录保存远端全部 26 个活分支和 24 个 PR 的观测结果。

- PLAN-0013 经 [PR #17](https://github.com/jesenzhang/business-platform/pull/17) 集成到 `d3a9196`。当前主干有 IAM 管理路由、RoleBinding 和 ResourceScope 授权。Contract 权限键已保留，`crates/contract/src/lib.rs` 仍为骨架，现有合同切片无交付证据。
- Accepted ADR-0027 与已归档 PLAN-0016 确立 Astryx。现有 Document Management 与 Document Intelligence 拥有修订、处理、证据与审阅入口。合同字段成为正式事实依赖 PLAN-0017 的 Owner 写入用例。
- PR #21–24 已合入，依次是 SQLx 0.9.1、兼容范围锁文件刷新、Reqwest 0.13、SHA-2 0.11 / Base64 0.23。保留当前主干 Cargo 约束和锁文件。

## 主干 CI

[CI 44706479222](https://github.com/jesenzhang/business-platform/actions/runs/44706479222) 为 `main` push、attempt 1、`completed / success`，`headSha` 与上述代码基线一致。十个配置作业均为 success。

| 作业 | 证据 |
| --- | --- |
| Format (Rust 1.94.1) | [PASS](https://github.com/jesenzhang/business-platform/actions/runs/44706479222/job/136187228108) |
| Check (Rust 1.94.1) | [PASS](https://github.com/jesenzhang/business-platform/actions/runs/44706479222/job/136187228166) |
| Clippy (Rust 1.94.1) | [PASS](https://github.com/jesenzhang/business-platform/actions/runs/44706479222/job/136187229088) |
| Unit tests | [PASS](https://github.com/jesenzhang/business-platform/actions/runs/44706479222/job/136187228235) |
| Architecture Fitness | [PASS](https://github.com/jesenzhang/business-platform/actions/runs/44706479222/job/136187228086) |
| Security scanning (cargo-audit, gitleaks, trivy) | [PASS](https://github.com/jesenzhang/business-platform/actions/runs/44706479222/job/136187228080) |
| PostgreSQL + MinIO + E2E contracts | [PASS](https://github.com/jesenzhang/business-platform/actions/runs/44706479222/job/136187228126) |
| CLI and MCP contracts | [PASS](https://github.com/jesenzhang/business-platform/actions/runs/44706479222/job/136187228368) |
| Frontend checks | [PASS](https://github.com/jesenzhang/business-platform/actions/runs/44706479222/job/136187227889) |
| Frontend Playwright smoke | [PASS](https://github.com/jesenzhang/business-platform/actions/runs/44706479222/job/136187228194) |

[失败 run 44310190041](https://github.com/jesenzhang/business-platform/actions/runs/44310190041) 的容器和审计作业是历史基线。CI 证据属于既有主干能力。PLAN-0017 业务候选须另取 CI 证据。

### 当前安全审计复核

同日重跑严格审计，主干锁文件中的 `url 2.5.8` 命中新发布的 [RUSTSEC-2026-0592](https://rustsec.org/advisories/RUSTSEC-2026-0592.html)，`pin-project-lite 0.2.18` 已撤回。历史十项结果仍有效，Gate-0 的实际准入因当前发现重新标为 **BLOCKED**。

最小安全修复候选 `e9e5081e9f27d847a38ac7cf19152e88455c2e36` 只更新锁文件中的 `url 2.5.9`、其要求的 `form_urlencoded 1.2.3` 和 `pin-project-lite 0.2.19`。本地严格审计和独立代码评审通过。评审核对了 Cargo 官方索引中的三个包校验和、MSRV、锁定依赖解析和原有审计 ignore。

[手动触发的候选 CI 47254039983](https://github.com/jesenzhang/business-platform/actions/runs/47254039983) 的严格审计通过，Gitleaks 全 refs 历史扫描在不属于候选祖先的 PLAN-0014 分支证据中报五项检测，Trivy 跳过。常规 [PR #25](https://github.com/jesenzhang/business-platform/pull/25) 的 [PR CI 47254578930](https://github.com/jesenzhang/business-platform/actions/runs/47254578930) 安全扫描已通过，扫描配置和豁免保持原值。Gate-0 关闭条件为修复进入主干后核实其固定 SHA 的全部 CI 作业。

PR #25 十项 CI 全部通过后，以匹配独立评审的 head SHA 合入。合入后的 `origin/main` 为 `00c0ab53f2d4439a67bc86d998de5f5541262124`。相对观测起点的唯一内容变化为 `Cargo.lock` 上的三个补丁版本，分支处置建议仍适用。[新主干 CI 47255857911](https://github.com/jesenzhang/business-platform/actions/runs/47255857911) 状态为 `completed / success`，十项全部通过，Gate-0 PASS。

**2026-12-09 复核**。远端主干仍为 `00c0ab53f2d4439a67bc86d998de5f5541262124`，最近一次主干 CI 仍为上述十项成功。使用当前 RustSec 数据库严格扫描该提交的锁文件，发现 `serde_json 1.0.154` 命中 RUSTSEC-2026-0649、0650、0659，`serde`、`serde_core` 和 `serde_derive 1.0.229` 已撤回。候选分支已使用 `serde_json 1.0.157` 与三个 `1.0.230` 补丁版本，固定提交安全 CI 通过。主干最小锁文件补丁通过独立复审和十项候选 CI，经用户授权从 [PR #30](https://github.com/jesenzhang/business-platform/pull/30) 合入为 `87a65ae219eca91c53538bfdb7ecdbec10f68a70`。合入后严格审计与[固定主干 CI 十项](https://github.com/jesenzhang/business-platform/actions/runs/48254195599)通过，Gate-0 恢复 **PASS**。 [候选安全作业](https://github.com/jesenzhang/business-platform/actions/runs/48204984816/job/147966500922)


## 分支与 PR 处置

| 对象 | 实际差异和建议 |
| --- | --- |
| [PR #20](https://github.com/jesenzhang/business-platform/pull/20) | OPEN，`86316de`。三点差异 901 个文件、72 个主干未含 commit。固定 [PR CI](https://github.com/jesenzhang/business-platform/actions/runs/44480044968) 的 Unit 和 PostgreSQL + MinIO + E2E 失败。保留审查历史，针对当前主干逐项迁移安全与正确性成果。详见 [PLAN-0014 迁移矩阵](2026-12-04-PLAN-0014-MIGRATION-MATRIX.md)。 |
| [PR #19](https://github.com/jesenzhang/business-platform/pull/19) | OPEN，`698a8d5`。三点差异 6 个文件，均为文档。其 PLAN-0016 编号与 Astryx 归档冲突。将合同列表、关联修订和审阅/Apply 的依赖作为 PLAN-0017 S5 输入。Web Office 编辑技术评估可随来源保留，S5 以主干 Astryx 和可授权内容读取/预览为准。建议用 PLAN-0017 替代此 PR，待替代链接可用后由维护者关闭。 |
| [PR #13](https://github.com/jesenzhang/business-platform/pull/13) | OPEN，`c7223b4`。主干 `01bc54a` 已吸收 Ever Gauzy 专篇，逐端对比仅差文件尾换行。综合研究与参考索引已登记同一参考 SHA 和边界，主干继续扩展。建议记录 `01bc54a` 后关闭已吸收的 PR。 |
| 已合并 PR 的 refs、历史交付和已归档 C 项目 | 保留为可追溯历史。新的业务工作分支从核实的主干开始。 |

### 冲突检查

- ADR：PR #20 的 `ADR-0027-processing-pipeline-version-pinning` 与主干 Accepted Astryx ADR 同号。它与分支 0028/0029 均为分支提案。重新评审时保留关系并分配不冲突编号，主干索引用 Accepted Astryx 决策。[已关闭 PR #4](https://github.com/jesenzhang/business-platform/pull/4/files) 的平台分析 ADR-0013 与主干 Runtime Audit ADR-0013 是历史同号，保留关闭记录。
- 迁移：权威 PostgreSQL 目录为 `migrations/`，最高为 `019_identity_authorization_foundation.sql`。PR #20 保留这组历史，增加 Document SQLite 目录的 006 和离线 module catalog；后者需区分 catalog/ledger，Processing SQLite 的 006 属于另一个既有目录。移植先核对各 catalog 的编号、运行拓扑和 SHA-256 清单，所有历史文件保持原字节。
- CI：主干使用固定 `openebs/minio` 镜像与已经验证的十作业配置。PR #20 的 S3 与工具证据作业移植需要重新验证，保留当前扫描规则。
- 依赖：PR #20 的树仍是 SQLx 0.8、Reqwest 0.12、SHA-2 0.10、Base64 0.22，含已关闭的 SQLite 风险 ignore。逐项移植须在最新主干依赖下编译并跑 Security 作业。

## PLAN-0018 独立归档审查

**CHANGES REQUIRED，归档 BLOCKED**。独立 reviewer 核对实现合并 `400c467b203ce6fdc30365ac14d6e0d389a16898` 与本次主干固定 SHA。既有 2026-11-20 PASS WITH COMMENTS 审阅的是计划稿。实现已集成，SQLite 风险接受已关闭。

| 关闭项 | 核查 |
| --- | --- |
| 审计、bundled SQLite、完整 CI | PASS。合并 SHA [CI 44689562232](https://github.com/jesenzhang/business-platform/actions/runs/44689562232) 十项成功，审计配置仅保留既有 0071/0543。当前锁文件为 `libsqlite3-sys 0.40.0`，Cargo features 验证启用了 bundled。 |
| 并发与恢复 | PASS（固定 SHA CI）。历史迁移和校验清单未变，SQLite 仍显式 `BEGIN IMMEDIATE`，真实 PostgreSQL/MinIO、SQLite 并发和 Worker 进程恢复均有 CI 覆盖。 |
| 动态 SQL 处置 | 部分满足。64 处 `AssertSqlSafe` 和两处静态类型修正均有本地理由注释且工作区编译通过。缺逐处测试映射及 §5/§7 三项承诺的具名门禁。 |
| 独立归档接受 | BLOCKED。§6 的 worker claim/SQLite 写性能同条件对比 NOT RUN。PR #21 的 GitHub review 无独立实现验收记录。 |

关闭条件为补齐 66 处处置到测试的映射、验证动态 SQL 理由和输入来源、SQLx 两 crate 同版本、SQLite 单写事务的具名门禁与负例。补齐性能基准或取得明确延期接受之后，交独立 reviewer 复核固定候选 SHA，再迁入 archive。此项与 PLAN-0017 独立推进。本次 S0 未在本地重跑该历史实现的基础设施测试。

2026-12-07 更新。静态候选 `67a2b6a0cf9de4ce3bedbfd62dd27bfd0cf744a8`（树 `0cfed22a64073a8e40f05f7d8f996f73890ab776`）已提交到本地独立分支 `codex/plan-0018-archive-closure`。覆盖 66 处历史代码、三项具名门禁及解析器回归。独立复审的两轮缺陷由 worker 修复，最终固定树的全源码静态扫描及正反例 **PASS**。历史性能同条件对比与具名缺失分支的直接运行证据仍为 **NOT RUN**，归档 **BLOCKED**。

## 附录：远端快照

`git ls-remote --heads origin`：

```text
f09d2a5012627ab2219f309a2d9c1c4eacfe11f4 archive/plan-0009-completed-f09d2a5
d79bfb2030b2b37da50ed773d65102b4eecdef75 codex/adr-0024-identity-boundary
ad35c3c172cf19c97366c38ae8340852f3b6365c codex/business-module-isolation-semantic-contract
6ae248b030c5700ec860312715f76aedb9aff89d codex/ci-supplychain-event-note
2a970f76635018380d2f0c82ef9d1dcbe3acd4b4 codex/deps-reqwest-013
f35fb7fd2cc1116bb9abcb664936f12f6b6b2a1d codex/deps-routine-refresh
3f60f9d600ecf7ab5ef737571bebf5dadf9228bc codex/deps-sha2-base64
014a20e94ecbd518fc0686848209737ccbf02d2e codex/docs-sync-v0.1-closeout
ad35c3c172cf19c97366c38ae8340852f3b6365c codex/plan-0010-clean-candidate
77759aebeac21ebb1bc9fddeb305872e2f3939e9 codex/plan-0012-archive
d38a3ad5589e6b34a8bdff31e77868e7b444daba codex/plan-0012-release-closure
0a052447e9c593bbd8f868e77814d1a4159cf0fb codex/plan-0012-release-hardening
9e73a75af366523b6ea3e480a008e38598f404be codex/plan-0012-slice-c-staging
9c227d24907d229844ebea776a957d38d4e1f1b4 codex/plan-0014-wave5a-local-release-pilot
31f9a166d17c349b21a783f124954493f26fdbfa codex/plan-0018-sqlx09-impl
86316de2bc57fa43e5703770cf5db3a57832bd43 codex/plan0014-wave5b-s1-cleanup-boundary
f20db49fb107ab5a05067da6c2787ec89d0b7e9d docs/2026-09-18-roadmap-identity-contract
c7223b41b7c5a5e653db9d0562b32bba84288c24 docs/ever-gauzy-reference-analysis
439b0471185c6da7fe709cc07bfddb45577a5613 docs/execution-sandbox-boundary-2026-09-24
c83bf3bb101e692575be29076ee83ff9f0694415 docs/rustfs-object-storage-evaluation
a5069a0ca9fe746f0c9f2bb0467e6e899f0fa3dc docs/twenty-tier1-reference-and-app-packaging-plan
698a8d5ae571d8e0801d181d41cbee69f327f2b3 docs/web-office-preliminary-research-20261008
cbd0976b42e720bc03da4dcdebd160dc29faf4e3 feat/PLAN-0013-identity-authorization-foundation
881f3aa754acd73ab10ddbf1d146734dba13a3ac feat/PLAN-0014-wave1-iam-policy-reference-conformance
976611e3c105b937487815f7cef8ad9be236cb7f feat/frontend-astryx-adoption-20261118
15a2917dddf46fbd309603ef57b1309b0e86923d main
```

`gh pr list --state all`，列为编号、状态、head ref、head SHA、merge SHA：

```text
1 MERGED agent/project-docs-and-standards 1d5bba645c5efb0fcbe23e6fe7fe9db04629fa64 696acfb679506e3871213154ee0bc5f49a8dae7f
2 MERGED docs/ddd-backend-architecture 1c6c2e27360041697ccd2da4203533f8daf89527 15c6eb2aefb79bb392f7831988a1334180467931
3 MERGED feat/PLAN-0001-foundation-hardening b39462e4f9786fdec44d01353d0f2118a0513f62 64dbf8b4157c1bfde2f2b319f4657321b2f52f6b
4 CLOSED docs/ADR-0013-native-data-platform 48fc1061ee623d90e1e39e8dbfb95704f1036a7a -
5 MERGED docs/ADR-0017-native-analytics-visualization a3f78a7d6e1a745d30cd0e6cf257a870fc95aa58 a3f78a7d6e1a745d30cd0e6cf257a870fc95aa58
6 MERGED docs/ADR-0019-enterprise-business-domain-architecture ad1d0f997257106889b4d39e543e5eca20d04674 ad1d0f997257106889b4d39e543e5eca20d04674
7 MERGED codex/business-module-isolation-semantic-contract ad35c3c172cf19c97366c38ae8340852f3b6365c ad35c3c172cf19c97366c38ae8340852f3b6365c
8 MERGED codex/plan-0012-release-hardening 0a052447e9c593bbd8f868e77814d1a4159cf0fb 899dd3c218384fc2ccc49bab0c96e2cf1a3bb1bd
9 MERGED codex/plan-0012-release-closure d38a3ad5589e6b34a8bdff31e77868e7b444daba eb624511a2701f04a84575e40927688aff565d87
10 MERGED codex/plan-0012-slice-c-staging 9e73a75af366523b6ea3e480a008e38598f404be 23836516fd293a7325ab4dbaf1e768a42f48639c
11 MERGED codex/plan-0012-archive 77759aebeac21ebb1bc9fddeb305872e2f3939e9 f99c235e5c6550a8c48da81a9a394e41f2c65dde
12 MERGED codex/adr-0024-identity-boundary d79bfb2030b2b37da50ed773d65102b4eecdef75 78c5a8c0debda8b3a99100f3faf28c4e76a4ea8e
13 OPEN docs/ever-gauzy-reference-analysis c7223b41b7c5a5e653db9d0562b32bba84288c24 -
14 MERGED codex/docs-sync-v0.1-closeout 014a20e94ecbd518fc0686848209737ccbf02d2e 732ee1d54b0b7d88186e522416b162b5806d4ef4
15 MERGED codex/ci-supplychain-event-note 6ae248b030c5700ec860312715f76aedb9aff89d b9eadf8f1b2b46c88f40f2defc88ffcb8bdb0b34
16 MERGED docs/2026-09-18-roadmap-identity-contract f20db49fb107ab5a05067da6c2787ec89d0b7e9d a72ec6d2ac832e5bdb10bf5547a5e99fbbcb39bb
17 MERGED feat/PLAN-0013-identity-authorization-foundation cbd0976b42e720bc03da4dcdebd160dc29faf4e3 d3a919691b5e7b1de6342b08b83e0fbcd2aa54a9
18 MERGED docs/execution-sandbox-boundary-2026-09-24 439b0471185c6da7fe709cc07bfddb45577a5613 505d2039f5ba46f0d3023e3eaa31fb7891fd6580
19 OPEN docs/web-office-preliminary-research-20261008 698a8d5ae571d8e0801d181d41cbee69f327f2b3 -
20 OPEN codex/plan0014-wave5b-s1-cleanup-boundary 86316de2bc57fa43e5703770cf5db3a57832bd43 -
21 MERGED codex/plan-0018-sqlx09-impl 31f9a166d17c349b21a783f124954493f26fdbfa 400c467b203ce6fdc30365ac14d6e0d389a16898
22 MERGED codex/deps-routine-refresh f35fb7fd2cc1116bb9abcb664936f12f6b6b2a1d f9828e52ee70b3a6476ab83e324d161737b43c9c
23 MERGED codex/deps-reqwest-013 2a970f76635018380d2f0c82ef9d1dcbe3acd4b4 ede060951475714e79ac250ba5312cf6711f5c75
24 MERGED codex/deps-sha2-base64 3f60f9d600ecf7ab5ef737571bebf5dadf9228bc 23a20cf3209f16935f7fdcc98e09f203deaec71d
```
