# ADR-0030 合同来源控制与候选应用权限

> 状态：Accepted，PLAN-0017 Gate-1 架构及范围复审于 `20e0163148475c38b6cec4d2961766fdfe647113` 通过。[评审记录](../reviews/2026-12-04-plan0017-activation-review.md)
> 日期：2026-12-04
> 权威输入：ADR-0010/0011/0012/0013/0019/0022/0024，Security Architecture、Data Ownership and Consistency、API and Event Contract Standard

## 上下文

合同正式版本引用明确 Document Revision 与 Candidate Evidence。当前 Document/DI 的公开入口按租户校验。合同资源范围还需要防止同租户内通过早期文档、处理和外部访问入口读取受保护资料。候选被人工审阅后，Contract 仍须验证最新来源和执行主体权限。

## 决策

- Document Owner 持久化权限所需的不可变合同 ResourceRef。Contract 仅可从 Document Owner 引用受当前合同保护且同租户的修订。受管内容与历史预览均需 Document 和 Contract 联合授权，适用于通用及合同端点、CLI/MCP、总览和审计读路径。在查询分页与聚合之前约束公开结果。`contract.read` 允许查看正式字段与版本。对应来源未获 Document/DI 读取授权或不可解析时，合同读模型省略其出处标识，并用同样的结果形状避免暴露来源是否存在。普通历史文档按既有协议处理。受管标记作为已有业务引用 purge 保护的输入。
- Document Owner 在对象写入前预约唯一修订键并记录数据库到期时间。只有仍有效的预约可在 Document 元数据、审计、Outbox 和幂等结果的同一本地事务内完成。Worker 回收已到期且未形成正式修订的预约，删除失败时保留预约以重试。受管创建使用独立的 `document.contract-source.created.v1`，仅发布三个引用字段。
- DI 保存候选、证据、审阅决定和受管源的最新处理序号。Apply 的来源为最新成功且已接受的明确 DI 审阅和当前 DM 修订。签署使用 Contract 快照已封存的出处与当前 DM 修订，DI 状态与 Worker 可用性不参与签署。Contract 的 Apply / Sign 均使用 Prepare、Preview、Confirm、Execute，受主体、作用域、风险与影响、来源、期望版本、nonce、追踪信息和时限约束。角色由 PLAN-0013 管理，显式的 `contract.sign` 授权允许记录既成签署。
- Identity、Organization、Policy、DM 和适用于 Apply 的 DI 使用各 Owner 的版本栅栏。全部尾读与首读匹配后，暂定时间才成为有效准入点。任何可观察的版本变化均拒绝。发生在有效准入点之后且未被尾读观察到的变更按后续操作排序。决定绑定授权有效期。Contract 本地事务提交 CAS、正式版本、确认消费、幂等记录、审计和 Outbox，同时拒绝已过期的授权或准备单。按 v1 契约测试交错撤权、来源修订推进、跨租户或同租户越权、审阅失效、旧合同版本、已签保护及保留规则。

## 后果与替代方案

对受管文档的访问需要跨 Owner 读和授权，默认拒绝且旧入口必须有回归覆盖。使用同步应用用例和局部版本栅栏减少跨上下文协调，写事务由各自 Owner 独立完成。Outbox 保证逻辑事件唯一，允许可靠重投。保留已签版本及其来源。验收以 [Gate-1 实施契约](../plans/current/contract-v1-spec.md) 的范围、性能与测试为准。
