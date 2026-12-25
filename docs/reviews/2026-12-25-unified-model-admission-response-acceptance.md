# 统一模型准入与响应执行验收

## 结论

设计和实施计划中的核心契约已经实现，模型准入、本地与远程响应来源、公共生命周期、Codex 契约边界和结构门禁均通过验收。当前工作树可以判定为该变更的功能与结构实现完成。

验收不代表真实 Codex 客户端、真实上游、生产 PostgreSQL 或部署环境已经验证。本地响应在 `store=false` 和客户端断开下的独立场景也没有直接用例，结论依据公共分支实现和共享流式测试，验证覆盖仍不完整。

## 依据

- 设计契约：`docs/specs/2026-12-24-unified-model-admission-response-design.md`。
- 实施计划：`docs/plans/2026-12-24-unified-model-admission-response.md`。
- 当前实现将 Chat、Responses 入口保留在 `src/inbound/v1`，模型准入、来源选择、生命周期和远程执行归 `src/service/response`。
- 当前实现将 Codex 请求和工具调用契约归 `src/codec/clients/codex`，业务来源不再读取客户端私有字段或生产测试标记。
- `tests/source_layout` 已增加来源生命周期、Codex 字段、测试标记、入口依赖、旧路径和文件规模门禁。
- 当前日期执行的全仓验证为：`cargo fmt --all -- --check`、严格 Clippy、`cargo test --all-targets --all-features --locked` 和 `git diff --check` 均通过。

## 边界

验收对象是当前服务端工作树中的功能与结构实现，不是发布制品。未构建 Docker 镜像，未运行真实上游协议联调，未使用真实 Codex Desktop 验证客户端私有契约，未对生产数据库执行操作。

当前工作树还包含变更开始前的非本任务改动，例如 `src/outbound/client.rs` 和 `tests/management/provider_sharing/lifecycle.rs`；这些文件不属于本设计验收范围。文档目录迁移、既有评审和本任务验收文档也不计入响应实现。

`crates/protocol` 子模块保持 `db0d12b629bccdd3fa0f7736c5c07ad09f57465a`，没有 DTO、错误码或协议提交变化。实现没有数据库 schema 或数据迁移变化。

## 验收标准

1. 所有正式 Chat 和 Responses 响应在来源选择前验证 Endpoint 模型映射、协议能力及至少一个供应商候选。
2. 删除最后一个供应商后，模型引用和可见性由管理操作清除；普通、策略模拟和元旦请求均不能再生成响应。
3. 策略模拟和元旦互动都经过模型准入，不调用供应商、不预留或结算共享额度，也不因本地失败转入远程候选。
4. 本地响应通过公共生命周期记录活动；Responses 依据 `store` 管理可续接状态，JSON 与 SSE 行为一致。
5. 远程响应继续使用原有候选排序、超时、重试、故障切换、额度预留与结算、限速、保活和响应体守卫。
6. Chat、Responses handler 只适配 HTTP 和访问上下文，不直接决定特殊来源或执行额度、记录、状态和候选调度。
7. Codex 元数据、工具能力和工具调用序列由客户端适配器负责；业务来源不持有私有字段，正式请求不能通过隐藏文本启用测试行为。
8. 新结构保持单一服务端 crate，协议差异由 Chat、Responses 用例和 Codec 保留，旧响应调度路径已删除且不会通过结构门禁恢复。
9. 真实 Codex 客户端、真实上游和部署环境完成独立联调，且本地流式失败与断开场景有独立运行证据。

## 逐条结果

| 标准 | 结论 | 观察结果 | 证据 |
| --- | --- | --- | --- |
| 1 | 通过 | Chat 策略模拟、Responses 策略模拟和元旦响应都先调用服务层模型准入；未映射模型和无剩余供应商返回既有模型未配置错误 | `service/response/admission.rs`；Chat、Responses 路由与元旦未映射测试 |
| 2 | 通过 | 删除供应商会清除 Endpoint 引用；删除最后一个供应商后元旦请求返回 400，模型不再可选 | `tests/management/providers.rs` 的删除与元旦拒绝场景；用户权限范围测试 |
| 3 | 通过 | 本地来源位于额度预留前并立即返回；本地执行和来源模块没有 quota 或候选调用依赖 | 本地响应执行控制流；`local_response_sources_do_not_own_runtime_lifecycle` 门禁 |
| 4 | 通过 | JSON 与 SSE 元旦响应均记录一次活动；`store=true` 保存响应 ID、展示项并支持项内容回读；公共执行对 `store` 使用同一条件分支 | 元旦接口 5 项测试；本地与远程共享 recording、state 执行实现 |
| 5 | 通过 | 全仓测试覆盖候选失败切换、响应头超时、共享额度、流式结算、限速与保活、客户端断开及存储恢复 | 服务层响应 86 项、Chat 19 项、Responses 39 项和全量 813 项测试 |
| 6 | 通过 | Chat、Responses handler 仅调用对应服务用例；结构门禁禁止其引用 quota、recording、store、准入、本地来源和候选调度 | `tests/source_layout/dependencies.rs` 的 `protocol_handlers_only_adapt_http_requests` |
| 7 | 通过 | Codex 字段和工具名只出现在 Codex 适配测试或测试数据；业务来源和正式运行路径无隐藏测试标记 | `codec/clients/codex`；本地来源依赖门禁；生产源码检索 |
| 8 | 通过 | 旧 candidate、pacing、Responses 实现和辅助路径已删除；没有新 Cargo crate，协议 crate 指针未变 | 迁移后目录；`response_paths.rs`；`source_layout` 10 项通过；协议子模块状态 |
| 9 | 未覆盖 | 未连接真实 Codex Desktop、真实上游或部署镜像；本地 `store=false` 和客户端断开没有独立场景 | 当前验证环境只提供本地 PostgreSQL 测试库和 mock upstream |

## 证据

执行命令与结果：

```text
cargo fmt --all -- --check
通过

cargo clippy --all-targets --all-features --locked -- -D warnings
通过

cargo test --all-targets --all-features --locked
813 passed, 1 ignored, 0 failed

git diff --check
通过
```

分项测试结果：

- 服务层响应、准入、远程候选、Response 状态、图片预算、限速和结构相关测试：86 项通过。
- Chat 路由、候选、会话、活动和流式测试：19 项通过。
- Responses 路由、候选、会话、活动、元旦和流式测试：39 项通过。
- `source_layout`：10 项通过。
- 管理集成：49 项通过，包含最后供应商删除、共享额度和共享速度。
- V1 集成：7 项通过，包含身份隔离、模型移除、代理与正式入口。

结构证据：

- 入口测试确认 Chat、Responses handler 不依赖 quota、recording、store、准入、本地来源和候选调度。
- 来源测试确认本地来源不持有 Axum 响应、`AppState`、记录、额度、存储、Codex 私有字段和生产测试标记。
- 路径测试确认旧响应模块已删除且新服务层模块存在。
- 全仓测试确认失败、断开、状态恢复、额度与存储行为保持原结果。

## 差异说明

实现没有发现与 AC1 至 AC8 冲突的行为或职责差异。

AC9 是环境覆盖缺口：

- 真实 Codex 客户端的工具绑定、元数据格式和调用序列仍须用真实样本联调；本地适配测试不能替代。
- 真实上游连接、超时和错误体差异仍须独立联调；mock upstream 只验证协议和资源语义。
- 本地响应在 `store=false` 时使用与远程相同的条件状态分支，但没有独立接口用例；`store=true`、JSON、SSE、活动和状态保存已有直接证据。
- 本地流式客户端断开沿共享 recording 包装执行，现有共享流式失败测试通过，没有本地来源的独立断开用例。

上述缺口不说明当前实现失败，但排除了“生产环境与全部状态轴均已验收”的结论。
