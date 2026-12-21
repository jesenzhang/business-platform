# PLAN-0018 动态 SQL 处置与静态门禁复核

> 整改候选，归档仍 **BLOCKED**。日期 2026-12-05。
> 迁移合并 `400c467b203ce6fdc30365ac14d6e0d389a16898`。整改基线 `00c0ab53f2d4439a67bc86d998de5f5541262124`。

> 2026-12-21 补充记录。下文保留 12 月 5 日候选的原始状态。后续已在 [#32 合并后的主干验证工作区与真实基础设施](https://github.com/jesenzhang/business-platform/actions/runs/50774257433)，并补录[同机性能比较和事务提交复测](../reports/2026-12-21-MAINLINE-CLOSURE.md)。这些结果不回填历史 SHA 的执行状态，也不替代逐项覆盖与独立归档复核。

## 证据范围

迁移合并树包含 64 处 `AssertSqlSafe` 和 2 处静态字符串类型适配。下表按合并树的代码位置登记输入来源、对应测试或缺口。合并 CI 的 `headSha` 已核对，10 项全部成功。测试引用表示可从固定代码追踪的路径。该次执行没有采集语句级覆盖率。 [合并 CI 44689562232](https://github.com/jesenzhang/business-platform/actions/runs/44689562232)

## 历史测试索引

| 编号 | 可追溯测试与证据边界 |
| --- | --- |
| M1 | `migration::migration_test::sqlite_processing_catalog_is_independent_from_document_catalog` 检查安装、重启与目录隔离。IAM SQLite `status` 的三个 ledger 读取未定位到 CLI 端到端调用，直接验证 **NOT RUN**。 |
| R1 | Inventory、Stage 3 target 快照与 Stage 4 恢复有历史演练。合并 CI 的 rehearsal 单元测试覆盖输入、证据校验和模拟。三个真实数据路径针对迁移 SHA **NOT RUN**。 [PLAN-0009 Stage 5 历史证据](../reports/C-LEGACY-MIGRATION-REHEARSAL-VERIFICATION-REPORT.md) |
| P1 | `business-worker::postgres_minio_processing::postgres_minio_processing_adapter_round_trip` 真 PostgreSQL + MinIO，直接调用 `claim_ai_task_for_test` 后继续 AI 流程。 |
| P2 | `document-processing-postgres::contracts::postgres_processing_revision_one_uow_is_atomic_and_replayable` 从 `claim_next_ai_task` 进入 AI claim 并完成候选与审阅。`postgres_processing_contract_claims_and_restarts` 验证重启恢复。 |
| P3 | `document-processing-postgres::contracts::postgres_processing_contract_reclaims_expired_ai_task` 真 PostgreSQL 回收过期 AI lease，验证清空 lease 并回到 queued。 |
| S1 | `document-processing-sqlite::revision1::revision_one_uow_commits_fixed_pipeline_and_review_atomically` 与 `contracts::create_replay_claim_and_tenant_scoped_query_are_durable` 验证 SQLite 本地 pipeline、重放与租户限定。 |
| S2 | `migration::migration_test::sqlite_processing_catalog_is_independent_from_document_catalog` 与 `governance-worker::sqlite_governance::sqlite_scan_and_requeue_repair_are_durable` 执行 SQLite `run_migrations`。未定位到缺列触发两处动态 `ALTER TABLE` 的已执行 fixture，分支 **NOT RUN**。 |
| S3 | SQLite 与 PostgreSQL 现有 Job/AI claim、reclaim 流程参考 S1、P2 和 P3。未定位到固定提交对 SQLite separate-AI claim、AI completion 或回收 SQL 的直接 adapter 证据，逐处 **NOT RUN**。 |
| D1 | `document-sqlite::concurrency::concurrent_same_key_is_one_create_and_nine_replays` 与 `concurrent_different_fingerprints_have_one_conflict_and_one_side_effect` 直接执行白名单表计数并检查副作用恰好一次。 |
| I1 | `identity-{sqlite,postgres}::contract` 调用 `verify_identity_contract`，`verify_resolve` 覆盖 issuer/subject 链接、用户及已有账号冲突。 |
| I2 | 同一契约的 `verify_memberships`、`verify_membership_status` 和 `verify_actor_validation` 覆盖租户成员创建、范围、状态更新和同键重放。 |
| I3 | 同一契约的 `verify_listings` 覆盖用户列表两页与租户成员列表首屏。成员列表非空 cursor 分支 **NOT RUN**。 |
| O1 | `organization-{sqlite,postgres}::contract` 调用 `verify_organization_contract`，`verify_unit_creation`、`verify_unit_update_and_move` 和 `verify_listings` 覆盖组织节点写入、重放、层级和范围。 |
| O2 | 同一契约的 `verify_members` 和 `verify_listings` 覆盖成员绑定、重复、撤销及租户查询。 |
| A1 | `policy-{sqlite,postgres}::contract` 调用 `verify_policy_contract`，其中 `verify_roles`、`verify_permissions` 检查角色隔离、权限键校验、空集和上限。 |
| A2 | 同一契约的 `verify_bindings` 覆盖绑定、作用域、重复、撤销及范围查询。`list_bindings` 显式覆盖带用户的筛选。不带用户筛选的调用缺直接 adapter 契约，**NOT RUN**。 |
| G1 | `governance-worker::sqlite_governance::sqlite_scan_and_requeue_repair_are_durable` 用 SQLite 扫描和目标重派修复验证范围读取和事务副作用。 |

## 66 处处置

| # | 固定 SHA 源码 | 函数 | SQL 输入来源 | 测试 |
| --- | --- | --- | --- | --- |
| 01 | [migration/src/main.rs:236](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/apps/migration/src/main.rs#L236) | `run_sqlite_status` | 三个 IAM ledger 名来自本地字面量 tuple。 | M1 · NOT RUN |
| 02 | [plan-0009-rehearsal/src/lib.rs:1016](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/apps/plan-0009-rehearsal/src/lib.rs#L1016) | `futures_table_counts` | 静态 `FORMAL_TABLES` / `INVENTORY_TABLES` 与字面量查询，输入为 `&'static str`。 | R1 · NOT RUN |
| 03 | [plan-0009-rehearsal/src/stage3.rs:380](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/apps/plan-0009-rehearsal/src/stage3.rs#L380) | `count_rows` | Stage 3 的固定表名及字面量表清单。 | R1 · NOT RUN |
| 04 | [plan-0009-rehearsal/src/stage4.rs:1053](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/apps/plan-0009-rehearsal/src/stage4.rs#L1053) | `bounded_count` | 静态 `FORMAL_TABLES` / `INVENTORY_TABLES` 与字面量查询，输入为 `&'static str`。 | R1 · NOT RUN |
| 05 | [document-processing-postgres/src/lib.rs:185](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-processing-postgres/src/lib.rs#L185) | `claim_ai_task_for_test` | Job 或 AI Task 常量投影，ID 与时间绑定。 | P1 |
| 06 | [document-processing-postgres/src/lib.rs:217](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-processing-postgres/src/lib.rs#L217) | `claim_ai_task_for_test` | Job 或 AI Task 常量投影，ID 与时间绑定。 | P1 |
| 07 | [document-processing-postgres/src/lib.rs:1112](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-processing-postgres/src/lib.rs#L1112) | `claim_next` | Job 或 AI Task 常量投影，ID 与时间绑定。 | P2 |
| 08 | [document-processing-postgres/src/lib.rs:1143](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-processing-postgres/src/lib.rs#L1143) | `claim_next` | Job 或 AI Task 常量投影，ID 与时间绑定。 | P2 |
| 09 | [document-processing-postgres/src/lib.rs:1243](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-processing-postgres/src/lib.rs#L1243) | `load_job_for_update` | Job 或 AI Task 常量投影，ID 与时间绑定。 | P2 |
| 10 | [document-processing-postgres/src/lib.rs:1562](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-processing-postgres/src/lib.rs#L1562) | `load_ai_task_for_update` | Job 或 AI Task 常量投影，ID 与时间绑定。 | P2 |
| 11 | [document-processing-postgres/src/lib.rs:2507](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-processing-postgres/src/lib.rs#L2507) | `reclaim_expired_ai_tasks` | Job 或 AI Task 常量投影，ID 与时间绑定。 | P3 |
| 12 | [document-processing-sqlite/src/lib.rs:391](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-processing-sqlite/src/lib.rs#L391) | `ensure_revision1_finding_columns` | 本地 `additions` 的列名及类型字面量 tuple。 | S2 · 动态分支 NOT RUN |
| 13 | [document-processing-sqlite/src/lib.rs:427](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-processing-sqlite/src/lib.rs#L427) | `ensure_audit_columns` | 本地 `additions` 的列名及类型字面量 tuple。 | S2 · 动态分支 NOT RUN |
| 14 | [document-processing-sqlite/src/lib.rs:1502](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-processing-sqlite/src/lib.rs#L1502) | `claim_next` | Job 或 AI Task 常量投影，ID 与时间绑定。 | S3 · NOT RUN |
| 15 | [document-processing-sqlite/src/lib.rs:1537](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-processing-sqlite/src/lib.rs#L1537) | `claim_next` | Job 或 AI Task 常量投影，ID 与时间绑定。 | S3 · NOT RUN |
| 16 | [document-processing-sqlite/src/lib.rs:1685](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-processing-sqlite/src/lib.rs#L1685) | `load_job_for_update` | Job 或 AI Task 常量投影，ID 与时间绑定。 | S1 |
| 17 | [document-processing-sqlite/src/lib.rs:2009](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-processing-sqlite/src/lib.rs#L2009) | `load_ai_task_for_update` | Job 或 AI Task 常量投影，ID 与时间绑定。 | S3 · NOT RUN |
| 18 | [document-processing-sqlite/src/lib.rs:2926](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-processing-sqlite/src/lib.rs#L2926) | `reclaim_expired_jobs` | Job 或 AI Task 常量投影，ID 与时间绑定。 | S3 · NOT RUN |
| 19 | [document-processing-sqlite/src/lib.rs:2994](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-processing-sqlite/src/lib.rs#L2994) | `reclaim_expired_ai_tasks` | Job 或 AI Task 常量投影，ID 与时间绑定。 | S3 · NOT RUN |
| 20 | [document-sqlite/tests/concurrency.rs:119](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-sqlite/tests/concurrency.rs#L119) | `concurrent_same_key_is_one_create_and_nine_replays` | 测试内四张表的字面量清单。 | D1 |
| 21 | [document-sqlite/tests/concurrency.rs:190](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/document-sqlite/tests/concurrency.rs#L190) | `concurrent_different_fingerprints_have_one_conflict_and_one_side_effect` | 测试内四张表的字面量清单。 | D1 |
| 22 | [identity-postgres/src/lib.rs:264](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/identity-postgres/src/lib.rs#L264) | `fetch_user` | 账户、成员或链接常量投影。各项标识、issuer 和 subject 分别绑定。 | I1 |
| 23 | [identity-postgres/src/lib.rs:281](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/identity-postgres/src/lib.rs#L281) | `fetch_membership` | 账户、成员或链接常量投影。各项标识、issuer 和 subject 分别绑定。 | I2 |
| 24 | [identity-postgres/src/lib.rs:297](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/identity-postgres/src/lib.rs#L297) | `fetch_membership_by_id` | 账户、成员或链接常量投影。各项标识、issuer 和 subject 分别绑定。 | I2 |
| 25 | [identity-postgres/src/lib.rs:315](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/identity-postgres/src/lib.rs#L315) | `fetch_link` | 账户、成员或链接常量投影。各项标识、issuer 和 subject 分别绑定。 | I1 |
| 26 | [identity-postgres/src/lib.rs:330](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/identity-postgres/src/lib.rs#L330) | `fetch_link_by_user` | 账户、成员或链接常量投影。各项标识、issuer 和 subject 分别绑定。 | I1 |
| 27 | [identity-postgres/src/lib.rs:1026](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/identity-postgres/src/lib.rs#L1026) | `list_tenant_users` | `select` 与首屏、续页子句由代码固定，cursor 和 limit 绑定。 | I3 |
| 28 | [identity-postgres/src/lib.rs:1109](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/identity-postgres/src/lib.rs#L1109) | `list_memberships` | `select` 与首屏、续页子句由代码固定，cursor 和 limit 绑定。 | I3 |
| 29 | [identity-sqlite/src/lib.rs:354](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/identity-sqlite/src/lib.rs#L354) | `fetch_user` | 账户、成员或链接常量投影。各项标识、issuer 和 subject 分别绑定。 | I1 |
| 30 | [identity-sqlite/src/lib.rs:371](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/identity-sqlite/src/lib.rs#L371) | `fetch_membership` | 账户、成员或链接常量投影。各项标识、issuer 和 subject 分别绑定。 | I2 |
| 31 | [identity-sqlite/src/lib.rs:387](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/identity-sqlite/src/lib.rs#L387) | `fetch_membership_by_id` | 账户、成员或链接常量投影。各项标识、issuer 和 subject 分别绑定。 | I2 |
| 32 | [identity-sqlite/src/lib.rs:405](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/identity-sqlite/src/lib.rs#L405) | `fetch_link` | 账户、成员或链接常量投影。各项标识、issuer 和 subject 分别绑定。 | I1 |
| 33 | [identity-sqlite/src/lib.rs:420](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/identity-sqlite/src/lib.rs#L420) | `fetch_link_by_user` | 账户、成员或链接常量投影。各项标识、issuer 和 subject 分别绑定。 | I1 |
| 34 | [identity-sqlite/src/lib.rs:1148](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/identity-sqlite/src/lib.rs#L1148) | `list_tenant_users` | `select` 与首屏、续页子句由代码固定，cursor 和 limit 绑定。 | I3 |
| 35 | [identity-sqlite/src/lib.rs:1235](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/identity-sqlite/src/lib.rs#L1235) | `list_memberships` | `select` 与首屏、续页子句由代码固定，cursor 和 limit 绑定。 | I3 |
| 36 | [organization-postgres/src/lib.rs:258](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/organization-postgres/src/lib.rs#L258) | `fetch_unit` | 单元或成员常量投影。租户及成员、单元和人员标识分别绑定。 | O1 |
| 37 | [organization-postgres/src/lib.rs:288](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/organization-postgres/src/lib.rs#L288) | `fetch_unit_by_id` | 单元或成员常量投影。租户及成员、单元和人员标识分别绑定。 | O1 |
| 38 | [organization-postgres/src/lib.rs:308](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/organization-postgres/src/lib.rs#L308) | `fetch_membership_by_key` | 单元或成员常量投影。租户及成员、单元和人员标识分别绑定。 | O2 |
| 39 | [organization-postgres/src/lib.rs:325](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/organization-postgres/src/lib.rs#L325) | `fetch_membership_by_id` | 单元或成员常量投影。租户及成员、单元和人员标识分别绑定。 | O2 |
| 40 | [organization-postgres/src/lib.rs:1162](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/organization-postgres/src/lib.rs#L1162) | `list_units` | 单元或成员常量投影。租户及成员、单元和人员标识分别绑定。 | O1 |
| 41 | [organization-postgres/src/lib.rs:1180](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/organization-postgres/src/lib.rs#L1180) | `list_unit_members` | 单元或成员常量投影。租户及成员、单元和人员标识分别绑定。 | O2 |
| 42 | [organization-postgres/src/lib.rs:1203](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/organization-postgres/src/lib.rs#L1203) | `list_user_memberships` | 单元或成员常量投影。租户及成员、单元和人员标识分别绑定。 | O2 |
| 43 | [organization-sqlite/src/lib.rs:352](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/organization-sqlite/src/lib.rs#L352) | `fetch_unit` | 单元或成员常量投影。租户及成员、单元和人员标识分别绑定。 | O1 |
| 44 | [organization-sqlite/src/lib.rs:382](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/organization-sqlite/src/lib.rs#L382) | `fetch_unit_by_id` | 单元或成员常量投影。租户及成员、单元和人员标识分别绑定。 | O1 |
| 45 | [organization-sqlite/src/lib.rs:402](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/organization-sqlite/src/lib.rs#L402) | `fetch_membership_by_key` | 单元或成员常量投影。租户及成员、单元和人员标识分别绑定。 | O2 |
| 46 | [organization-sqlite/src/lib.rs:419](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/organization-sqlite/src/lib.rs#L419) | `fetch_membership_by_id` | 单元或成员常量投影。租户及成员、单元和人员标识分别绑定。 | O2 |
| 47 | [organization-sqlite/src/lib.rs:1312](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/organization-sqlite/src/lib.rs#L1312) | `list_units` | 单元或成员常量投影。租户及成员、单元和人员标识分别绑定。 | O1 |
| 48 | [organization-sqlite/src/lib.rs:1330](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/organization-sqlite/src/lib.rs#L1330) | `list_unit_members` | 单元或成员常量投影。租户及成员、单元和人员标识分别绑定。 | O2 |
| 49 | [organization-sqlite/src/lib.rs:1353](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/organization-sqlite/src/lib.rs#L1353) | `list_user_memberships` | 单元或成员常量投影。租户及成员、单元和人员标识分别绑定。 | O2 |
| 50 | [policy-postgres/src/lib.rs:367](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/policy-postgres/src/lib.rs#L367) | `fetch_visible_role` | 角色或绑定常量投影。租户、角色、用户、作用域及版本条件分别绑定。 | A1 |
| 51 | [policy-postgres/src/lib.rs:395](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/policy-postgres/src/lib.rs#L395) | `fetch_binding` | 角色或绑定常量投影。租户、角色、用户、作用域及版本条件分别绑定。 | A2 |
| 52 | [policy-postgres/src/lib.rs:814](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/policy-postgres/src/lib.rs#L814) | `set_role_permissions_tx` | `MAX_ROLE_PERMISSIONS` 限定生成的 `$N` 或 `?N` 占位数量，权限键逐项绑定。 | A1 |
| 53 | [policy-postgres/src/lib.rs:941](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/policy-postgres/src/lib.rs#L941) | `bind_role_tx` | 角色或绑定常量投影。租户、角色、用户、作用域及版本条件分别绑定。 | A2 |
| 54 | [policy-postgres/src/lib.rs:1290](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/policy-postgres/src/lib.rs#L1290) | `list_roles` | 角色或绑定常量投影。租户、角色、用户、作用域及版本条件分别绑定。 | A1 |
| 55 | [policy-postgres/src/lib.rs:1325](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/policy-postgres/src/lib.rs#L1325) | `list_bindings_for_user` | 角色或绑定常量投影。租户、角色、用户、作用域及版本条件分别绑定。 | A2 |
| 56 | [policy-postgres/src/lib.rs:1343](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/policy-postgres/src/lib.rs#L1343) | `list_active_bindings_for_role` | 角色或绑定常量投影。租户、角色、用户、作用域及版本条件分别绑定。 | A2 |
| 57 | [policy-postgres/src/lib.rs:1386](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/policy-postgres/src/lib.rs#L1386) | `list_bindings` | `BINDING_COLUMNS` 和可选 user 谓词由代码决定，tenant 与 user 绑定。 | A2 |
| 58 | [policy-sqlite/src/lib.rs:453](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/policy-sqlite/src/lib.rs#L453) | `fetch_visible_role` | 角色或绑定常量投影。租户、角色、用户、作用域及版本条件分别绑定。 | A1 |
| 59 | [policy-sqlite/src/lib.rs:481](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/policy-sqlite/src/lib.rs#L481) | `fetch_binding` | 角色或绑定常量投影。租户、角色、用户、作用域及版本条件分别绑定。 | A2 |
| 60 | [policy-sqlite/src/lib.rs:879](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/policy-sqlite/src/lib.rs#L879) | `set_role_permissions_tx` | `MAX_ROLE_PERMISSIONS` 限定生成的 `$N` 或 `?N` 占位数量，权限键逐项绑定。 | A1 |
| 61 | [policy-sqlite/src/lib.rs:1005](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/policy-sqlite/src/lib.rs#L1005) | `bind_role_tx` | 角色或绑定常量投影。租户、角色、用户、作用域及版本条件分别绑定。 | A2 |
| 62 | [policy-sqlite/src/lib.rs:1385](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/policy-sqlite/src/lib.rs#L1385) | `list_roles` | 角色或绑定常量投影。租户、角色、用户、作用域及版本条件分别绑定。 | A1 |
| 63 | [policy-sqlite/src/lib.rs:1420](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/policy-sqlite/src/lib.rs#L1420) | `list_bindings_for_user` | 角色或绑定常量投影。租户、角色、用户、作用域及版本条件分别绑定。 | A2 |
| 64 | [policy-sqlite/src/lib.rs:1438](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/policy-sqlite/src/lib.rs#L1438) | `list_active_bindings_for_role` | 角色或绑定常量投影。租户、角色、用户、作用域及版本条件分别绑定。 | A2 |
| 65 | [policy-sqlite/src/lib.rs:1480](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/policy-sqlite/src/lib.rs#L1480) | `list_bindings` | `BINDING_COLUMNS` 和可选 user 谓词由代码决定，tenant 与 user 绑定。 | A2 |
| 66 | [runtime-governance-sqlite/src/lib.rs:221](https://github.com/jesenzhang/business-platform/blob/400c467b203ce6fdc30365ac14d6e0d389a16898/crates/runtime-governance-sqlite/src/lib.rs#L221) | `snapshots` | 静态基查询和固定 tenant/job 谓词。租户及资源值绑定。 | G1 |

## 三项静态门禁

`scripts/check-architecture.ps1` 组合下列检查并执行静态正反例。

- 依赖同版本。读取 `Cargo.lock` 和 Cargo 拓扑中的工作区声明，校验 SQLx facade 与 `sqlx-core` 各自只有一个解析版本且均使用同一个精确版本。
- 动态 SQL 理由。扫描工作区 Rust 的 `AssertSqlSafe` 调用、相邻 `SQL-SAFE` 理由和可直接识别的 `format!` 数据来源。规则覆盖相邻局部格式化、有限历史清单与生成的参数占位符。复杂的跨语句、跨函数构造仍需按上表逐处源审查及契约。全程序数据流判断仍由代码审查和契约提供。
- SQLite 单写者。`document-processing-sqlite` 的运行路径须显式使用 `BEGIN IMMEDIATE`。历史 001–008 的八个启动期目录升级在固定 `run_migrations` 分支原样保留，一版仅允许原有一次。增加 deferred 事务、降级原有 writer helper 或改成字面量 `BEGIN DEFERRED` 触发失败。

本地隔离工作树执行完整 Architecture Fitness 脚本退出 0。依赖版本、动态 SQL、SQLite 写事务、静态正反例、既有 Cargo 架构检查与 OpenAPI 契约均为 PASS。

## 归档关闭条件

逐项补齐上表的直接运行证据。SQLite 旧 schema 缺列路径执行实际 `ALTER TABLE` 并重复启动，检查目录和行保持一致。对新旧 worker claim 和 SQLite 写入，使用同一数据、并发和运行环境记录对比值，或由 Owner 明确接受延期。真实 C 系统的历史样本保持现有只读演练边界，定点测试可用合成演练库复现。通过独立审核的固定候选再决定归档。

本整改包的迁移前后性能对比、完整工作区 Rust 测试及修复 SHA 的真实基础设施 CI 为 **NOT RUN**。历史合并 CI 的证据保留原有效范围。
