# ADR-0030 合同来源控制与候选应用权限

> 状态：Proposed，随 PLAN-0017 S1 固定 SHA 联合评审。
> 日期：2026-12-04
> 权威输入：ADR-0010/0011/0012/0013/0019/0022/0024，Security Architecture、Data Ownership and Consistency、API and Event Contract Standard

## 上下文

合同正式版本引用明确 Document Revision 与 Candidate Evidence。当前 Document/DI 的公开入口按租户校验。合同资源范围还需要防止同租户内通过早期文档、处理和外部访问入口读取受保护资料。候选被人工审阅后，Contract 仍须验证最新来源和执行主体权限。

## 决策

- Document Owner 持久化权限所需的合同 ResourceRef，控制已受管文档在任一公开入口的可见范围和内容读取。Contract 的文档关系和引用只从 Owner 查询生成。受管文档访问须同时通过文档及合同适用权限。普通历史文档继续按既有协议处理。登记关联与预览的新增 v1 路径。
- DI 继续保存候选、证据与审阅决定。Contract 用例以明确的 DI 审阅引用、DM 活跃修订和 Policy 授权作为 Prepare/Confirm 的输入。Contract 本地事务提交正式版本、确认消费、幂等记录、审计和 Outbox。
- 角色由 PLAN-0013 管理，显式的 `contract.sign` 授权负责记录既成签署。保留来源、权限时序、已签保护、兼容行为及拒绝码的可执行负例。

## 后果与替代方案

对受管文档的访问需要跨 Owner 读和授权，默认拒绝且旧入口必须有回归覆盖。使用有界应用用例协调，避免重新引入大范围的工作流、共享事务或可变业务表。永远保存已签版本及其来源。验收以 [Gate-1 实施契约](../plans/current/contract-v1-spec.md) 的范围、性能与测试为准。
