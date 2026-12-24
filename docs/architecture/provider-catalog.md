# 供应商与模型目录

## 模型类别

语言模型和图像生成模型是不同的领域对象，不使用 `model_type` 在同一个模型结构内区分。

- 语言模型用于 `/v1/responses`、`/v1/chat/completions` 和 Codex 模型目录生成，拥有上下文窗口、思考档位与工具元数据。
- 图像生成模型只用于 `/v1/images/generations`，拥有输入输出模态、尺寸、质量、背景、输出格式与编辑能力。

服务启动时从当前工作目录下的 `config/catalog` 读取目录。容器工作目录为 `/app`，因此使用 `/app/config/catalog`；本地调试时使用项目根目录的 `config/catalog`。目录无效时服务拒绝启动。

## 配置目录

配置目录包含三份文件：

```text
models/language.toml
models/image-generation.toml
providers.toml
```

它们不包含 API Key、Endpoint Token、设备凭据或数据库内容。

目录条目按稳定标识排序：`models/language.toml` 与 `models/image-generation.toml` 的模型块按 `vendor_id` 首字母分组，同厂商按新版本到旧版本；`providers.toml` 的供应商块按 `id` 首字母排序，供应商的模型引用保持模型目录中的厂商与版本顺序。

`models/instructions/` 目录按语言模型 id 存放 `<id>.md` 基础指令，并以 `_default.md` 作为没有专属基础指令时的默认指令；加载时只按文件名精确查找，不扫描目录。基础指令文件内容按原文读取，不做裁剪。

### 语言模型

`models/language.toml` 的字段顺序固定如下：

```toml
id = "模型标识"
vendor_id = "openai"
display_name = "模型展示名称"
description = "模型描述"
reasoning_efforts = ["low", "high"]
default_reasoning_effort = "high"
context_window = 1048576
max_context_window = 1048576
effective_context_window_percent = 95
input_modalities = ["text", "image"]
supports_parallel_tool_calls = true
supports_reasoning_summaries = true
supports_image_detail_original = true
support_verbosity = true
default_verbosity = "low"
apply_patch_tool_type = "freeform"
web_search_tool_type = "text"
supports_search_tool = false
truncation_policy = { mode = "tokens", limit = 10000 }
reasoning_summary_format = "experimental"
default_reasoning_summary = "none"
shell_type = "shell_command"
visibility = "list"
supported_in_api = true
priority = 0
base_instructions = "基础指令"
experimental_supported_tools = []
minimal_client_version = "0.144.0"
```

`vendor_id` 是模型厂商的稳定标识，用于界面识别和厂商图标映射；它与提供调用渠道的供应商 ID 不同，一个模型可以经多个供应商提供。字段缺省表示未声明，配置时不能带首尾空白。

官方资料未明确的字段以英文键名注释保留；缺省表示能力未知，不由客户端推断为具体能力。`reasoning_efforts` 只能使用 `none`、`minimal`、`low`、`medium`、`high`、`xhigh` 或 `max`；配置默认思考强度时必须同时给出非空档位列表，且 `default_reasoning_effort` 必须包含在该列表中。默认思考强度由服务端目录维护，客户端用户设置可以覆盖它。目录约定：可选档位超过三档时默认使用 `high`，三档或更少时使用列表中的最高档。`context_window` 填写模型官方总上下文，`max_context_window` 填写可手动调大的硬上限，且不得小于 `context_window`。`effective_context_window_percent` 为输出、推理和自动压缩预留余量，真实模型必须显式声明；客户端按 `context_window × 比例` 计算 Codex 的自动压缩触发点，未声明时按 90% 处理。当前百万级窗口模型统一使用 60%，GLM-5.4 按官方 Coding Plan 建议使用 50%；彩蛋模型不参与该约定。`support_verbosity` 与 `truncation_policy` 是 Codex 模型档案的必填字段：任何条目缺其一，客户端写出的 `model_catalog_json` 会被 Codex 整体拒绝解析；其余字段缺省表示能力未知，由 Codex 按内置默认值处理。

目录条目默认不配置 `base_instructions`：缺省或为空白时，加载器依次使用 `models/instructions/<id>.md` 与 `models/instructions/_default.md`；条目显式填写的值优先于这两份基础指令，均为空时保持空。

`supports_search_tool` 是独立于 `web_search_tool_type` 的模型能力：前者决定 Codex 是否启用 `tool_search`、MCP 工具是否延迟加载，后者只描述托管网页搜索回传的内容类型。缺省按 `false` 处理，只有确实实现 Codex `tool_search` 语义的上游才声明 `true`。

### 图像生成模型

`models/image-generation.toml` 只保留图像生成能力，字段顺序固定如下：

```toml
id = "模型标识"
vendor_id = "openai"
display_name = "模型展示名称"
description = "模型描述"
input_modalities = ["text", "image"]
output_modalities = ["image"]
sizes = ["1024x1024"]
quality_options = ["standard", "high"]
background_options = ["transparent", "opaque"]
output_formats = ["png", "jpeg"]
supports_editing = true
supports_mask = true
supports_reference_images = true
visibility = "list"
supported_in_api = true
priority = 0
```

图像生成目录不接受上下文、思考、Shell、补丁、工具或 Codex 字段。`output_modalities` 当前只接受 `image`；官方资料未明确的能力继续以字段名注释保留。

### 供应商

每个 `providers.toml` 条目按两类模型分别引用：

```toml
[[providers]]
id = "example"
name = "Example Provider"
auth_scheme = "bearer"
base_url = "https://provider.example"
protocols = ["chat_completions", "responses", "images_generations"]
language_models = ["gpt-6.1-sol"]
image_generation_models = ["gpt-image-2"]

[providers.protocol_base_urls]
chat_completions = "https://provider.example/v1"
images_generations = "https://provider.example/v1"
```

`protocols` 必须按 `chat_completions`、`responses`、`images_generations` 的相对顺序排列。图像生成模型引用存在时，供应商必须声明 `images_generations`。两类引用分别只能指向对应目录中的模型，不能重复或交叉引用。

供应商条目可以声明可选的可信度分级，取值为 `AAA`、`AA`、`A`、`B`、`C`，缺省表示未评级：

```toml
[[providers]]
id = "deepseek"
rating = "AA"
```

评级是内部选型标签，各档含义由目录维护者自行约定，与金融信用评级无关。它只随目录接口下发给客户端展示，不参与路由、鉴权、额度或故障切换；未知取值会让服务在启动时拒绝该目录。

同一模型在不同平台的上游名称不同时，供应商条目补充该供应商使用的上游模型名，其余情况不需要声明：

```toml
[[providers]]
id = "tokenharbor"
language_models = ["k3"]

[providers.upstream_model_names]
k3 = "kimi-k3"
```

映射的键必须是该供应商已引用的模型 id，值为该平台实际接受的上游模型名；引用未声明的模型或空值都会让服务拒绝启动。模型身份、能力、显示名和对外模型名始终以目录模型 id 为准，接入点保存的上游名只用于发往上游的请求，因此同一个模型在不同供应商处可以各自解析到不同的上游名。

供应商支持的上游协议只由目录决定：服务端在运行期按 `providers.toml` 的 `protocols` 判定可用协议，管理 API 不接受客户端提交的协议集合。目录里没有的 `provider_type` 属于无效数据，服务启动时直接拒绝并列出对应供应商。目录为某协议声明了 `[providers.protocol_base_urls]` 时，该地址以目录为准：服务端在启动时把它对齐写回供应商记录（覆盖旧值），客户端表单对这些协议只读展示；目录未声明的协议地址仍可在记录上覆盖，留空表示使用该供应商记录的 base_url。目录条目内部的某个协议地址移除时，记录里的已有值保留不变。

供应商条目用 `status` 声明生命周期：缺省 `active`，`deprecated` 表示弃用缓冲，`retired` 表示退役。弃用期间已有供应商继续按目录协议服务，但不能新建、编辑或调整分享配置，只能删除。退役条目不会出现在目录接口中；服务启动时以事务删除对应供应商、分享、接入点模型和路由，随后应从目录删除该条目。目录里完全不存在的 `provider_type` 视为无效数据，服务拒绝启动并列出记录。

供应商需要经代理访问上游时，在条目上加 `proxy_url`（只支持 `http`/`https`，留空表示直连）：

```toml
[[providers]]
id = "tokenharbor"
proxy_url = "http://127.0.0.1:7890"
```

代理属于目录配置，重启后生效；该供应商的协议转发、连通性检查和协议测试都会经过这个代理，同一个代理地址共用一个 HTTP 客户端连接池。

### 模型清单

目录条目回答"这个供应商类型可以提供哪些模型"，供应商记录回答"这家供应商启用了哪些模型"。供应商创建时缺省启用目录条目的全部模型，客户端用目录条目作为可选清单让用户逐个选择；之后两者不再自动同步：

- 目录新增模型不会自动生效，需要在供应商编辑页启用。
- 目录移除模型不影响已保存的供应商，存量接入点继续可用；但再次保存该供应商时，清单里已不在目录条目中的模型必须先移除，否则拒绝保存并指出具体模型。
- 供应商类型整体下架后，该供应商只读：现有模型继续可用，不能再编辑，只能删除。

接入点保存校验、`/v1/models` 与请求解析都按供应商自己的清单判定，因此清单之外的模型既不能被配置，也不会被返回或转发。客户端的编辑界面把供应商清单与目录条目比对，区分"已启用""未启用""目录已下架"三种状态，只有前两种可以切换。

服务启动时按目录对账接入点模型：供应商记录已不存在、或模型不在该供应商的清单里时，删除对应的接入点模型与候选路由；供应商上游名变化时，按目录映射回填接入点保存的上游名。

## 接口边界

认证后的目录接口分别返回供应商或单类模型数组：

```text
GET /api/catalog/providers
GET /api/catalog/providers/{provider_id}
GET /api/catalog/models/language
GET /api/catalog/models/language/{model_id}
GET /api/catalog/models/image-generation
GET /api/catalog/models/image-generation/{model_id}
```

供应商目录对象使用 `language_models` 与 `image_generation_models` 引用两类模型。语言模型响应保留完整 Codex 目录元数据；图像生成模型响应只返回图像生成字段。

接入点模型列表也按调用类别拆分：

| 路径 | 内容 |
| --- | --- |
| `GET /v1/models` | 当前接入点已配置的语言模型，返回 OpenAI 标准模型对象字段，`id` 为目录模型 id |
| `POST /v1/images/generations` | 仅解析图像生成模型候选 |

`/v1/responses` 与 `/v1/chat/completions` 仅解析语言模型候选。服务端按候选的目录模型 id 在启动时加载的目录中判定类别，发往上游时再替换为该供应商的上游模型名，因此同一接入点的模型不会同时进入语言与图像生成链路。

## 目录生成

Codex 的 `models.json` 只应消费 `language_models`。图像生成模型不生成 Codex 模型目录项，也不携带语言模型的空字段占位。

目录不热重载。修改任一 TOML 文件后需要重启服务，使模型分类、供应商引用与接口输出在同一个启动配置中生效。
