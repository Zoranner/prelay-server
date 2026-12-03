# 供应商能力协商与 Responses 输入项预检实施计划

> 状态：已撤回。运行时兼容方案（custom 工具翻译与工具名缓存）也已随
> `6995315` 删除，当前按上游 `400` 处理，详见
> `docs/reviews/2026-12-03-上游方言兼容与候选故障转移评审.md`。
> 本文保留为能力交集、客户端能力投影和输入项预检的候选设计，不再作为当前实施计划。

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 让接入点对外暴露的模型能力等于所有候选供应商真正能兑现的能力，并在原生 Responses 转发前按供应商能力做本地预检；不再把 Codex 的 `custom_tool_call` 等非通用 item 送给只支持四类 item 的上游，也不再把 400 当成可故障转移错误重放到所有候选。

**Architecture:** 供应商目录增加 `responses` 能力块，`ProviderSpec` 把它带到路由层；接入点响应按模型分组求候选供应商交集，产出 `effective_apply_patch_tool_type`；客户端把它合并进 Codex 模型目录。原生 Responses 路径在编码前做 item/tool 预检，不支持时返回稳定的本地错误，不请求上游；`is_failoverable_upstream` 收窄到连接失败、408、429、5xx 和无法解析的上游响应。

**Tech Stack:** Rust（`prelay-protocol`、`prelay-server` Axum/SeaORM/reqwest）、Nuxt 4 + TypeScript + Bun、Codex 模型目录。

**Spec:** 本文件“背景、证据与决策”一节（自包含计划，无独立 spec）。

## 背景、证据与决策

### 现象

Codex 会话经 Prelay 的 `/v1/responses` 访问 `deepseek-flash`，在自动切换供应商后返回：

```text
upstream request failed: status=400 Bad Request;
detail={"error":{"message":"input items may be messages, function calls, function call outputs and reasoning. Item references need stored responses, which are not kept.","type":"invalid_request_error","code":"unsupported_input_item","param":"input"}}
```

### 证据

- 本机失败会话 `rollout-2026-11-28T15-14-40-01a22101-90c0-7f33-979a-785f0c27ba73.jsonl`：模型 `deepseek-flash`，Codex CLI 0.161.0，`model_provider=custom`。
- 该会话在失败 turn 之前有 4 组 `custom_tool_call` + `custom_tool_call_output`，`name=apply_patch`；失败 turn 的 `task_complete` 带上述 400。
- 该会话全部 `response_item` 类型只有 `message`、`reasoning`、`function_call`、`function_call_output`、`custom_tool_call`、`custom_tool_call_output`；没有 `item_reference`、`compaction`、`agent_message`。
- 前两轮带着这些 `custom_tool_call` 历史成功，第三轮才失败；说明不是 Codex 一开始就构造了非法请求，而是第三轮换到了不认这些 item 的上游，或上游收紧了白名单。
- `prelay-server/config/catalog/models/language.toml:155` 把 `deepseek-flash` 声明为 `apply_patch_tool_type = "freeform"`；客户端据此让 Codex 使用 freeform `apply_patch`。
- `prelay-server/config/catalog/providers.toml:90` 的 `commandcode` 也提供 `deepseek-flash`（`:117` 映射到 `deepseek/deepseek-v4.1-flash`），但其 `/responses` 只接受 `message`、`function_call`、`function_call_output`、`reasoning` 四类 item。
- 原生 Responses 直通只替换 `model`、强制 `store=false`、删除 `previous_response_id`/`conversation`，`input` 原样写出（`prelay-server/src/codec/providers/responses/request.rs:49-107`）。
- 路由只按 `responses`/`chat_completions` 协议筛选候选，不检查 custom tool 或 item 类型（`prelay-server/src/codec/providers/spec/capabilities.rs:69-82`、`prelay-server/src/inbound/v1/endpoint_resolver.rs:32-51`）。
- `prelay-server/src/error.rs:112-117` 把任意 `AppError::Upstream` 都视为可 failover；`prelay-server/README.md:145` 却写只有连接失败、408、429、5xx 才切换。
- `prelay-server/src/service/failover.rs:12-28` 对 400 不冷却，因此同一会话可能反复先撞同一家严格供应商。

### 职责判断

- 上游实现不完整是直接原因：Command Code 这类无状态 Responses 网关只实现四类 input item；`custom_tool_call`/`custom_tool_call_output` 是 OpenAI Responses 标准 item，但它不实现。错误文案里的 “Item references need stored responses” 是对“非四类 item”的通用解释，不代表这次真的用了 `item_reference`。
- Prelay 的接入点契约有系统性缺陷：模型能力（`apply_patch_tool_type`）是全局声明，供应商能力（是否支持 custom tool、哪些 item 可转发）是独立事实，两者没有求交集；原生 Responses 路径也没有按供应商能力做预检或降级。
- OpenAI Responses 协议本身没有缺陷；`store=false` 下回放完整 output items 是官方推荐做法。问题在“多供应商接入点”对外声明了一个并非所有候选都能兑现的能力。
- `item_reference` 依赖上游存储；Prelay 对所有原生 Responses 上游强制 `store=false`，因此这类 item 在 Prelay 的转发语义下不可移植，默认应本地拒绝，而不是转发给任何上游。

### 决策

1. **能力交集，不全局降级。** 只有接入点的候选供应商里存在不支持 custom tool 的一家时，该接入点的该模型才暴露 `apply_patch_tool_type=function`；纯 full 接入点保持 `freeform`。
2. **预检 fail fast，不静默翻译。** 原生 Responses 编码前检查 input item 和 tool 类型；不支持时本地返回 `unsupported_provider_item`，错误里带供应商名和 item 类型。可读内容不会被静默丢弃。
3. **400 不 failover。** `is_failoverable_upstream` 只覆盖连接失败、408、429、5xx 和 `UpstreamInvalidResponse`，与 README 对齐。请求形态错误直接返回，不再重放到所有候选。
4. **旧会话不自动翻译。** `custom_tool_call ↔ function_call` 的双向翻译涉及流式事件、工具定义和响应状态，另立计划；本计划先让新会话进入正确的能力视图，旧会话得到明确的本地错误。
5. **默认能力集保守。** `full` 默认只包含 `message`、`function_call`、`function_call_output`、`reasoning`、`custom_tool_call`、`custom_tool_call_output`；`item_reference`、`compaction`、`agent_message`、`configuration_update` 等默认不允许，除非某个供应商显式声明可接受。

### 非目标

- 不实现任意 custom tool 的请求/响应双向翻译。
- 不修改 Codex 客户端代码，也不修改 Codex 的 `models.json` 格式。
- 不改变 `/v1/chat/completions` 的桥接语义。
- 不新增数据库表或迁移。
- 不推送、不发布、不打 tag。
- 不处理跨供应商 `reasoning.encrypted_content` 的兼容性；出现 `invalid_encrypted_content` 时另立问题。

## Global Constraints

- 供应商能力只由 `prelay-server/config/catalog/providers.toml` 声明；运行时不把错误文案当成长期能力事实。
- Prelay 对原生 Responses 上游继续强制 `store=false`，不把客户端 `store` 透传；`previous_response_id` 仍由本地状态解析后删除。
- 接入点对外能力必须来自候选供应商交集；不能让客户端看到候选无法兑现的 `freeform` 声明。
- 本地预检错误必须是稳定的 OpenAI 风格错误体，不泄露 API Key、上游 URL、请求正文或凭据。
- 现有会话中的 `custom_tool_call` 不会被静默删除；本计划选择本地拒绝并提示新开会话。
- 每个任务结束执行对应仓库的格式、lint、测试命令，并运行 `git diff --check`。
- 三个仓库分别提交；`prelay-protocol` 变更先完成，再更新两个父仓的 submodule 指针。
- 不覆盖、不回退当前工作树中已有的未提交改动；本计划只改下面列出的文件。
- 不新增备份文件、临时脚本或与任务无关的文档。

## File Structure

**prelay-protocol**

- `src/endpoints.rs`：`EndpointModelResponse` 增加 `effective_apply_patch_tool_type`。
- `tests/management_dto.rs`：旧 JSON 兼容性和字段 round-trip。

**prelay-server**

- `src/domain/catalog/mod.rs`：`CatalogProvider.responses`、`CatalogResponsesCapabilities`、`RawProviderResponses`。
- `src/domain/catalog/validation.rs`：Responses 能力块的取值校验。
- `src/domain/catalog/loading.rs`：解析并装载能力块。
- `config/catalog/providers.toml`：为 `commandcode` 声明 core-only Responses 能力。
- `src/codec/providers/spec/capabilities.rs`：`ResponsesCapabilities`、`ProviderSpec.responses`、`from_provider_type`。
- `src/inbound/v1/endpoint_resolver.rs`：`ResolvedEndpointProvider.responses`。
- `src/inbound/v1/candidates.rs`：测试 fixture 与 failover 语义测试。
- `src/service/endpoint_capabilities.rs`：按接入点求 `effective_apply_patch_tool_type`。
- `src/inbound/api/endpoints.rs`：给接入点响应的模型行填有效能力。
- `src/codec/providers/responses/preflight.rs`：原生 Responses input/tool 预检。
- `src/inbound/v1/responses/native.rs`：预检、活动记录、使用 provider 能力。
- `src/domain/activity/error_code.rs`：新增 `unsupported_provider_item` 活动码。
- `src/error.rs`：本地错误构造与 failover 判定收窄。
- `README.md`、`docs/architecture/provider-catalog.md`：契约与迁移说明。
- `tests/management/endpoint_capabilities.rs`：接入点能力投影回归。

**prelay-client**

- `app/types/relay.ts`：`EndpointModel.effective_apply_patch_tool_type`。
- `app/utils/model/endpoints.ts`：把有效能力合并进目录模型。
- `app/utils/errors.ts`：`unsupported_provider_item` 文案。
- `tests/endpoint-models.test.ts`、`tests/error-text.test.ts`：投影和错误文案回归。

---

### Task 1: 协议增加有效 apply_patch 工具类型

**Files:**
- Modify: `prelay-protocol/src/endpoints.rs:25-34`
- Modify: `prelay-server/src/store/storage/endpoints.rs:373-389`
- Test: `prelay-protocol/tests/management_dto.rs:257-270`

**Interfaces:**
- Produces: `EndpointModelResponse.effective_apply_patch_tool_type: Option<String>`，序列化字段名 `effective_apply_patch_tool_type`，缺省时省略。
- Consumes: 无。

- [ ] **Step 1: 写失败测试**

在 `prelay-protocol/tests/management_dto.rs` 增加：

```rust
#[test]
fn endpoint_model_effective_tool_type_is_optional() {
    let old = serde_json::json!({
        "id": "endpoint-model-a",
        "endpoint_id": "endpoint-a",
        "model_name": "deepseek-flash",
        "display_name": "DeepSeek V4.1 Flash",
        "provider_id": "provider-a",
        "upstream_model": "deepseek/deepseek-v4.1-flash",
        "created_at": "2026-11-29T00:00:00Z"
    });
    let model: EndpointModelResponse = serde_json::from_value(old).unwrap();
    assert_eq!(model.effective_apply_patch_tool_type, None);

    let encoded = serde_json::to_value(&model).unwrap();
    assert!(encoded.get("effective_apply_patch_tool_type").is_none());

    let mut with_override = encoded;
    with_override["effective_apply_patch_tool_type"] = serde_json::json!("function");
    let model: EndpointModelResponse = serde_json::from_value(with_override).unwrap();
    assert_eq!(
        model.effective_apply_patch_tool_type.as_deref(),
        Some("function")
    );
}
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p prelay-protocol endpoint_model_effective_tool_type_is_optional -v`

Expected: 编译失败，`EndpointModelResponse` 没有 `effective_apply_patch_tool_type` 字段。

- [ ] **Step 3: 增加字段**

在 `prelay-protocol/src/endpoints.rs` 的 `EndpointModelResponse` 中、`created_at` 之前插入：

```rust
    /// 接入点按候选供应商交集投影后的有效补丁工具类型；缺省表示沿用目录模型值。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective_apply_patch_tool_type: Option<String>,
```

同时更新 `prelay-protocol/tests/management_dto.rs:262` 的结构体字面量：

```rust
            effective_apply_patch_tool_type: None,
```

同时在 `prelay-server/src/store/storage/endpoints.rs` 的 `endpoint_model_response` 构造里补：

```rust
        effective_apply_patch_tool_type: None,
```

- [ ] **Step 4: 运行测试确认通过**

Run: `cargo test -p prelay-protocol`

Expected: 全部通过。

- [ ] **Step 5: 提交**

```bash
git -C prelay-protocol add src/endpoints.rs tests/management_dto.rs
git -C prelay-protocol commit -m "feat(protocol): expose effective endpoint apply_patch tool type"
```

然后在 `prelay-server` 和 `prelay-client` 各自更新 `crates/protocol` submodule 指针并单独提交：

```bash
git -C prelay-server add crates/protocol
git -C prelay-server commit -m "chore: bump protocol for endpoint capability field"
git -C prelay-client add crates/protocol
git -C prelay-client commit -m "chore: bump protocol for endpoint capability field"
```

---

### Task 2: 供应商目录解析 Responses 能力

**Files:**
- Modify: `prelay-server/src/domain/catalog/mod.rs:82-100,225-250`
- Modify: `prelay-server/src/domain/catalog/validation.rs`
- Modify: `prelay-server/src/domain/catalog/loading.rs:180-215`
- Modify: `prelay-server/config/catalog/providers.toml:90-120`
- Test: `prelay-server/tests/provider_catalog.rs`

**Interfaces:**
- Produces: `CatalogProvider.responses: Option<CatalogResponsesCapabilities>`。
- Produces: `CatalogResponsesCapabilities { input_items: Vec<String>, tool_types: Vec<String>, stores_responses: bool }`。
- Consumes: 无。

- [ ] **Step 1: 写失败测试**

在 `prelay-server/tests/provider_catalog.rs` 增加解析测试，覆盖：

```rust
#[test]
fn parses_provider_responses_capabilities() {
    let directory = write_catalog(
        r#"
[[models]]
id = "deepseek-flash"
display_name = "DeepSeek V4.1 Flash"
"#,
        "",
        r#"
[[providers]]
id = "strict"
name = "Strict"
auth_scheme = "bearer"
base_url = "https://strict.example/v1"
protocols = ["responses"]
language_models = ["deepseek-flash"]

[providers.responses]
input_items = ["message", "function_call", "function_call_output", "reasoning"]
tool_types = ["function"]
stores_responses = false
"#,
    );
    let catalog = ProviderCatalog::load(&directory).expect("load catalog");
    let provider = catalog.provider("strict").expect("provider");
    let responses = provider.responses.as_ref().expect("responses");
    assert_eq!(
        responses.input_items,
        ["message", "function_call", "function_call_output", "reasoning"]
    );
    assert_eq!(responses.tool_types, ["function"]);
    assert!(!responses.stores_responses);
}

#[test]
fn rejects_unknown_responses_input_item() {
    let directory = write_catalog(
        r#"
[[models]]
id = "deepseek-flash"
display_name = "DeepSeek V4.1 Flash"
"#,
        "",
        r#"
[[providers]]
id = "strict"
name = "Strict"
auth_scheme = "bearer"
base_url = "https://strict.example/v1"
protocols = ["responses"]
language_models = ["deepseek-flash"]

[providers.responses]
input_items = ["message", "unknown_item"]
tool_types = ["function"]
"#,
    );
    let error = ProviderCatalog::load(&directory).expect_err("unknown item must fail");
    assert!(error.to_string().contains("unknown_item"));
}
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p prelay-server --test provider_catalog parses_provider_responses_capabilities -v`

Expected: 编译失败或解析失败，`responses` 字段不存在。

- [ ] **Step 3: 增加目录类型与解析**

在 `prelay-server/src/domain/catalog/mod.rs` 的 `CatalogProvider` 中增加：

```rust
    /// 该供应商原生 Responses 实现可接受的输入项和工具类型；缺省按 full 处理。
    pub responses: Option<CatalogResponsesCapabilities>,
```

在 `CatalogProvider` 之前增加：

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogResponsesCapabilities {
    pub input_items: Vec<String>,
    pub tool_types: Vec<String>,
    pub stores_responses: bool,
}
```

在 `RawProvider` 中增加：

```rust
    #[serde(default)]
    pub(super) responses: Option<RawProviderResponses>,
```

并在 `RawProvider` 之后增加：

```rust
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawProviderResponses {
    #[serde(default)]
    pub(super) input_items: Vec<String>,
    #[serde(default)]
    pub(super) tool_types: Vec<String>,
    #[serde(default)]
    pub(super) stores_responses: bool,
}
```

- [ ] **Step 4: 增加校验**

在 `prelay-server/src/domain/catalog/validation.rs` 增加 `validate_responses_capabilities`：

- `responses` 缺省返回 `Ok(None)`。
- `input_items` 非空且必须包含 `message`。
- 允许值：`message`、`function_call`、`function_call_output`、`reasoning`、`custom_tool_call`、`custom_tool_call_output`、`item_reference`、`compaction`、`agent_message`、`configuration_update`。
- 允许 tool 类型：`function`、`custom`。
- 重复值和未知值返回 `ProviderCatalogError`，消息带供应商 id 和字段名。

在 `prelay-server/src/domain/catalog/loading.rs` 装载供应商时调用它，并把结果写入 `CatalogProvider.responses`。

- [ ] **Step 5: 给 Command Code 声明 core-only**

在 `prelay-server/config/catalog/providers.toml` 的 `commandcode` 条目下、`providers.quota` 之前增加：

```toml
[providers.responses]
input_items = ["message", "function_call", "function_call_output", "reasoning"]
tool_types = ["function"]
stores_responses = false
```

- [ ] **Step 6: 运行测试确认通过**

Run: `cargo test -p prelay-server --test provider_catalog`

Expected: 全部通过。

- [ ] **Step 7: 提交**

```bash
git -C prelay-server add src/domain/catalog config/catalog/providers.toml tests/provider_catalog.rs
git -C prelay-server commit -m "feat(catalog): declare provider responses item capabilities"
```

---

### Task 3: ProviderSpec 携带 Responses 能力

**Files:**
- Modify: `prelay-server/src/codec/providers/spec/capabilities.rs:1-100`
- Test: 同文件 `#[cfg(test)]` 模块

**Interfaces:**
- Produces: `ResponsesCapabilities`，方法 `full()`、`core()`、`from_catalog(Option<&CatalogResponsesCapabilities>)`、`supports_input_item(&str) -> bool`、`supports_tool_type(&str) -> bool`、`supports_custom_tools() -> bool`。
- Produces: `ProviderSpec { supported_protocols, responses }`。
- Produces: `ProviderSpec::from_provider_type(catalog, provider_type)`。

- [ ] **Step 1: 写失败测试**

在 `capabilities.rs` 测试模块增加：

```rust
#[test]
fn commandcode_is_core_only_for_responses_items() {
    let catalog = fixture_catalog();
    let spec = ProviderSpec::from_provider_type(&catalog, "commandcode");
    assert!(spec.responses.supports_input_item("message"));
    assert!(spec.responses.supports_input_item("reasoning"));
    assert!(!spec.responses.supports_input_item("custom_tool_call"));
    assert!(!spec.responses.supports_input_item("item_reference"));
    assert!(!spec.responses.supports_custom_tools());
}

#[test]
fn missing_capabilities_default_to_full() {
    let catalog = fixture_catalog();
    let spec = ProviderSpec::from_provider_type(&catalog, "relay");
    assert!(spec.responses.supports_input_item("custom_tool_call"));
    assert!(spec.responses.supports_custom_tools());
    assert!(!spec.responses.supports_input_item("item_reference"));
}
```

如果 `fixture_catalog` 没有 `commandcode`，在测试 fixture 目录增加一个同能力条目；不要改生产目录只为测试。

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p prelay-server codec::providers::spec::capabilities::tests::commandcode_is_core_only_for_responses_items -v`

Expected: 编译失败，`ProviderSpec` 没有 `responses`。

- [ ] **Step 3: 实现能力类型**

在 `capabilities.rs` 增加：

```rust
use std::collections::BTreeSet;

use crate::domain::catalog::CatalogResponsesCapabilities;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponsesCapabilities {
    input_items: BTreeSet<String>,
    tool_types: BTreeSet<String>,
    stores_responses: bool,
}

impl ResponsesCapabilities {
    pub fn full() -> Self {
        Self::from_parts(
            [
                "message",
                "function_call",
                "function_call_output",
                "reasoning",
                "custom_tool_call",
                "custom_tool_call_output",
            ],
            ["function", "custom"],
            false,
        )
    }

    pub fn core() -> Self {
        Self::from_parts(
            ["message", "function_call", "function_call_output", "reasoning"],
            ["function"],
            false,
        )
    }

    pub fn from_catalog(raw: Option<&CatalogResponsesCapabilities>) -> Self {
        match raw {
            Some(raw) => Self::from_parts(
                raw.input_items.iter().map(String::as_str),
                raw.tool_types.iter().map(String::as_str),
                raw.stores_responses,
            ),
            None => Self::full(),
        }
    }

    fn from_parts(
        input_items: impl IntoIterator<Item = impl AsRef<str>>,
        tool_types: impl IntoIterator<Item = impl AsRef<str>>,
        stores_responses: bool,
    ) -> Self {
        Self {
            input_items: input_items.into_iter().map(|item| item.as_ref().to_string()).collect(),
            tool_types: tool_types.into_iter().map(|item| item.as_ref().to_string()).collect(),
            stores_responses,
        }
    }

    pub fn supports_input_item(&self, item_type: &str) -> bool {
        self.input_items.contains(item_type)
    }

    pub fn supports_tool_type(&self, tool_type: &str) -> bool {
        self.tool_types.contains(tool_type)
    }

    pub fn supports_custom_tools(&self) -> bool {
        self.supports_tool_type("custom")
    }

    pub fn stores_responses(&self) -> bool {
        self.stores_responses
    }
}
```

扩展 `ProviderSpec`：

```rust
pub struct ProviderSpec {
    pub supported_protocols: Vec<UpstreamProtocol>,
    pub responses: ResponsesCapabilities,
}

impl ProviderSpec {
    pub fn from_provider_type(catalog: &ProviderCatalog, provider_type: &str) -> Self {
        let entry = catalog.provider(provider_type);
        Self {
            supported_protocols: catalog_protocols(catalog, provider_type),
            responses: ResponsesCapabilities::from_catalog(
                entry.and_then(|provider| provider.responses.as_ref()),
            ),
        }
    }

    pub fn from_provider_config(catalog: &ProviderCatalog, provider: &ProviderConfig) -> Self {
        Self::from_provider_type(catalog, &provider.provider_type)
    }
}
```

`upstream_for_downstream` 不变；删除旧的 `from_provider_config` 实现，避免两套逻辑。

在 `prelay-server/src/codec/providers/spec/mod.rs` 的 `pub use capabilities::{...}` 中加入 `ResponsesCapabilities`，供路由层和预检模块使用。

- [ ] **Step 4: 运行测试确认通过**

Run: `cargo test -p prelay-server codec::providers::spec::`

Expected: 全部通过。

- [ ] **Step 5: 提交**

```bash
git -C prelay-server add src/codec/providers/spec/capabilities.rs
git -C prelay-server commit -m "feat(providers): carry responses capabilities through provider spec"
```

---

### Task 4: 接入点投影有效 apply_patch 工具类型

**Files:**
- Create: `prelay-server/src/service/endpoint_capabilities.rs`
- Modify: `prelay-server/src/service/mod.rs`
- Modify: `prelay-server/src/inbound/api/endpoints.rs:26-125`
- Test: `prelay-server/src/service/endpoint_capabilities.rs` 的 `#[cfg(test)]`
- Test: `prelay-server/tests/management/endpoint_capabilities.rs`

**Interfaces:**
- Consumes: `EndpointResponse`、`ProviderResponse`、`ProviderCatalog`。
- Produces: `effective_apply_patch_tool_types(&EndpointResponse, &[ProviderResponse], &ProviderCatalog) -> BTreeMap<String, Option<String>>`。

- [ ] **Step 1: 写失败测试**

在 `endpoint_capabilities.rs` 测试模块构造：

- 一个 `deepseek-flash` 模型组，绑定 `relay`（full）和 `commandcode`（core）两个供应商，断言投影为 `Some("function")`。
- 只绑定 `relay`，断言为 `None`（沿用目录 `freeform`）。
- 供应商 id 找不到对应 provider_type，断言 fail closed 为 `Some("function")`。

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p prelay-server service::endpoint_capabilities::`

Expected: 编译失败，模块不存在。

- [ ] **Step 3: 实现投影**

新建 `prelay-server/src/service/endpoint_capabilities.rs`：

```rust
use std::collections::BTreeMap;

use prelay_protocol::{EndpointResponse, ProviderResponse};

use crate::{codec::providers::spec::ProviderSpec, domain::catalog::ProviderCatalog};

pub(crate) fn effective_apply_patch_tool_types(
    endpoint: &EndpointResponse,
    providers: &[ProviderResponse],
    catalog: &ProviderCatalog,
) -> BTreeMap<String, Option<String>> {
    let provider_types: BTreeMap<&str, &str> = providers
        .iter()
        .map(|provider| (provider.id.as_str(), provider.provider_type.as_str()))
        .collect();
    let mut by_model: BTreeMap<&str, Vec<Option<&str>>> = BTreeMap::new();
    for model in &endpoint.models {
        by_model
            .entry(model.model_name.as_str())
            .or_default()
            .push(provider_types.get(model.provider_id.as_str()).copied());
    }

    by_model
        .into_iter()
        .map(|(model_name, provider_types)| {
            let Some(model) = catalog.language_model(model_name) else {
                return (model_name.to_string(), None);
            };
            if model.apply_patch_tool_type.as_deref() != Some("freeform") {
                return (model_name.to_string(), None);
            }
            let all_support_custom = provider_types.iter().all(|provider_type| {
                provider_type
                    .map(|provider_type| {
                        ProviderSpec::from_provider_type(catalog, provider_type)
                            .responses
                            .supports_custom_tools()
                    })
                    .unwrap_or(false)
            });
            (
                model_name.to_string(),
                (!all_support_custom).then(|| "function".to_string()),
            )
        })
        .collect()
}
```

在 `prelay-server/src/service/mod.rs` 增加 `pub mod endpoint_capabilities;`。使用现有 `ProviderCatalog::language_model` 查询，不要复制目录索引。

- [ ] **Step 4: 接入点 API 填充有效值**

在 `endpoints.rs` 增加：

```rust
async fn enrich_endpoint_capabilities(
    state: &AppState,
    identity_id: &str,
    endpoint: &mut EndpointResponse,
) -> Result<(), ApiError> {
    let providers = state
        .storage
        .list_visible_providers(identity_id, Some(&state.provider_catalog))
        .await?;
    let effective = crate::service::endpoint_capabilities::effective_apply_patch_tool_types(
        endpoint,
        &providers,
        &state.provider_catalog,
    );
    for model in &mut endpoint.models {
        model.effective_apply_patch_tool_type = effective.get(&model.model_name).cloned().flatten();
    }
    Ok(())
}
```

在 `list` 中对每个 endpoint 调用；在 `create`、`get_one`、`update`、`regenerate_token` 中，先保存响应到可变变量，调用 `enrich_endpoint_capabilities`，再返回。

- [ ] **Step 5: 写 API 回归测试**

在 `tests/management/endpoint_capabilities.rs` 覆盖：

- full + core 同模型 → `effective_apply_patch_tool_type == Some("function")`。
- 只有 full → `None`。
- 另一身份读取该接入点仍返回 404（沿用现有隔离测试写法）。

- [ ] **Step 6: 运行测试确认通过**

Run: `cargo test -p prelay-server --test management endpoint_capabilities -v`

Expected: 全部通过。

- [ ] **Step 7: 提交**

```bash
git -C prelay-server add src/service/endpoint_capabilities.rs src/service/mod.rs src/inbound/api/endpoints.rs tests/management
git -C prelay-server commit -m "feat(endpoints): project effective apply_patch tool type"
```

---

### Task 5: 客户端合并接入点有效能力

**Files:**
- Modify: `prelay-client/app/types/relay.ts:163-171`
- Modify: `prelay-client/app/utils/model/endpoints.ts:1-90`
- Test: `prelay-client/tests/endpoint-models.test.ts`

**Interfaces:**
- Consumes: `EndpointModel.effective_apply_patch_tool_type?: string | null`。
- Produces: `groupEndpointModels` 返回的 `catalogModel` 带接入点覆盖后的 `apply_patch_tool_type`。

- [ ] **Step 1: 写失败测试**

在 `endpoint-models.test.ts` 增加两个测试：

```ts
test("接入点有效补丁工具类型覆盖目录模型", () => {
  setModelCatalog({
    language_models: [{ id: "deepseek-flash", display_name: "DeepSeek", apply_patch_tool_type: "freeform" }],
    image_generation_models: [],
    providers: [],
  });
  const [group] = groupEndpointModels([
    { provider_id: "full", upstream_model: "deepseek/deepseek-v4.1-flash", model_name: "deepseek-flash" },
    {
      provider_id: "strict",
      upstream_model: "deepseek/deepseek-v4.1-flash",
      model_name: "deepseek-flash",
      effective_apply_patch_tool_type: "function",
    },
  ]);
  expect(group?.catalogModel?.apply_patch_tool_type).toBe("function");
});

test("没有有效覆盖时保留目录模型原值", () => {
  setModelCatalog({
    language_models: [{ id: "deepseek-flash", display_name: "DeepSeek", apply_patch_tool_type: "freeform" }],
    image_generation_models: [],
    providers: [],
  });
  const [group] = groupEndpointModels([
    { provider_id: "full", upstream_model: "deepseek/deepseek-v4.1-flash", model_name: "deepseek-flash" },
  ]);
  expect(group?.catalogModel?.apply_patch_tool_type).toBe("freeform");
});
```

- [ ] **Step 2: 运行测试确认失败**

Run: `bun test tests/endpoint-models.test.ts`

Expected: 第一个测试失败，`apply_patch_tool_type` 仍为 `freeform`。

- [ ] **Step 3: 增加字段并合并**

在 `relay.ts` 的 `EndpointModel` 增加：

```ts
  effective_apply_patch_tool_type?: string | null;
```

在 `endpoints.ts` 增加辅助函数：

```ts
function effectiveCatalogModel(
  catalogModel: CatalogModelResponse | undefined,
  models: EndpointModelLike[],
) {
  if (!catalogModel) return catalogModel;
  const override = models
    .map((model) => model.effective_apply_patch_tool_type)
    .find((value): value is string => Boolean(value));
  return override ? { ...catalogModel, apply_patch_tool_type: override } : catalogModel;
}
```

在 `groupEndpointModels` 返回前合并：

```ts
  for (const group of groups.values()) {
    group.catalogModel = effectiveCatalogModel(
      group.catalogModel,
      group.mappings.map(({ model }) => model),
    );
  }
```

确保 `endpointCatalogModels(endpoint)` 继续使用 `groupEndpointModels`，因此自动带上覆盖值。

- [ ] **Step 4: 运行测试确认通过**

Run: `bun test tests/endpoint-models.test.ts`

Expected: 全部通过。

- [ ] **Step 5: 提交**

```bash
git -C prelay-client add app/types/relay.ts app/utils/model/endpoints.ts tests/endpoint-models.test.ts
git -C prelay-client commit -m "feat(endpoints): merge effective apply_patch tool type"
```

---

### Task 6: 原生 Responses 输入项预检

**Files:**
- Create: `prelay-server/src/codec/providers/responses/preflight.rs`
- Modify: `prelay-server/src/codec/providers/responses.rs`
- Modify: `prelay-server/src/inbound/v1/endpoint_resolver.rs:1-55`
- Modify: `prelay-server/src/inbound/v1/responses/candidate.rs`
- Modify: `prelay-server/src/inbound/v1/responses/native.rs:30-80`
- Modify: `prelay-server/src/inbound/v1/candidates.rs:100-125`
- Modify: `prelay-server/src/domain/activity/error_code.rs:1-30`
- Test: `preflight.rs` 的 `#[cfg(test)]`
- Test: `prelay-server/src/inbound/v1/responses/tests/preflight.rs`

**Interfaces:**
- Consumes: `ResponsesCapabilities`。
- Produces: `validate_responses_input(payload: &Value, input_items: &[Value], capabilities: &ResponsesCapabilities, provider_name: &str) -> Result<(), AppError>`。
- Produces: `ResolvedEndpointProvider.responses: ResponsesCapabilities`。

- [ ] **Step 1: 写失败测试**

在 `preflight.rs` 覆盖：

- core + `custom_tool_call` → 错误包含 `custom_tool_call` 和供应商名。
- core + 四类标准 item → 通过。
- full + `item_reference` → 拒绝（Prelay 强制 `store=false`，引用不可解析）。
- core + `tools:[{type:"custom"}]` → 错误包含 `tool:custom`。

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p prelay-server codec::providers::responses::preflight::`

Expected: 编译失败，模块不存在。

- [ ] **Step 3: 实现预检**

新建 `preflight.rs`：

```rust
use std::collections::BTreeSet;

use serde_json::Value;

use crate::{codec::providers::spec::ResponsesCapabilities, error::AppError};

pub fn validate_responses_input(
    payload: &Value,
    input_items: &[Value],
    capabilities: &ResponsesCapabilities,
    provider_name: &str,
) -> Result<(), AppError> {
    let mut unsupported = BTreeSet::new();
    for item in input_items {
        let item_type = item.get("type").and_then(Value::as_str).unwrap_or("message");
        if !capabilities.supports_input_item(item_type) {
            unsupported.insert(item_type.to_string());
        }
    }
    if let Some(tools) = payload.get("tools").and_then(Value::as_array) {
        for tool in tools {
            let tool_type = tool.get("type").and_then(Value::as_str).unwrap_or("function");
            if !capabilities.supports_tool_type(tool_type) {
                unsupported.insert(format!("tool:{tool_type}"));
            }
        }
    }
    if unsupported.is_empty() {
        return Ok(());
    }
    Err(AppError::openai_unsupported_provider_item(provider_name, &unsupported))
}
```

在 `responses.rs` 增加 `pub mod preflight;`。

在 `error.rs` 增加：

```rust
pub(crate) fn openai_unsupported_provider_item(
    provider_name: &str,
    unsupported: &std::collections::BTreeSet<String>,
) -> Self {
    Self::OpenAi {
        status: StatusCode::BAD_REQUEST,
        error_type: "invalid_request_error",
        code: "unsupported_provider_item",
        param: Some("input"),
        message: format!(
            "provider {provider_name} does not support Responses items: {}; start a new session or select a compatible provider",
            unsupported.iter().cloned().collect::<Vec<_>>().join(", ")
        ),
    }
}
```

- [ ] **Step 4: 路由层携带能力并调用预检**

在 `ResolvedEndpointProvider` 增加 `responses: ResponsesCapabilities`，构造时填 `provider_spec.responses.clone()`。`candidate.rs` 把它传入 `NativeResponseRequest`；在 `NativeResponseRequest` 增加 `responses: ResponsesCapabilities` 字段。`native.rs` 在 `prepare_native_input` 之后、编码之前调用预检。

预检失败时先按现有失败活动写法记录 `record_completed_turn`：`status="failed"`、`http_status=400`、`error_code=Some(ActivityErrorCode::UNSUPPORTED_PROVIDER_ITEM)`、`error_message=Some(error_message)`，再返回错误。`error_message` 复用现有 `upstream_error_details(&error)` 的 message，不要复制错误格式。不要继续尝试下一个候选。

`UNSUPPORTED_PROVIDER_ITEM` 的服务端活动码在本步一并加入 `src/domain/activity/error_code.rs`（并更新 `ALL`）；Task 8 只补客户端文案和回归测试，避免 Task 6 依赖后置任务。

- [ ] **Step 5: 更新 fixture 和集成测试**

在 `candidates.rs` 的 `provider()` fixture 增加 `responses: ResponsesCapabilities::full()`。新增集成测试：

- core 供应商 + `custom_tool_call` → 400，上游 mock 未被调用。
- full 供应商 + `custom_tool_call` → 上游收到原 item。
- core 供应商 + 四类 item → 正常转发。

- [ ] **Step 6: 运行测试确认通过**

Run: `cargo test -p prelay-server inbound::v1::responses::`

Expected: 全部通过。

- [ ] **Step 7: 提交**

```bash
git -C prelay-server add src/codec/providers/responses.rs src/codec/providers/responses/preflight.rs src/error.rs src/inbound/v1/endpoint_resolver.rs src/inbound/v1/responses src/inbound/v1/candidates.rs src/domain/activity/error_code.rs
git -C prelay-server commit -m "feat(responses): preflight provider input item capabilities"
```

---

### Task 7: 收紧 failover 语义

**Files:**
- Modify: `prelay-server/src/error.rs:101-118`
- Test: `prelay-server/src/inbound/v1/candidates.rs` 的 `#[cfg(test)]`

**Interfaces:**
- Produces: `is_failoverable_upstream` 只对连接失败、408、429、5xx 和 `UpstreamInvalidResponse` 返回 true。

- [ ] **Step 1: 写失败测试**

在 `candidates.rs` 增加：

```rust
#[tokio::test]
async fn request_shape_errors_stop_the_candidate_loop() {
    let registry = FailoverRegistry::default();
    let tried = Arc::new(Mutex::new(Vec::new()));
    let seen = tried.clone();

    let result = run_endpoint_model_candidates(
        vec![provider("a"), provider("b")],
        &registry,
        AppError::BadRequest("no candidate".to_string()),
        |_| async { Ok::<_, AppError>(crate::service::quota::ReservationGuard::none()) },
        move |candidate| {
            let seen = seen.clone();
            async move {
                seen.lock().expect("tried").push(candidate.provider.id);
                Err::<&str, _>(upstream_error(400))
            }
        },
    )
    .await;

    assert!(result.is_err());
    assert_eq!(*tried.lock().expect("tried"), vec!["a"]);
}

#[tokio::test]
async fn capacity_errors_try_the_next_candidate() {
    let registry = FailoverRegistry::default();
    let tried = Arc::new(Mutex::new(Vec::new()));
    let seen = tried.clone();

    let result = run_endpoint_model_candidates(
        vec![provider("a"), provider("b")],
        &registry,
        AppError::BadRequest("no candidate".to_string()),
        |_| async { Ok::<_, AppError>(crate::service::quota::ReservationGuard::none()) },
        move |candidate| {
            let seen = seen.clone();
            async move {
                let id = candidate.provider.id;
                seen.lock().expect("tried").push(id.clone());
                if id == "a" {
                    Err(upstream_error(429))
                } else {
                    Ok("ok")
                }
            }
        },
    )
    .await;

    assert_eq!(result.expect("second candidate answers").1, "b");
    assert_eq!(*tried.lock().expect("tried"), vec!["a", "b"]);
}
```

- [ ] **Step 2: 运行测试确认失败**

Run: `cargo test -p prelay-server inbound::v1::candidates::tests::request_shape_errors_stop_the_candidate_loop -v`

Expected: 失败，当前 400 会继续尝试 `b`。

- [ ] **Step 3: 收窄判定**

把 `error.rs` 的：

```rust
    pub fn is_failoverable_upstream(&self) -> bool {
        matches!(
            self,
            Self::Upstream { .. } | Self::UpstreamInvalidResponse { .. }
        )
    }
```

改为：

```rust
    pub fn is_failoverable_upstream(&self) -> bool {
        self.is_retryable_upstream() || matches!(self, Self::UpstreamInvalidResponse { .. })
    }
```

- [ ] **Step 4: 运行测试确认通过**

Run: `cargo test -p prelay-server inbound::v1::candidates::`

Expected: 全部通过。

- [ ] **Step 5: 提交**

```bash
git -C prelay-server add src/error.rs src/inbound/v1/candidates.rs
git -C prelay-server commit -m "fix(failover): do not retry request shape errors across providers"
```

---

### Task 8: 客户端错误文案与活动码回归

**Files:**
- Modify: `prelay-client/app/utils/errors.ts:73-160`
- Test: `prelay-client/tests/error-text.test.ts:60-80`

**Interfaces:**
- Produces: 客户端 `activityErrorMessages.unsupported_provider_item`。

- [ ] **Step 1: 写失败测试**

在 `prelay-client/tests/error-text.test.ts` 的活动错误码列表加入 `unsupported_provider_item`，并断言 `activityErrorText("unsupported_provider_item")` 返回非空中文文案。

- [ ] **Step 2: 运行测试确认失败**

Run: `bun test tests/error-text.test.ts`

Expected: 新错误码没有文案，断言失败。

- [ ] **Step 3: 增加客户端文案**

`ActivityErrorCode::UNSUPPORTED_PROVIDER_ITEM` 和 `ALL` 已在 Task 6 Step 4 加入。这里只在 `prelay-client/app/utils/errors.ts` 的 `activityErrorMessages` 增加：

```ts
  unsupported_provider_item:
    "当前供应商不支持这次会话里的输入项，请新开会话或换用支持的供应商。",
```

如果 `errorMessages` 也按错误码展示，再增加一条同样的短文案。

- [ ] **Step 4: 运行测试确认通过**

Run: `bun test tests/error-text.test.ts`

Expected: 全部通过。

- [ ] **Step 5: 提交**

```bash
git -C prelay-client add app/utils/errors.ts tests/error-text.test.ts
git -C prelay-client commit -m "feat(errors): explain unsupported provider items"
```

---

### Task 9: 文档与迁移说明

**Files:**
- Modify: `prelay-server/README.md`（“Responses 协议”“上游故障转移”附近）
- Modify: `prelay-server/docs/architecture/provider-catalog.md`

**Interfaces:**
- Produces: 供应商能力块、接入点能力交集、预检错误、400 不 failover 的稳定说明。

- [ ] **Step 1: 更新 README**

增加以下事实：

```text
- 供应商目录的 [providers.responses] 声明该上游原生 Responses 可接受的 input item 和 tool 类型；缺省按 full 处理。
- 接入点对外暴露的 apply_patch_tool_type 取该模型全部候选供应商的交集：只有全部支持 custom tool 时才暴露 freeform，否则投影为 function。
- 原生 Responses 转发前按供应商能力做本地预检；item_reference、compaction、agent_message、configuration_update 等默认不可移植项会本地返回 unsupported_provider_item，不发给上游。
- 只有连接失败、408、429、5xx 和无法解析的上游响应会切换候选；400/403 等请求形态错误直接返回。
- 现有会话如果已经包含 custom_tool_call 历史，需要新开会话进入修正后的能力视图；本版本不做 custom_tool_call ↔ function_call 的双向翻译。
```

- [ ] **Step 2: 更新 provider-catalog 文档**

增加 `[providers.responses]` 的字段说明、允许值、缺省语义，以及 `commandcode` 的 core-only 示例。

- [ ] **Step 3: 检查文档**

Run: `git -C prelay-server diff --check`

Expected: 无输出。

- [ ] **Step 4: 提交**

```bash
git -C prelay-server add README.md docs/architecture/provider-catalog.md
git -C prelay-server commit -m "docs: describe provider responses capabilities"
```

---

### Task 10: 旧会话 custom tool 翻译（独立计划，不在本计划交付）

只有在确认“必须让已有 `custom_tool_call` 会话无缝继续”后，才另立计划。范围包括：

- `custom_tool_call` → `function_call`、`custom_tool_call_output` → `function_call_output` 的请求转换。
- custom tool 定义 → function tool 定义的 schema 转换。
- 上游 `function_call` 输出及 SSE 事件 → 客户端 `custom_tool_call` 的反向转换。
- 响应状态保存与跨供应商重放的一致性。
- 非流式、流式、工具调用配对、多轮续接的回归测试。

本计划不实现这些内容；不要在本计划的任务里夹带翻译层。

该独立翻译层曾按上述范围落地，随后按已确认的产品边界撤回：服务端不再翻译
custom 工具、不缓存工具名，custom 工具在该 Provider 上按上游 `400` 处理。

---

## 验证矩阵

- 协议：`cargo test -p prelay-protocol`
- 服务端格式：`cargo fmt --check`
- 服务端 lint：`cargo clippy --all-targets --all-features -- -D warnings`
- 服务端测试：`cargo test -p prelay-server`
- 客户端格式/类型：`bun run lint && bun run typecheck`
- 客户端测试：`bun test`
- 端到端：
  1. 配置一个接入点，绑定 full 供应商和 `commandcode`，同一模型 `deepseek-flash`。
  2. 同步 Codex 模型目录，确认 `models.json` 中该模型 `apply_patch_tool_type` 为 `function`。
  3. 用 Codex 跑一轮 `apply_patch`，再强制切换供应商，确认不再出现上游 400。
  4. 只绑定 full 供应商的接入点仍为 `freeform`，OpenAI/Azure 原生直通请求体除 `model`/`store`/`previous_response_id` 外不变。
  5. 打开一个旧的 `custom_tool_call` 会话，切到 core 供应商，确认返回本地 `unsupported_provider_item`，且活动里不出现第二个候选的上游请求。

## 交付边界

- 本计划让新会话获得正确的接入点能力视图，并让旧会话得到明确错误。
- 本计划不保证旧会话无缝继续；需要该能力时执行 Task 10 的独立计划。
- 本计划不改变 `store=false`、`previous_response_id`、活动正文和统计契约。
- 三个仓库分别提交；推送、发布、tag 和部署均需另行授权。
