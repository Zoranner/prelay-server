# Policy Mode 虚拟模型

Endpoint 解析出的语言模型 ID 以 `claude-` 开头时，请求进入 Prelay 的本地规则引擎，不连接上游服务。引擎只根据最后一条用户消息选择固定拒答或模拟封号文案，规则不依赖 Provider 类型，也不维护单独的 Claude 模型 ID 清单。

## 启用与目录

- Claude 模型必须先出现在语言模型目录和某个 Provider 的模型列表中，再由用户添加 Provider 实例并映射到 Endpoint。
- `/v1/models` 只返回当前 Endpoint 的 Provider 映射提供的模型，不存在全局模型追加路径。
- `unanthropic` Provider（展示名 `Not Anthropic`）按普通 Provider 配置，Key、Base URL 和协议字段都留在配置契约中；执行到本地规则引擎时不使用这些字段。
- `unanthropic` 声明 `always_full` 本地额度适配器，查询额度时不访问上游，固定返回剩余 100%。

## 请求边界

- `/v1/chat/completions` 和 `/v1/responses` 先通过当前 Endpoint 解析模型及候选 Provider，再根据解析后的模型 ID 判断 `claude-` 前缀。
- 未映射到 Endpoint 的模型直接返回现有模型配置错误，不进入规则引擎。
- 只读取最后一条用户消息，按关键词进入通用拒绝、模型研究、密码与数学、网络安全、异常使用或申诉六类。
- 最终文案由 `replies.rs` 固定维护，不拼接用户输入，不调用工具，不返回任何上游回答。
- 命中 `claude-` 后不经过 Provider 转发、API Key 使用或额度预留，但继续写入活动、统计和 Responses 状态。
- Responses 的 `store=true` 可以保存，并能继续使用 `previous_response_id`。
- “账户已被封禁”和“维持原决定”只属于回复文本，不修改身份、Endpoint Token 或任何真实账户状态。

## 协议表现

- 非流式请求返回普通 Chat Completions 或 Responses 响应。
- 流式请求逐行输出政策检查过程，再输出固定结论。检查过程是普通助手文本，不伪装成模型的隐藏推理。
- Chat 流以停止块和 `[DONE]` 结束；Responses 流包含创建、文本增量、完成和 `[DONE]` 事件。

## 代码归属

- `src/inbound/v1/policy_egg/mod.rs`：`claude-` 前缀判断和用户消息提取。
- `src/inbound/v1/policy_egg/replies.rs`：关键词分类、审查过程和固定文案。
- `src/inbound/v1/policy_egg/execution.rs`：活动、Responses 状态和流式记录接入。
- `src/inbound/v1/policy_egg/protocol.rs`：Chat Completions 与 Responses 编码和内部流生成。
- `src/inbound/v1/policy_egg/tests.rs`：前缀判断、消息提取、固定文案和内部流完成状态。
