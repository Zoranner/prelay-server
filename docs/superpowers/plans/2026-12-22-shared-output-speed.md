# 供应商共享输出速度实施计划

## 结论

按“协议契约、服务端存储与准入、响应节流核心、Chat/Responses 接线、客户端设置、三仓整合”的顺序实施。协议仓先完成并验证，父仓只有拿到协议提交和 submodule 指针更新授权后才接入。

## 依据

- 设计依据：`prelay-server/docs/superpowers/specs/2026-12-22-shared-output-speed.md`。
- 共享 DTO 位于 `prelay-protocol/src/providers.rs`，服务端和客户端的 `crates/protocol` 都是指向 `prelay-protocol` 的 Git submodule；当前两个父仓的协议指针都是 `ba4351cdd47d096380a7a39ebc9fd128c03d2ac0`。
- 候选调用受上游超时约束，见 `prelay-server/src/inbound/v1/candidates/run.rs:94`；流式录制、结算和保活的顺序见 `prelay-server/src/inbound/v1/chat/candidate.rs:203`。
- 额度守卫绑定响应体生命周期，见 `prelay-server/src/inbound/v1/candidates/lifecycle.rs:10`。
- 三个仓库都有既有的 memory 相关未提交改动；这些改动不属于本计划，不能暂存、回退或覆盖。
- 服务端完整测试需要 `TEST_POSTGRES_URL` 指向专用测试库；没有该变量时不能把完整测试写成已通过。

## 边界

- 本计划只安排实现和验证，不在计划阶段修改代码。
- 协议、服务端和客户端分别在自己的仓库执行 Git 操作；提交、推送、标签、发布和 submodule 指针更新都需要单独授权。
- 不改变共享额度计算、429、`shared_quota_exhausted`、候选顺序、重试和上游超时策略。
- 只覆盖 `/v1/responses` 和 `/v1/chat/completions`；`/v1/models` 和图片入口不接入速度节流。
- 不引入模型专用 tokenizer，不增加首字延迟、突发额度、并发数或其他配置。
- 真实上游的 tokens/s 测量需要独立环境和授权，不能用 mock 上游结果替代。

## 目标与非目标

### 目标

- 在共享设置中保存供应商级可选 `output_tokens_per_second`，空值或 `0` 表示不限速。
- 服务端对非所有者的单次响应执行延迟节流；所有者不受限；并发响应互不聚合。
- 流式响应按 SSE 事件延迟下发，非流式响应延迟响应体下发；超速只等待，不返回 429。
- 速度配置独立于共享额度，额度留空时仍可单独设置速度。
- 保持现有响应内容、状态码、统计、录制和额度行为不变。

### 非目标

- 不实现按用户、会话、供应商或共享池的总量限速。
- 不实现首字延迟、首包延迟、突发容量或并发数配置。
- 不改变上游请求、usage 记录和已完成请求的费用。
- 不在客户端执行节流，不新增独立的速度管理页面。
- 不为旧客户端保留协议形状兼容；只通过请求字段缺省语义避免旧客户端清除已保存的速度。

## 步骤

### 协议字段与兼容语义

**目标：** 先把共享 DTO 和序列化语义定下来，避免服务端和客户端各自发明字段。

**涉及文件：**

- 修改 `prelay-protocol/src/providers.rs`
- 修改 `prelay-protocol/tests/management_dto.rs`

**执行顺序：**

- [ ] 先写协议测试，覆盖响应中 `null`、正整数，以及请求字段缺省、`null`、`0`、正整数的含义。
- [ ] 运行定向测试，确认新字段和新三态语义当前失败。
- [ ] 为 `ProviderSharingResponse` 增加 `output_tokens_per_second: Option<u32>`。
- [ ] 为 `UpdateProviderSharingRequest` 增加可区分“缺省保持、`null`/`0` 清除、正整数设置”的字段表示；具体类型由协议 crate 定义。
- [ ] 确认旧客户端缺省该字段时反序列化为“保持原值”，新客户端显式 `null` 或 `0` 时反序列化为“清除”。
- [ ] 确认负数和非整数被拒绝，服务端不返回 `0`。
- [ ] 运行协议仓定向测试、格式化、严格 Clippy 和完整测试。

**完成标准：**

- 协议测试覆盖所有三态输入和响应序列化。
- `ProviderSharingResponse` 和 `UpdateProviderSharingRequest` 的调用方都能从错误信息定位需要更新的字段。
- 不修改无关 memory 文件，不把 memory 改动混入协议提交。

**检查点：** 协议仓验证通过。若需要让父仓消费新契约，先取得只提交本功能文件的授权，再更新两个父仓的 submodule 指针；未取得授权时停在这里。

### 共享配置存储与管理 API

**目标：** 把速度变成供应商级持久化配置，并让所有者能通过现有共享接口读取、设置和清除。

**涉及文件：**

- 修改 `prelay-server/src/store/entity/identity/provider_configs.rs`
- 修改 `prelay-server/src/store/schema/mod.rs`
- 修改 `prelay-server/src/store/storage/provider_visibility.rs`
- 修改 `prelay-server/src/store/storage/provider_quota.rs` 或新增共享配置读取方法
- 修改 `prelay-server/tests/schema/initialization.rs`
- 修改 `prelay-server/tests/schema/reconciliation.rs`
- 修改 `prelay-server/tests/management/provider_sharing/lifecycle.rs`

**执行顺序：**

- [ ] 先补 schema 和共享接口测试，确认新列、读取响应和更新行为当前失败。
- [ ] 在供应商配置表增加可空列 `share_output_tokens_per_second`；空库初始化、部分 schema 补齐和已有数据保持 `NULL` 都要有测试。
- [ ] 更新实体映射和供应商共享读取响应。
- [ ] 更新共享写入：缺省保持原值，`null` 或 `0` 清空，正整数保存；负数和非整数拒绝。
- [ ] 增加按供应商和调用身份读取速度的方法；所有者返回无限速，被共享者返回配置值。
- [ ] 保持 `visibility`、`users`、`quota` 的现有校验和全量替换行为不变。
- [ ] 运行受影响的存储、schema 和管理集成测试。

**完成标准：**

- 旧数据库行没有速度值时不限速。
- 私有共享不应用速度；所有者不受限；被共享者读取同一个供应商级配置。
- 速度为空时共享额度的 429 和预留测试保持通过。

**失败处理：** 新列可空，发现实现错误时停止读取和写入并保留列；不对已有数据做回填。

### 候选准入与共享速度读取

**目标：** 在进入上游调用前取得供应商速度，并把它作为候选准入结果传给响应阶段；等待仍不能发生在候选调用内部。

**涉及文件：**

- 修改 `prelay-server/src/inbound/v1/candidates/run.rs`
- 修改 `prelay-server/src/inbound/v1/candidates/lifecycle.rs`
- 修改 `prelay-server/src/inbound/v1/chat/handler.rs`
- 修改 `prelay-server/src/inbound/v1/responses/handler.rs`
- 修改相关候选单元测试

**执行顺序：**

- [ ] 先为候选循环增加测试，验证成功候选返回额度守卫和速度值，失败候选不会泄漏速度或守卫。
- [ ] 把候选准入返回值从单一 `ReservationGuard` 扩展为包含预留和速度的上下文；图片入口保持不启用节流。
- [ ] 在预扣额度前后读取有效速度；读取失败按现有存储错误处理，不能静默放行。
- [ ] 候选尝试只读取速度值；候选函数不等待节流。
- [ ] 确认上游超时仍只覆盖额度准入和候选调用，不覆盖下游响应体等待。
- [ ] 运行候选循环、额度和共享权限的定向测试。

**完成标准：**

- 所有者候选的速度值为无限速。
- 被共享者候选的速度值与供应商配置一致。
- 额度不足仍返回原 429；候选失败仍按原失败策略处理。
- 候选调用超时行为不因新字段改变。

### 响应节流核心

**目标：** 先建立可独立测试的响应节流模块，再接入具体协议，避免把时间逻辑散落在 Chat 和 Responses 路径。

**涉及文件：**

- 新增 `prelay-server/src/inbound/v1/pacing/`，包含调度、SSE 解析、JSON 解析和测试
- 修改 `prelay-server/src/inbound/v1/mod.rs`
- 复用 `prelay-server/src/codec/bridge/stream/` 的事件解码语义

**执行顺序：**

- [ ] 先写可控时间测试，覆盖首个输出、连续输出、事件含多个 token、非流式整包、最终 usage 校准和缺少 usage。
- [ ] 实现单响应节流状态：单调时钟、累计估算 token、权威 usage 和仅属于该响应的目标时刻。
- [ ] 实现 SSE 帧缓冲：保留原始字节，按事件边界解析，保活注释和空事件不增加 token。
- [ ] 实现输出增量统计：文本、推理、工具参数计入；输入、元数据、错误信息不计入；工具完成事件补齐遗漏参数但不重复计数。
- [ ] 实现非流式 JSON 输出提取和整包延迟。
- [ ] 验证最终 usage 大于估算值时延迟最后事件，小于估算值时不提前释放。
- [ ] 运行节流模块单元测试，确认没有跨响应共享状态。

**完成标准：**

- 所有调度使用可控时间测试，不依赖真实等待。
- 不拆分、不改写原始响应字节。
- 一个响应内不出现额外突发额度；事件是最小下发单位。
- 多个并发响应各自拥有独立状态。

### Chat 和 Responses 接线

**目标：** 把节流放到正确的响应生命周期位置，保证保活、额度、统计和上游超时都不被破坏。

**涉及文件：**

- 修改 `prelay-server/src/inbound/v1/chat/candidate.rs`
- 修改 `prelay-server/src/inbound/v1/responses/native.rs`
- 修改 `prelay-server/src/inbound/v1/responses/chat.rs`
- 修改 `prelay-server/src/inbound/v1/chat/tests/streaming.rs`
- 修改 `prelay-server/src/inbound/v1/responses/tests/streaming.rs`
- 修改相关 fixture 和路由测试

**执行顺序：**

- [ ] 写流式接线测试，确认测试上游在限速响应尚未完成时仍能触发保活，且响应字节与未限速路径一致。
- [ ] 流式顺序固定为 `录制 -> 结算 -> 节流 -> 保活 -> 响应体`。
- [ ] 非流式把 JSON 响应体包成惰性延迟流；响应头可以先返回，客户端读取响应体时等待。
- [ ] 在候选调用返回后、额度守卫包住响应体之前接入节流，保证响应体生命周期内预留不被提前释放。
- [ ] Chat、Responses 原生和 Responses 经 Chat 桥接三条路径都覆盖流式和非流式。
- [ ] 确认 `/v1/models` 和图片入口没有接入节流。
- [ ] 运行路由、流式、额度、失败重试和客户端断开测试。

**完成标准：**

- 非所有者请求按配置延迟；所有者请求不延迟。
- 流式响应超速时只慢下来，不返回 429 或新的错误码。
- 客户端断开时节流等待可取消，现有额度守卫按原规则处理。
- 录制和结算观察上游流，节流等待不计入上游延迟。

### 客户端共享设置

**目标：** 在现有共享设置抽屉中增加唯一的速度输入项，并保证它不依赖额度模式。

**涉及文件：**

- 修改 `prelay-client/app/types/quota.ts`
- 修改 `prelay-client/app/components/providers/sharing/Drawer.vue`
- 修改 `prelay-client/app/components/providers/sharing/rule.ts` 或新增局部转换 helper
- 修改 `prelay-client/tests/provider-sharing.test.ts`
- 修改 `prelay-client/tests/provider-flow.test.ts`

**执行顺序：**

- [ ] 先写表单测试，覆盖加载已有值、空值和 `0` 保存为 `null`、正整数保存、负数和整数校验、脏状态判断。
- [ ] 增加共享类型字段和输入转换。
- [ ] 在共享范围不是 `private` 时显示“输出速度”，单位 `tokens/秒`，不随共享额度模式隐藏。
- [ ] 共享范围切回 `private` 时发送清除值；不增加列表列或独立页面。
- [ ] 验证额度不限额时仍能保存速度，额度有限时速度与额度分别提交。
- [ ] 运行客户端定向测试、typecheck、lint 和格式检查。

**完成标准：**

- 表单只产生 `null` 或正整数，不提交 `0`。
- 共享范围、额度和速度都进入脏状态比较。
- 客户端不执行限速，不新增依赖。

### 三仓整合与验收

**目标：** 在三个仓库分别验证变更，再确认集成边界和未覆盖项。

**依赖：**

- 协议仓功能文件提交已经获得授权。
- 两个父仓的 `crates/protocol` 指针指向包含本功能契约的协议提交。
- 服务端有可用的专用 `TEST_POSTGRES_URL`。

- [ ] 分别审查三个仓库的 diff，确认没有覆盖既有 memory 改动。
- [ ] 协议仓执行完整门禁。
- [ ] 服务端执行受影响集成测试和完整门禁；记录因环境跳过或失败的检查。
- [ ] 客户端执行 Bun 测试、typecheck、lint 和格式检查。
- [ ] 用 mock 上游核对流式和非流式实际时序、响应字节、保活、额度预留和断开行为。
- [ ] 单独安排真实上游测量，记录模型、供应商、配置速度和测得速度；不把 mock 结果写成真实上游结论。
- [ ] 记录未验证项和剩余风险，停止在可交付状态，不自动提交或发布。

**完成标准：**

- 协议、服务端和客户端门禁分别通过，或明确记录环境缺口。
- 三个仓库的功能改动可单独审查，未混入 memory 改动。
- 需求中的空值、所有者豁免、流式、非流式、并发独立和额度独立都有直接测试证据。

## 依赖

| 顺序 | 依赖 | 原因 |
| --- | --- | --- |
| 协议先于服务端和客户端 | 共享 DTO 是三仓唯一契约源 | 父仓不能复制字段定义 |
| 协议提交先于 submodule 指针更新 | 父仓指针只能指向协议提交 | 未授权提交时不能完成父仓接线 |
| 存储先于候选准入 | 候选需要读取有效速度 | 避免先写无法持久化的策略 |
| 节流核心先于路由接线 | 先验证算法和字节保持 | 避免把时间问题误归到协议路径 |
| 服务端存储先于完整额度测试 | 需要区分速度配置与共享额度 | 防止把速度错误写进额度逻辑 |
| 客户端类型先于表单测试 | 共享协议字段必须一致 | 避免前端自行定义不兼容类型 |
| 三仓接线先于真实上游测量 | mock 上游不能证明真实模型 token 速度 | 真实验收必须单独进行 |

## 涉及文件

| 仓库 | 文件或模块 | 责任 |
| --- | --- | --- |
| `prelay-protocol` | `src/providers.rs`、`tests/management_dto.rs` | 共享 DTO 和三态序列化 |
| `prelay-server` | `src/store/entity/identity/provider_configs.rs`、`src/store/schema/mod.rs`、`src/store/storage/provider_visibility.rs` | 供应商级存储和共享 API |
| `prelay-server` | `src/inbound/v1/candidates/run.rs`、`src/inbound/v1/candidates/lifecycle.rs` | 候选准入和额度守卫传递 |
| `prelay-server` | `src/inbound/v1/pacing/` | 单响应调度、SSE/JSON 计数和延迟 |
| `prelay-server` | `src/inbound/v1/chat/`、`src/inbound/v1/responses/` | 流式和非流式接线 |
| `prelay-server` | `tests/schema/`、`tests/management/provider_sharing/`、inbound 测试 | 数据库、接口和协议路径验证 |
| `prelay-client` | `app/types/quota.ts`、`app/components/providers/sharing/Drawer.vue`、`app/components/providers/sharing/rule.ts` | 共享设置表单和协议映射 |
| `prelay-client` | `tests/provider-sharing.test.ts`、`tests/provider-flow.test.ts` | 表单和命令调用验证 |

## 完成标准

- 供应商所有者可以在共享设置中设置、修改和清除速度；空值或 `0` 不向用户显示为有限速。
- 所有者请求不延迟；被共享者请求按单次响应延迟；并发请求独立。
- 流式响应保持 SSE 事件和保活；非流式响应延迟到响应体满足速度预算。
- 最终 usage 到达时校准总时长；没有 usage 时有明确的估算边界。
- 共享额度、429、上游请求、上游超时、录制和统计的既有验证继续通过。
- 三个仓库的改动范围清楚，未触碰既有 memory 未提交改动。

## 验证命令

在 `prelay-protocol` 根目录执行：

```text
cargo test --test management_dto provider_sharing
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets --all-features
```

在 `prelay-server` 根目录执行。完整测试前设置专用 `TEST_POSTGRES_URL`：

```text
cargo test --test management provider_sharing
cargo test --test schema
cargo test --lib pacing
cargo test --lib inbound::v1::chat::tests::streaming
cargo test --lib inbound::v1::responses::tests::streaming
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets --all-features
```

在 `prelay-client` 根目录执行：

```text
bun test tests/provider-sharing.test.ts tests/provider-flow.test.ts
bun run typecheck
bun run lint
bun run format:check
```

## 退路

- 协议字段是可选字段；若协议实现需要回退，只撤回本功能文件，保留共享 DTO 的既有字段。
- 数据库列可空；停止读写即可恢复不限速行为，不需要删除列或回填数据。
- 运行期出现异常时，供应商所有者可以把速度清空为不限速；不新增隐藏开关或临时绕过路径。
- 若未取得协议提交授权，停在协议仓验证通过的状态，不修改父仓 submodule 指针，也不在服务端复制 DTO。
- 若服务端完整测试缺少 `TEST_POSTGRES_URL`，记录具体未执行项，不把定向 mock 测试表述为完整部署验收。
- 真实验收失败时保留 mock 和可控时间测试证据，单独记录真实供应商差异，不用降低测试标准换取通过。
