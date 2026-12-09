# PLAN-0017 S4 固定树审查与修复门禁

固定树 `28bde5e2612644dd88b0e4c34eb94f453975a970`，基线 `ab2d0358322e2c4123a494cef30a2928803c3b8f`。规格与规范两项独立静态审查均为 **CHANGES REQUIRED**。审查者未执行数据库和生产 Worker。该固定树为实施检查点。

| 发现 | 最小关闭条件 |
| --- | --- |
| P1 治理扫描使用请求标签作可见性检查，执行适配器实际按 Job ID 查询。宽范围扫描的结果还受不可见行存在与否影响。 | 在 API、应用和适配器统一作用域，按真实 Job 授权历史与当前扫描。宽范围按明确权限判断。真实 SQLite 和 PostgreSQL 验证错误范围无扫描或 Finding 副作用，受限主体在空库与有隐藏对象时得到同一结果。 |
| P1 受管上传在提交前写最终对象，进程中断后没有可恢复的对象记录。 | Document Owner 先登记唯一预约并以数据库时钟到期。元数据、幂等、审计和 Outbox 原子消费有效预约。测试模拟对象写完、元数据未提交，确认 Worker 回收孤立对象并保留已提交修订。 |
| P1 Link 拒绝审计含调用者提供的未验证引用，可能使全租户审计验证失败。 | 保存稳定拒绝事实和追踪，待 Owner 证实后才记录来源。审计按 Document Owner 的精确引用校验，普通逐条审计与全链可见性分别验证。 |
| P1 实栈矩阵遗漏两种成功格式、三个负例、同权限异主体及 Owner 读写交错。 | 真实 Worker 通过六个冻结样本。准备单异主体 Preview 和 Confirm 均返回 404。用真实 Policy 解绑定复现首读后、尾读前与受影响尾读后的三种排序，并验证旧 Document 修订不会提交字段。 |
| P2 普通 `document.created` v1 的受管分支改变字段集合。 | 受管分支发布专用 `document.contract-source.created.v1`，普通事件保留既有形状。Schema 与真实 Outbox 验证。 |
| P2 合同 Path、Query、Multipart 的拒绝可能返回框架默认响应。 | 统一转为 v1 错误封套和追踪，流式大小超限保留 413。 |
| P2 对象读取按未经验证的声明长度分配内存。 | 分配前拒绝越界长度，继续限制实际流大小。回归证明过大声明不会读取内容流。 |

修复独立工作包为治理作用域和受管上传预约。原审查和前一轮 HTTP 证据只适用于已记录的实现范围。阶段通过需要针对修复后固定 SHA 再运行门禁并独立复审。

## `47f865e` 复审与 CI

固定提交 `47f865e34b38725c02ae00edf211a8e02704fd07` 的规范复审确认治理作用域、无效来源拒绝审计和普通事件兼容已关闭，PostgreSQL 预约契约及 SQLite Worker 的对象写完后中断回收均通过。复审结论仍为 **CHANGES REQUIRED**。需补对象重命名前中断、已声明长度超限的错误封套、Document 与 Policy 的验证交错、正式确认进库时角色到期及 CLI/MCP 的真实入口验证。

[固定提交 CI 47758943816](https://github.com/jesenzhang/business-platform/actions/runs/47758943816) 九项通过，真实基础设施作业失败。PLAN-0008 证据用例在准备重试时收到 `LeaseLost`。处理存储的全队列领用会看到前序 S4 夹具留下的待处理 Job。修复让 S4 夹具通过原有取消端口正常结束自己创建的 Job，并断言实际终态。原测试保留，关闭条件为在同一 CI 顺序下重新运行全基础设施作业。 [失败作业](https://github.com/jesenzhang/business-platform/actions/runs/47758943816/job/146428646952)

第二轮本地修复验证通过。真实进程写入中止后回收 LocalStorage 的临时文件，并保留已提交修订和无关文件。受管 HTTP 同时验证声明长度与流式超限的 413、已消费准备单的 Preview 409、六个冻结样本，以及真实 CLI 和 MCP 对同一份文档的允许与拒绝。SQLite 和真实 PostgreSQL 分别验证过 Policy 撤权与 Document 修订推进的三个时序窗口。真实 PostgreSQL 还验证了持久化角色到期后的确认拒绝，版本、凭据、幂等或 Outbox 均无正式变更。全仓编译、严格 Clippy 与 OpenAPI 检查通过。阶段验收仍取决于修复候选的完整 CI 和固定提交独立复审。

## `6d65a97` 阶段验收

固定提交 `6d65a9783f1c022fbc851fcaa35313aeef5ff9e8`，树 `c05da8e79941aeb1612a776ce2ac374f8effd9c1`。独立规格复审与独立规范复审均为 **PASS**。修复后的测试运行顺序通过，真实基础设施作业和其他九项 CI 均成功。S4 通过，S5 前端门禁开放。 [固定提交 CI](https://github.com/jesenzhang/business-platform/actions/runs/47762491217)
