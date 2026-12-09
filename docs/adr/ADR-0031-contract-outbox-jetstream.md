# ADR-0031 合同 Outbox 发布到 JetStream

> 状态：Accepted，2026-12-09。固定候选 `9ec4dd126c2bcbda3a7ebd12785c910fe38b1a97` 的恢复、TLS 与主题权限已通过独立复审。 [验收证据](../reports/2026-12-08-PLAN-0017-S6-ACCEPTANCE.md)
> 关联：ADR-0022、ADR-0030、PLAN-0017 S6

## 决策

- Contract 与 PostgreSQL Outbox 保持原事务边界。现有 `business-worker` 在显式配置后使用原 PostgreSQL 池领取 `aggregate_type = contract` 的事件。Document 和其他上下文保留各自发布范围。
- JetStream 流为 `BUSINESS_CONTRACT_V1`，主题为 `business.contract.events.v1`。消息正文使用已提交的 `ContractEventV1` 信封。流由部署方预配置，应用不创建或修改流。
- 发布以原 `event_id` 作为 `Nats-Msg-Id`，并指定期望流。收到该流的持久化确认后，Worker 才使用原 claim token 和版本记录成功。未获确认则按已有策略退避，进程中断后由替代 Worker 回收过期租约。
- 投递为至少一次。流配置 10 分钟消息去重窗口，消费者使用 `InboxIdempotency` 将按 `event_id` 的幂等与业务效果放在同一事务内，覆盖去重窗口外重投，并按聚合版本处理乱序。
- 主题承载跨租户 Confidential 事件，仅向受信平台消费者开放。发布者使用专有服务凭据和主题 ACL。生产及非回环连接强制使用 TLS 和专有用户名、密码。隔离的开发实例仅在数字回环地址允许无凭据运行。Worker 的发布诊断只记录稳定错误类别及事件 ID。

## 运行与回滚

部署方先配置文件持久化流、主题 ACL、去重窗口和留存策略，再为 PostgreSQL Worker 设置 `BUSINESS_WORKER__CONTRACT_OUTBOX__URL` 、`BUSINESS_WORKER__CONTRACT_OUTBOX__USERNAME` 和 `BUSINESS_WORKER__CONTRACT_OUTBOX__PASSWORD`。通过 Secret 注入密码并使用受信 CA 校验 broker 身份。发布者仅允许发布到 `business.contract.events.v1` 和 `$JS.API.STREAM.INFO.BUSINESS_CONTRACT_V1`，仅允许订阅 `_INBOX.BP_CONTRACT_PUBLISHER.>`。部署方为消费者配置独立权限。旧候选的 `__TOKEN` 配置已撤回。Worker 领取前核对文件存储、精确主题和最短去重窗口。隔离开发环境可使用回环地址上的临时 broker。Worker 单条领取，数据库租约为 15 秒，发布确认预算为 5 秒。运维通过稳定日志及现有 Outbox 状态检查积压与失败。

移除 Outbox 配置并重启 Worker 可关闭发布，数据库保留待发布事实。恢复发布时保留原事件 ID。既有抽取流程继续运行。
