# ADR-0030 合同来源控制与候选应用权限

> 状态：Proposed，随 PLAN-0017 S1 固定 SHA 联合评审。
> 日期：2026-12-04
> 权威输入：ADR-0010/0011/0012/0013/0019/0022/0024，Security Architecture、Data Ownership and Consistency、API and Event Contract Standard

## 上下文

合同正式版本引用明确 Document Revision 与 Candidate Evidence。当前 Document/DI 的公开入口按租户校验。合同资源范围还需要防止同租户内通过早期文档、处理和外部访问入口读取受保护资料。候选被人工审阅后，Contract 仍须验证最新来源和执行主体权限。

## 决策

- Document Owner 持久化权限所需的不可变合同 ResourceRef。Contract 仅可从 Document Owner 引用受当前合同保护且同租户的修订。受管内容与历史预览均需 Document 和 Contract 联合授权，适用于通用及合同端点、CLI/MCP、总览和审计读路径；在查询分页与聚合之前约束公开结果。普通历史文档按既有协议处理。受管标记作为已有业务引用 purge 保护的输入。
- DI 保存候选、证据、审阅决定和受管源的最新处理序号。Apply 的来源为最新成功且已接受的明确 DI 审阅和当前 DM 修订。Contract 的 Apply / Sign 均使用 Prepare、Preview、Confirm、Execute，受主体、作用域、风险与影响、来源、期望版本、nonce、追踪信息和时限约束。角色由 PLAN-0013 管理，显式的 `contract.sign` 授权允许记录既成签署。
- Identity、Organization、Policy、DM 与 DI 使用 Owner 的版本栅栏提供一致的最后准入视图。决定绑定授权有效期。Contract 本地事务提交 CAS、正式版本、确认消费、幂等记录、审计和 Outbox，同时拒绝已过期的授权或准备单。按 v1 契约测试交错撤权、来源修订推进、串租户或同租户越权、审阅失效、旧合同版本、已签保护及保留规则。

## 后果与替代方案

对受管文档的访问需要跨 Owner 读和授权，默认拒绝且旧入口必须有回归覆盖。使用同步应用用例和局部版本栅栏减少跨上下文协调，写事务由各自 Owner 独立完成。Outbox 保证逻辑事件唯一，允许可靠重投。保留已签版本及其来源。验收以 [Gate-1 实施契约](../plans/current/contract-v1-spec.md) 的范围、性能与测试为准。
