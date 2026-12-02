# Command Code output-only custom 工具兼容设计

## 目标

让 Codex 的 freeform `apply_patch` 经过 Prelay 访问 Command Code 这类只接受 function 形态的 Responses 上游时，请求和响应都能完成往返：

- 客户端继续声明和接收 `custom_tool_call` / `custom_tool_call_output`；
- 上游只收到 `function_call` / `function_call_output`；
- 分页续接只有工具结果、没有工具定义或工具调用时，也能识别 custom 方言并还原响应；
- 不丢弃工具结果，不把普通 function 工具误判为 custom。

完成标准是一次真实 `apply_patch` 调用及其续接在 Command Code 上不再返回 `unsupported_input_item`，且客户端收到可执行的 custom 工具调用。

## 当前事实

- Codex 0.161.0 在当前会话使用 `history_mode=paginated`，压缩后可能只带 `item_reference` 和 `custom_tool_call_output`。
- Command Code 对四类之外的 input item 返回 `400 unsupported_input_item`；错误文案里的 stored responses 是通用提示，不代表一定使用了 `item_reference`。
- `CustomToolCompat` 目前从工具定义和 `custom_tool_call` 收集名称；仅含 `custom_tool_call_output` 时名称集合为空。
- 响应转换依赖名称集合，`translate_output_item` 只有命中名称才把 `function_call` 还原为 `custom_tool_call`。
- 现有兼容缓存按 `provider_id + model_upstream` 记录翻译 TTL，不保存工具名。

## 决策

### 客户端契约

客户端始终使用 custom 形态。服务端只在发往不支持 custom 的上游时做线上翻译，不修改客户端模型目录，也不把 `apply_patch` 全局降级为 function。

### 两类状态分开

- **翻译方言缓存**：继续按 `provider_id + model_upstream` 记录 TTL，表示该上游需要翻译。
- **custom 工具名缓存**：按 `endpoint_id + model_requested` 记录工具名集合，TTL 与翻译缓存一致。工具名是客户端属性，不按供应商隔离，避免同一 endpoint 在候选之间切换时丢失名称。

工具名缓存只保存名称，不保存 prompt、补丁正文或工具结果。

### output-only 续接

请求中出现 `custom_tool_call_output` 即视为可能使用 custom 方言，即使没有 custom 工具定义或 `custom_tool_call` 也激活兼容。名称从工具名缓存补种；如果缓存为空，仍允许翻译请求，但不猜测无法识别的响应工具调用。

### tool_choice

`tool_choice` 自身已经声明 `type=custom` 且有名称时，直接翻译成 function 形态，不再依赖名称缓存。这样 output-only 请求即使没有工具定义也不会漏掉 tool_choice。

### 调用配对

当前先验证 Command Code 是否接受孤立的 `function_call_output`：

- 接受：保持最小转换，不新增调用缓存。
- 不接受：增加按 `endpoint_id + model_requested + call_id` 的短期调用缓存，在 output 前补回对应的 `function_call`。缓存只保存必要调用参数，有 TTL 和条目上限，不持久化、不写日志。

该决策在真实上游探针后确定，不能用 mock 结果代替。

## 请求流程

1. 从 payload 和 input 收集 custom 工具名、custom 调用和 custom 输出。
2. 如果存在 custom 输出但名称为空，从 endpoint/model 工具名缓存补种。
3. 如果本次请求有 custom 工具名，刷新工具名缓存。
4. 原生形状先发。
5. 命中 `unsupported_input_item` 时才按以下顺序重试：
   - 去掉 `item_reference` 后对当前候选重试；
   - 将 custom 工具、tool_choice、custom call/output 翻译为 function 形态后重试。
6. 每个逻辑请求最多经历一次去引用和一次方言翻译，不无限重试。
7. 翻译成功后写入方言缓存；失败不写入。

## 响应流程

- 非流式响应中，命中已知 custom 工具名的 `function_call` 转回 `custom_tool_call`，`arguments` 解析为 `input`。
- 流式响应中，`response.output_item.added`、`response.output_item.done` 和 `response.completed` 同步转换；对应的 function arguments 事件按现有逻辑抑制。
- 普通 function 调用不转换。
- 名称未知时不猜测，保留 function 形态并记录不含正文的兼容告警。

## 影响面

- `src/service/responses_compat.rs`：增加工具名缓存，按 endpoint/model 隔离并有 TTL。
- `src/codec/providers/responses/custom_tools.rs`：名称补种、tool_choice 翻译、响应还原。
- `src/inbound/v1/responses/native.rs`：构造兼容上下文、读写工具名缓存、保持重试上限。
- `src/inbound/v1/responses/candidate.rs`：把 `endpoint_id` 带入 `ResponseBridgeContext`。
- 测试：output-only、item_reference + output-only、function_call 响应、流式响应、tool_choice。

不修改 `prelay-protocol`、数据库 schema、客户端模型目录或客户端工具声明。

## 验证

代码验证：

- 单元测试覆盖 output-only 激活、名称补种、tool_choice 和普通 function 不转换。
- 路由测试覆盖 `item_reference + custom_tool_call_output` 的三次请求序列。
- 路由测试覆盖上游返回 `function_call` 时客户端收到 `custom_tool_call`。
- 全量 `cargo test --all-targets --all-features`。
- `cargo clippy --all-targets --all-features -- -D warnings`。
- `cargo build --release --locked --bin prelay-server`。

真实验证：

- 向 Command Code 发送最小孤立 `function_call_output` 探针。
- 部署测试环境后用真实 Codex 执行一次 `apply_patch`，再进行第二次编辑。

## 非目标

- 不恢复被 `item_reference` 丢弃的历史正文。
- 不改变候选 failover 对最终 400 的处理。
- 不把兼容状态持久化到数据库。
- 不在没有真实上游证据时宣称编辑工具已端到端可用。

## 风险与回退

- 工具名缓存缺失时，请求可以翻译，但响应可能无法还原；日志只记录 provider、模型和命中失败，不记录请求正文。
- 多副本不共享该缓存，其他副本可能多一次名称探测；与现有兼容缓存假设一致。
- 回退到旧镜像即可撤销；没有数据库迁移。
