# PLAN-0017 S5 固定提交审查

固定提交 `f27832b4a9e712735ae43837a90bae3d6eacd478`，基线 `2350b7aeab92118e0d8dc86b262419ac324c1d64`。独立规格与独立规范两项审查均为 **CHANGES REQUIRED**。本地真实 SQLite、API 和 Worker 的 Chromium 成功路径运行通过，覆盖草稿、HTML 文本预览入口、候选审阅、刷新后 Apply 和签署。该路径未覆盖下列复审发现。 [固定提交 CI](https://github.com/jesenzhang/business-platform/actions/runs/47765813864)

| 发现 | 修复工作包与关闭条件 |
| --- | --- |
| P1 已编辑审阅误判为 Accepted，刷新后显示无法完成的 Apply，也缺少重新抽取操作。 | DI 公共 DTO 对受管 Job 提供持久化审阅决定与该审阅是否符合 Apply 前提。前端读取决定和资格，Edited 显示重新抽取。真实 Chromium 写入 Edited 再刷新，确认无 Apply 控件。 |
| P1 同一修订的多个 Job 按创建时间选取，可能显示已过时的候选。 | DI 公共 DTO 提供单调运行序号。前端对精确修订依据序号选取并更新，在服务端确认前保持既有 Owner 校验。测试覆盖创建时间与运行序号反向的两个 Job。 |
| P2 文件选择和版本展开绕开已有 Astryx 组件，Table 滚动区重复进入键盘顺序。 | 使用 FileInput、Collapsible 和 Table 自带滚动区，验证文件上传、历史键盘展开和窄屏列表。 |
| P2 迁移失败可能留下浏览器脚本的端口监听。 | 迁移成功后分配端口，失败路径有界退出，保留真实写入门禁。 |

修复后针对新 SHA 执行两路复审、真实 Chromium 写入测试和完整 CI。
