# PLAN-0017 S5 固定提交审查

固定提交 `f27832b4a9e712735ae43837a90bae3d6eacd478`，基线 `2350b7aeab92118e0d8dc86b262419ac324c1d64`。独立规格与独立规范两项审查均为 **CHANGES REQUIRED**。本地真实 SQLite、API 和 Worker 的 Chromium 成功路径运行通过，覆盖草稿、HTML 文本预览入口、候选审阅、刷新后 Apply 和签署。该路径未覆盖下列复审发现。 [固定提交 CI](https://github.com/jesenzhang/business-platform/actions/runs/47765813864)

| 发现 | 修复工作包与关闭条件 |
| --- | --- |
| P1 已编辑审阅误判为 Accepted，刷新后显示无法完成的 Apply，也缺少重新抽取操作。 | DI 公共 DTO 对受管 Job 提供持久化审阅决定与该审阅是否符合 Apply 前提。前端读取决定和资格，Edited 显示重新抽取。真实 Chromium 写入 Edited 再刷新，确认无 Apply 控件。 |
| P1 同一修订的多个 Job 按创建时间选取，可能显示已过时的候选。 | DI 公共 DTO 提供单调运行序号。前端对精确修订依据序号选取并更新，在服务端确认前保持既有 Owner 校验。测试覆盖创建时间与运行序号反向的两个 Job。 |
| P2 文件选择和版本展开绕开已有 Astryx 组件，Table 滚动区重复进入键盘顺序。 | 使用 FileInput、Collapsible 和 Table 自带滚动区，验证文件上传、历史键盘展开和窄屏列表。 |
| P2 迁移失败可能留下浏览器脚本的端口监听。 | 迁移成功后分配端口，失败路径有界退出，保留真实写入门禁。 |

修复后针对新 SHA 执行两路复审、真实 Chromium 写入测试和完整 CI。

## `214b5dd` 复审

固定提交 `214b5dd760885b84265ad75500e7f22402049219` 的规格复审为 **PASS**，规范复审为 **CHANGES REQUIRED**。Astryx 组件和迁移失败的监听清理通过静态复核。 [固定提交 CI](https://github.com/jesenzhang/business-platform/actions/runs/47953218582)

| 发现 | 最小关闭条件 |
| --- | --- |
| P2 持续轮询历史 Job 触发 N+1，查询成本随单文档历史增长。 | 在授权后的精确修订上调用 DI Owner 最新运行查询，每次轮询最多返回单条，保留旧列表接口。测试创建顺序与运行序号相反、错修订和未授权读取。 |
| P2 HTTP Delivery 重复实现 Apply 的审阅资格规则。 | 把共享审阅资格判定移到 DI 业务边界。HTTP 映射资格，正式 Apply 保留实时所有者校验。 |

2026-12-08，严格审计确认 `serde_json 1.0.154` 命中 RUSTSEC-2026-0649 和 RUSTSEC-2026-0650。候选锁文件仅更新 `serde_json` 至 `1.0.157`，本地严格审计通过。两条公告的当前 CI 关闭证据须绑定修复后的固定 SHA。

## `93f2b54` 复审与真实浏览器失败

固定提交 `93f2b544c26880beb7fc609239950de421490282` 的独立规格与独立规范复审均为 **PASS**，严格安全作业通过。真实 Chromium 作业仍为 **FAIL**。浏览器以真实 API 完成草稿、上传、抽取、Edited 后重试及 Accepted 审阅。在刷新详情时，网络追踪记录首次 Detail 无响应，随后两个 Detail 请求收到 Identity 503。上一候选也出现同类 Identity 503。继续检查 SQLite Identity 的取消和事务释放，关闭条件为回归证明连接可重用以及固定 SHA 的完整 Chromium 门禁通过。 [固定提交 CI](https://github.com/jesenzhang/business-platform/actions/runs/47953817030)

## `431ef0e` SQLite 取消修复

固定提交 `431ef0ed945c62e98d66d3967eedde7fb4f01a51` 的独立规格与独立规范复审均为 **PASS**。单连接实验中，丢弃持有手工事务的连接后，下一次开启事务失败并报告已有事务。由 SQLx 跟踪的事务在相同条件下回滚，后续事务可以提交。Identity 保留 `BEGIN IMMEDIATE`，新增回归验证未提交用户被回滚且同一池可以继续写入。该 SHA 的十项作业全部成功，含真实 Chromium、PostgreSQL 和 MinIO。S5 阶段 **PASS**。 [固定提交 CI](https://github.com/jesenzhang/business-platform/actions/runs/47954689055)

Linux Chromium 门禁 **PASS**。四张截图覆盖证据审阅、Apply 确认、移动端已签署详情与合同列表。真实写入包括 Edited 审阅后刷新与重新抽取、Accepted 审阅后的刷新、部分字段 Apply 和签署后只读。SQLite Identity 两项专项测试均通过。运行序号专项在 SQLite 与新建 PostgreSQL 测试库均通过。Windows 本轮两次浏览器尝试分别因导航和首个控件等待超时而失败，日志保留。 [CI 截图和浏览器结果](https://github.com/jesenzhang/business-platform/actions/runs/47954689055#artifacts)
