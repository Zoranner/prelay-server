# Command Code custom 工具的运行时 Responses 兼容

## 结论

问题不在 OpenAI Responses 协议，也不在客户端的 freeform `apply_patch` 声明。Command Code 的
`/provider/v1/responses` 兼容层在 2026-11 表现出不稳定的 custom 工具处理：

- 有时丢弃 `tools` 中 `type = "custom"` 的条目；
- 在 `input` 中出现 `custom_tool_call` 或 `custom_tool_call_output` 时返回
  `400 unsupported_input_item`。

客户端继续使用 `custom` 工具和 freeform 输入。服务端不再为 Command Code 写静态能力声明，
而是先按原生请求发送；只有命中上述特定 400 时，才在同一供应商、同一模型上把请求翻译成
`function` 形状重试一次，并在短时间内记住该 `provider + model` 需要翻译。

## 触发条件

只有同时满足以下条件才重试：

- 响应状态是 `400 Bad Request`；
- 错误 JSON 的 `error.code` 是 `unsupported_input_item`；
- 当前请求确实包含 custom 工具或 custom input item；
- 当前请求不是缓存命中后的翻译请求（每次逻辑请求最多重试一次）。

其他 400、500、429、网络错误和流式响应已开始后的错误都不重试。

## 请求转换

| 客户端形状 | 上游形状 |
| --- | --- |
| `{"type":"custom","name":"apply_patch","description":"...","format":...}` | `{"type":"function","name":"apply_patch","parameters":{"type":"object","properties":{"input":{"type":"string"}},"required":["input"]}}` |
| `{"type":"custom_tool_call","call_id":"...","name":"...","input":"..."}` | `{"type":"function_call","call_id":"...","name":"...","arguments":"{\"input\":\"...\"}"}` |
| `{"type":"custom_tool_call_output","call_id":"...","output":"..."}` | `{"type":"function_call_output","call_id":"...","output":"..."}` |
| `{"type":"custom","name":"..."}` 的 `tool_choice` | `{"type":"function","name":"..."}` |

转换时丢弃客户端 input item 上的 `id` 和 `status`，避免被上游解释成需要已保存响应的 item
引用。`format`（grammar）无法用 function 工具表达，改为在 description 中要求把完整原始输入
放进 `input` 字符串字段。

## 响应转换

- 非流式：`response.output` 中命中 custom 工具名的 `function_call` 改成
  `custom_tool_call`，`arguments` 解析出 `input`；解析失败时保留原始 arguments 文本。
- 流式：
  - `response.output_item.added` / `response.output_item.done` 中的 item 改成
    `custom_tool_call`，`arguments` 改为 `input`；
  - 该 item 的 `response.function_call_arguments.delta` / `.done` 事件不再发给客户端，
    完整输入由 `response.output_item.done` 和 `response.completed` 提供；
  - `response.completed` 中的 output items 同步转换。
- 非 custom 的普通 `function_call` 原样透传。

## 运行时缓存

`ResponseCompatibilityRegistry` 按 `provider id + 上游模型` 记录“需要翻译”的截止时间：

- 首次请求先发原生形状；翻译重试成功后记录，TTL 十分钟；重试失败不写缓存，避免把同码其他
  input item 固化成方言问题。
- TTL 内后续请求直接发翻译形状，不再先打一次 400。
- TTL 到期后重新尝试原生形状；原生成功即清除记录。
- 翻译请求成功不会延长 TTL，保证供应商修复后最多十分钟就能恢复原生。
- 缓存只在进程内，多副本各自学习；重启后每个副本最多多一次探测请求。

## 活动与配额

- 原生 400 是兼容性探测，不单独记录失败活动；同一候选内的翻译重试不新增记录；最终失败仍按
  原有候选 failover 语义记录，可能产生候选级失败记录。
- 配额预留按候选执行一次，重试不重复预留。
- 兼容性 400 不直接触发 failover；只有翻译重试也失败后，才按最终错误走原有候选逻辑。
- 日志只记录 provider、模型和重试事实，不记录请求正文或上游错误正文。

## 代码落点

- `src/service/responses_compat.rs`：进程内兼容缓存。
- `src/inbound/v1/responses/native.rs`：原生优先、特定 400 检测、同供应商翻译重试。
- `src/codec/providers/responses/custom_tools.rs`：请求、非流式响应、流式事件的双向转换。
- `src/codec/providers/responses/request.rs`：直通请求体的 `tools` / `tool_choice` 覆盖。
- `src/inbound/v1/responses/stream_rewrite.rs`、`src/codec/bridge/stream/decode/responses.rs`：
  原生 Responses 流式链路接线。

## 验证

- `cargo fmt --check`
- `cargo check -p prelay-server --all-targets`
- `cargo clippy -p prelay-server --all-targets --all-features -- -D warnings`
- `cargo test -p prelay-server --lib`（使用独立 PostgreSQL 测试库）
- `cargo test -p prelay-server --test provider_catalog`

端到端用例覆盖：

- 首次原生 custom 请求返回特定 400，翻译重试成功，客户端仍收到 `custom_tool_call`；
- 同 `provider + model` 的第二个请求在 TTL 内直接走翻译，不再产生原生 400；
- 流式 added / arguments / done / completed 全链路，arguments 事件被抑制，存储保持
  custom items；
- 翻译重试失败不写缓存，后续请求仍先尝试原生形状；
- 最终 400 后按原有候选 failover，活动记录保持候选级语义；
- 普通 function 工具、其他 400 和未包含 custom 的请求不受影响。

## 回滚

移除原生优先和重试逻辑即可回到纯透传；没有供应商目录静态声明需要清理。

## 未覆盖

- 不调整 failover 对最终 400 的处理；请求错误是否切换供应商属于独立语义问题。
- 不做启动探测；首次检测仍可能多一次上游 400。
- 不改变客户端工具声明，也不把 freeform 降级成 function 工具。
- 不处理 `item_reference` 等需要已保存响应的其他 input item；Prelay 仍按现有方式透传。
- 流式只保证通过 `response.output_item.done` / `response.completed` 交付完整 custom
  input；不重放 `response.custom_tool_call_input.delta`，依赖该增量的通用客户端只能读取
  完整项。
