# 合同 v1 固定验收样本

这些合同由项目合成。文件内容使用 UTF-8、LF 和末尾换行。测试装载时先规范化 checkout 的 CRLF，再校验下表 SHA-256，再上传该规范化字节。证据行号包含空行，从 1 开始。

| 样本 | 媒体类型 | SHA-256 | 已知字段与证据 |
| --- | --- | --- | --- |
| [TXT-01](txt-valid.txt) | `text/plain` | `63dff8e54935690dbafc3c800b1b61a67eed9d8f9b363ca88120c9f92159e870` | title `Facility Inspection Agreement` L1，amount `CNY 1200.50` L2，effective_on `2027-01-05` L3，expires_on `2027-06-30` L4。 |
| [TXT-02](txt-missing.txt) | `text/plain` | `665fc01dcd51e564bf7f543787da1dccd8ae6af4a2aa9cba8802db8eb643ae04` | title `Courier Services Agreement` L1，effective_on `2027-02-01` L2。选择 amount 返回 `EVIDENCE_MISSING`，L3 不构成金额。 |
| [MD-01](markdown-valid.md) | `text/markdown` | `5f65911e0ae3378a9aceeac59fd7b2cb79d1b9aa85edbc6397262199b9c29f8e` | title `Equipment Lease Agreement` L1，amount `USD 2400.00` L2，effective_on `2027-03-01` L3，expires_on `2028-02-29` L4。 |
| [MD-02](markdown-conflicting.md) | `text/markdown` | `6cb3a463743fb73ddb8a1da5e0ce247f3daad0895fb6cd90e357f83fe451bb44` | title `Facility Cleaning Agreement` L1，effective_on `2027-04-01` L4，expires_on `2027-06-30` L5。L2/L3 金额冲突，选择 amount 返回 `EVIDENCE_MISSING`。 |
| [JSON-01](json-valid.json) | `application/json` | `6f569e71f8c01b16f93fb44b002d1bb851520c4960acce4163941927abd5690f` | title `Maintenance Services Agreement` L2，amount `EUR 700.25` L3，effective_on `2027-05-01` L4，expires_on `2027-05-31` L5。 |
| [JSON-02](json-missing.json) | `application/json` | `662239895edcc9f8ac995a850da9cae5f8b844d61c99f695d6cc8c27a10b67b1` | title `Site Inspection Agreement` L2，effective_on `2027-03-03` L4。L3 缺币种，选择 amount 返回 `EVIDENCE_MISSING`。 |

## 验收步骤

- 对三个成功样本各创建一个租户内合同，上传并关联准确修订，触发 durable 抽取，核对可选字段和证据。另一有权主体 Accept，执行 Prepare、Preview、Confirm，断言正式快照等于样本预期。用同一幂等键重复执行，断言只生成一个新版本，`contract.version_created.v1` 与 `contract.fields_applied.v1` 各有一个唯一事件 ID，重放不增加记录。每条成功追溯验证到修订哈希、行范围、审阅 ID、actor、event ID 和 trace ID。
- 对三个负样本核对不可选字段，并用伪造字段选择强制触发服务端拒绝。补充源边界为相同 TXT-01 字节标记 PDF、以单字节 `FF` 送 UTF-8、输入比合同预览上限多一字节、输入比 DI 配置上限多一字节。固定扩展场景用 TXT-01：同租户另一合同与另一组织、第二租户、旧候选/同修订重新处理、旧活动修订、撤权与到期、同聚合版本并发、签署和签署后修改、受管资料的跨入口读取与保留。
- 性能样本使用不同合同 ID 复制上述成功样本的正式值，在两个租户各创建 1,000 条合同，50 并发。用至少 50 次同操作预热，随后采样 List、Detail 和各独立 Apply 每类至少 200 个请求，计时包含 HTTP、授权和数据库，Apply 排除准备、抽取和审阅。记录失败、环境和原始时长。基于升序时长和最近秩 p95，门限分别为 300、200 和 500 毫秒。
- S6 分别记录固定 fixture 和已授权真实 Provider 的结果。任何当前未执行场景继续标 NOT RUN 或 BLOCKED。
