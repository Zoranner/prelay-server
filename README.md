# prelay-server

`prelay-server` 是 Rust/Axum 协议桥接服务。它按身份隔离配置、加密保存供应商密钥，并将 AI 工具请求转发到上游 Provider。

管理 API DTO、稳定错误码和 Bruno 协议集合由 `prelay-protocol` 唯一维护。服务端通过 [`crates/protocol`](crates/protocol/) submodule 使用该仓；当前 checkout 中的请求路径、鉴权方式和示例见 [协议集合](crates/protocol/docs/protocol/)。本仓只记录运行、部署和安全边界。

## 运行

首次从 Git 获取源码后初始化协议子模块：

```text
git submodule update --init --recursive
```

服务端必须配置 `ENCRYPTION_KEY`。它是 Base64 编码的 32 字节密钥，用于 AES-256-GCM 加密数据库中的 Provider API Key；密钥缺失、格式非法或长度不正确时服务拒绝启动。

生成一个密钥：

```text
openssl rand -base64 32
```

Windows PowerShell：

```powershell
[Convert]::ToBase64String([System.Security.Cryptography.RandomNumberGenerator]::GetBytes(32))
```

本地 `.env` 会在启动时自动加载；已有进程环境变量优先。`DATABASE_URL` 是数据库位置的唯一选择，没有默认值，且只接受 PostgreSQL（`postgres://` 或 `postgresql://`）；其它 scheme 直接拒绝启动。服务首次连接全新空数据库时会初始化当前 schema。已有当前结构会执行 `activity_rollout_v2`：为 `activity_rollouts` 增加线程、窗口和行号字段，移除 `rollout_path` 唯一索引，并删除旧的 `activity_contents`；其它不完整或结构不兼容的数据库仍会被拒绝。

本地调试时，服务从项目根目录的 `config/catalog/` 读取供应商和模型目录。

本地运行时，先准备一个全新空 PostgreSQL 数据库，再直接启动服务：

```powershell
$env:DATABASE_URL = "postgresql://<user>:<password>@<host>:5432/<database>"
$env:ENCRYPTION_KEY = "<Base64-encoded-32-byte-key>"
cargo run
```

默认监听地址为 `0.0.0.0:18080`。`LISTEN_ADDRESS` 可覆盖完整监听地址，例如 `127.0.0.1:18080`，`RUST_LOG` 控制日志过滤。`DATABASE_MAX_CONNECTIONS` 可覆盖默认连接数。

记录路径的基线计时默认不输出。`/v1` 请求的记录已经统一走“WAL 提交 + 后台物化”：非流式在成功返回前等待组提交 `fsync`，流式在首块前提交 `TurnStarted`、在终止事件前提交 `TurnFinished`；活动、线程 JSONL 和 response state 由后台物化器补写，不阻塞请求首字节。采样时把 `RUST_LOG` 设为 `prelay_server=info,prelay_server::recording_timing=debug,tower_http=info`，日志会按 `storage.*`、`activity.*`、`recording.*` 输出 `elapsed_ms`；采样结束后恢复默认过滤，避免长期 debug 日志开销。

启动时及之后每 24 小时会删除连续 90 天未活动身份及其所有配置、会话和日志。

## 供应商代理

需要让某个供应商的上游请求经过代理时，在 `providers.toml` 的对应条目上加一行 `proxy_url`：

```text
[[providers]]
id = "tokenharbor"
name = "Token Harbor"
proxy_url = "http://127.0.0.1:7890"
```

只支持 `http` 与 `https`，留空或不写表示直连。配置后，该供应商的协议转发、连通性检查和协议测试都经过这个代理，其他供应商不受影响；同一个代理地址只建一个 HTTP 客户端，连接池复用。代理地址属于目录配置，改动后需要重启服务生效。没有配置代理的供应商仍走直连，客户端更新下载链路不受影响，仍按 `CLIENT_UPDATE_PROXY` 处理。

## 更新包

服务启动后在后台检查客户端 GitHub Release，并每 6 小时刷新一次 Windows NSIS 安装包缓存；刷新不阻塞服务监听，缓存中已有当前版本的安装包时也不会重复下载。默认仓库是 `Zoranner/prelay-client`；更新根目录由 `UPDATES_DIR` 指定，默认 `updates`（旧 `CLIENT_UPDATE_DIR` 仅在 `UPDATES_DIR` 未设置时作为同一根目录的兼容别名）。`CLIENT_UPDATE_REPOSITORY`（`owner/repository` 格式）和 `CLIENT_UPDATE_PROXY`（仅用于客户端更新检查和安装包下载的 HTTP/HTTPS 代理地址）分别控制仓库和代理。直接运行服务时，代理可以填写 `http://127.0.0.1:7890`；Docker 部署时应填写容器可访问的代理地址。上游请求使用独立的直连 HTTP Client，不读取 `CLIENT_UPDATE_PROXY`。刷新失败时，服务会继续保留并提供最近一次成功缓存的安装包。

更新目录按产品分层：客户端安装包位于 `<UPDATES_DIR>/client/<平台>/<架构>/<版本>/<发布产物原文件名>`，GitHub 刷新只写该目录；智能体安装包位于 `<UPDATES_DIR>/agent/<平台>/<架构>/<版本>/<文件名>`，服务端只读扫描，不自动刷新。两个目录都按版本目录名选择三段数字版本最高者，无需额外清单。原有的 `updates/<平台>/<架构>/...` 客户端缓存需一次性迁移到 `updates/client/<平台>/<架构>/...`。

已注册设备可通过 `GET /api/updates/client` 查询客户端更新、通过 `GET /api/updates/client/download` 下载安装包；通过 `GET /api/updates/agent` 查询智能体安装包、通过 `GET /api/updates/agent/download` 下载智能体安装包。旧客户端使用的 `/api/client-update` 和 `/api/client-update/download` 暂时保留为同一处理器的兼容别名。服务尚未获得有效包时分别返回 `client_update_unavailable` 和 `agent_update_unavailable`；桌面客户端不直接访问 GitHub。

## 部署

Docker Compose 文件位于 `deploy/`。首次部署先创建共享网络，并从模板创建本地环境文件：

```powershell
docker network create prelay
Copy-Item deploy/.env.example deploy/.env
```

`docker network create prelay` 只需执行一次。在 `deploy/.env` 中设置固定的 `ENCRYPTION_KEY`，`DATABASE_URL` 默认指向编排内的 `prelay-postgres` 服务（`postgresql://prelay:prelay@postgres:5432/prelay`）。然后启动服务与数据库：

```powershell
docker compose --env-file deploy/.env -f deploy/docker-compose.yml up -d --pull always
```

编排内的 PostgreSQL 数据保存在宿主机 `deploy/data/postgres`，活动 JSONL 保存在 `deploy/data/sessions`，记录 WAL、checkpoint 和 node-id 保存在 `deploy/data/recording`。容器内服务以 UID 1000 的 `relay` 用户运行；首次部署前需确保这两个数据目录可由该用户写入，否则服务会在启动阶段明确失败。服务首次连接空数据库时初始化当前 schema；已有当前结构会执行 `activity_rollout_v2` 增量迁移，不完整或结构不兼容的数据库不进行其它修复或升级。

升级已有部署前必须同时备份 PostgreSQL 数据、`ACTIVITY_ROLLOUT_DIR` 和 `RECORDING_JOURNAL_DIR`，并确认活动目录与记录目录可由容器用户写入。WAL 是物化完成前的权威记录来源，不能在未排空时单独恢复旧备份；`activity_rollout_v2` 会补齐 `activity_rollouts` 的线程、窗口和行号字段，移除 `rollout_path` 唯一索引；旧活动行没有线程和行号区间。初始化仍会删除旧 `activity_contents` 表，并在 `anthropic_removal_v1` 中删除 Anthropic 活动及其 `activity_rollouts` 索引，由 `responses_legacy_cleanup_v1` 删除 `identity_response_sessions` 中 `legacy_internal_v1` 的历史行；数据库 schema 迁移本身不会移动或删除旧活动级 JSONL 文件，日期目录布局迁移在服务启动时单独执行，失败时启动中止并保留迁移清单。

使用该 Compose 文件时，更新根目录在容器内是 `/app/updates`，对应宿主机的 `deploy/app/updates`。GitHub 不可用时，可将客户端发布产物原文件直接放入 `deploy/app/updates/client/windows/x64/<版本>/`，智能体安装包放入 `deploy/app/updates/agent/windows/x64/<版本>/`，例如 `deploy/app/updates/client/windows/x64/0.2.0/Prelay_0.2.0_x64-setup.exe` 和 `deploy/app/updates/agent/windows/x64/26.1.0/OpenAI.Codex_26.1.0_x64.exe`。

也可以让服务连接外部 PostgreSQL 实例：为服务设置固定的 `ENCRYPTION_KEY`，并将 `DATABASE_URL` 设为该实例中一个全新空数据库的连接串。

Compose 固定拉取 `ghcr.io/zoranner/prelay-server:0.8.10`，并以只读方式挂载 `app/config/catalog/`；目录内必须包含 `providers.toml` 和 `models/` 下的两类模型文件，语言模型的基础指令放在同一目录的 `models/instructions/`。

## 服务边界

- 正式调用入口固定为 `/v1/models`、`/v1/responses` 和 `/v1/chat/completions`，由 Endpoint Token 授权。
- `GET /health` 为无鉴权存活/就绪探针；记录 WAL 处于 `blocked` 时返回 `503`，其余状态返回 `200` 并附带物化进度和积压延迟。
- 管理 API 位于 `/api/*`，由设备凭据授权；`POST /api/identities` 是唯一匿名入口。
- 目录查询位于 `/api/catalog/*`，包括供应商目录和语言模型、图像生成模型目录的列表与详情。
- Provider API Key 只以 `ENCRYPTION_KEY` 加密后保存。数据库、`.env`、加密密钥、设备凭据、Endpoint Token 和真实 Provider API Key 不得提交或记录到日志。
- 服务自身不提供 TLS。暴露到非受信网络时，部署环境必须提供 TLS 与网络访问控制。
- 通用 `/proxy` 入口已移除，不应恢复。

## Responses 状态

`/v1/responses` 的响应 `id` 由 Prelay 生成，格式为 `resp_<uuid>`。客户端只能把这个 ID 用作 `previous_response_id`；上游返回的响应 ID 只作为 `upstream_response_id` 元数据保存。

- `store` 缺省为 `true`。普通响应保存 30 天，过期后按父响应不存在处理。当前 Codex 显式发送 `store=false`，这部分流量不会写入状态表。
- `store=false` 的响应仍返回本地 `resp_` ID，但不保存状态，不能作为下一次请求的 `previous_response_id`。
- 使用 `previous_response_id` 时，服务端按当前身份读取上一轮已完成的精确 input/output items，并与本次输入拼接后发送；上一轮的 `instructions` 不继承。
- 不使用 `previous_response_id` 时按官方 stateless 模式接收完整 `input` 历史。原生 Responses 上游直通保留客户端 input items；活动正文只映射可表示的 message、function call/output 和 reasoning summary/content，`configuration_update`、`item_reference`、compaction 及仅含 `encrypted_content` 的 reasoning 不会伪装成 user 文本。桥接到 Chat Completions 时只接受可表达的子集，并显式拒绝 reasoning、opaque input item、instruction items、assistant phase 等内容。
- `conversation` 尚未实现，请求中出现时返回 `unsupported_parameter`；不能和 `previous_response_id` 同时使用。
- 流式事件中的 `response.id` 和顶层 `response_id` 使用 Prelay ID；输出项的 `item.id`、`item_id` 和 `call_id` 保持上游值。

## 上游故障转移

上游故障转移属于服务端部署策略，不向桌面客户端或最终用户开放。以下变量在启动时读取，修改后需要重启服务：

- `UPSTREAM_TIMEOUT_SECS`：上游读取空闲超时秒数，默认 `300`，必须大于 `0`。每读到一段数据后重新计时，长流式响应不受总时长限制；等待响应头同样受该值约束。
- `UPSTREAM_CONNECT_TIMEOUT_SECS`：上游建立连接（含 TLS 握手）超时秒数，默认 `10`，必须大于 `0`。
- `UPSTREAM_REQUEST_TIMEOUT_SECS`：从候选尝试开始到取得成功响应头/JSON 的总调度预算，默认 `900`，必须大于 `0`。它覆盖额度预留、同候选传输重试、`item_reference` 兼容重试和候选切换；流式响应一旦开始输出，不再受该预算限制。
- `UPSTREAM_MAX_RETRIES`：单次上游 HTTP 交换的额外重试次数，默认 `0`；不会重放已经完成的候选级处理。开启后，生成型 POST 在响应头超时或上游已处理请求时可能被重复提交，只在上游支持幂等或可接受重复生成时启用。
- `UPSTREAM_RETRY_BACKOFF_MS`：重试前等待的毫秒数，默认 `250`，允许为 `0`。
- `UPSTREAM_MAX_CANDIDATES`：单次请求最多尝试的候选上游数，默认不限制，必须大于 `0`。

活动正文按身份和会话线程保存在服务端文件中，路径为 `<ACTIVITY_ROLLOUT_DIR>/<identity_id>/<YYYY>/<MM>/<DD>/<thread_id>.jsonl`，日期取线程首次创建时间（固定 `+08:00`）。同一线程跨天续写仍写回创建日的文件，不会按续写日期拆成多个文件。新线程首行只写一次 v1 文件头（`{"v":1,"type":"meta",...}`）；窗口变化写 `window`，每次请求写 `turn`、内容事件、`context` 和 `turn_end`。内容事件类型包括 `message`、`reasoning`、`tool_call`、`tool_result`、`error` 和 `usage`，统一使用线程内 `seq`、带时区的 RFC 3339 时间、`type` 和 `payload`。图片、文件、音频只保留类型占位；纯控制项和只有 `encrypted_content` 的 reasoning 不写入。

`context.refs` 按本轮实际输入顺序引用内容事件，是模型本轮实际看到的完整输入。历史回放只写引用，不重复写正文；原生 Responses 带 `previous_response_id` 时会先拼入父轮请求项和响应项，再按回放规则去重，不是无条件追加。匹配时优先使用稳定 `item_id` 或 `tool_call_id`；没有稳定 ID 时按内容身份和当前窗口内已出现次数匹配，超出次数的相同内容作为真实新消息写入。窗口 generation 变化会清空当前窗口的出现次数，但 `context.refs` 仍可跨窗口引用旧内容。会话展示、记忆和审计读取同一份内容事件流；`context` 是审计事件，不进入普通展示或记忆正文。

服务在进程内缓存每个线程的行数、末序号、窗口 generation、内容哈希和事件计数，按最近访问淘汰，最多保留 65,536 个线程。每个逻辑线程在正文同目录维护一个 `<thread_id>.jsonl.index` 持久索引，记录当前活动分段（主文件或 `.recovered` 分段）、文件戳、行数、末序号、generation、内容身份及出现次数、稳定 ID 引用和事件计数，不保存正文。索引 version 为 3；version 1、version 2、损坏或文件戳变化时回退到完整校验并重建。缓存或索引命中时先比对文件长度和修改时间，再遍历本轮历史，只追加超出已存次数的内容。索引只在线程尾部完整且可解析后建立，身份清理时随线程文件一起删除。

旧线程没有 v1 文件头，按 legacy 读取，旧数据中缺失的 refusal、内置工具调用、附件或其他内容不会被伪造；续写时保留原前缀并在尾部追加 v1 事件。线程损坏时继续使用 `.recovered.jsonl` 分段；末尾半行会在后续请求中截断到最后一个完整换行，启动日志报告残留的不完整文件。`activity_rollouts.event_count` 表示该活动写入的事件行数，不包含线程文件头；完整文件的 `RolloutFile.line_count` 单独表示物理行数。正文不设应用层大小上限，也不做自动归档，磁盘容量和文件系统限制仍是物理边界。

升级到日期目录布局时，服务会在开始监听前把身份目录下旧布局的扁平 `<thread_id>.jsonl`、`.recovered` 分段移动到创建日期目录，删除同目录旧索引，并更新 `activity_rollouts.rollout_path`。日期优先取 v1 文件头的 `created_at`；没有文件头的 legacy 文件优先取数据库最早活动时间，缺失时取文件首个事件时间，最后才取修改时间。首次升级会写入数据库布局标记；如果只恢复了数据库而没有恢复文件目录，启动时会扫描身份目录按实际文件位置对账并更新缺失的 `rollout_path`，旧活动行没有 `thread_id` 时从文件名推导线程 id。对账找不到、也无法重新定位的正文文件说明正文已经删除，对应的 `activity_rollouts` 行会被直接删除，不再阻塞布局标记；如果某个身份目录整个不存在（例如卷没挂载），该身份的行保持不动且不写标记，下次启动重试。迁移清单 `.rollout-layout-migration.json` 在完成前保留，进程中断后下一次启动会继续；目标文件已存在或源/目标同时缺失时启动失败并保留清单，不会覆盖文件。升级前仍需同时备份 PostgreSQL 数据、`ACTIVITY_ROLLOUT_DIR` 和 `RECORDING_JOURNAL_DIR`。

目录由启动时读取的环境变量控制，修改后需要重启服务：

- `ACTIVITY_ROLLOUT_DIR`：活动 JSONL 的根目录，默认 `data/sessions`，必须非空。
- `RECORDING_JOURNAL_DIR`：WAL、checkpoint 和 node-id 的根目录，默认 `data/recording`；必须放在持久卷，并与活动 JSONL 一起备份。
- `RECORDING_JOURNAL_SEGMENT_BYTES`：单个 WAL 段大小，默认 `67108864`。
- `RECORDING_JOURNAL_CHUNK_BYTES`：单个 WAL 记录分片大小，默认 `1048576`。
- `RECORDING_JOURNAL_GROUP_COMMIT_MS`：组提交最大等待毫秒数，默认 `2`。
- `RECORDING_JOURNAL_COMMIT_TIMEOUT_MS`：单次提交等待 `fsync` 的毫秒数，默认 `5000`；超时后进入阻断状态。
- `RECORDING_JOURNAL_MIN_FREE_BYTES`：WAL 目录最小剩余空间，默认 `1073741824`。
- `RECORDING_JOURNAL_MAX_PENDING_BYTES`：WAL 目录硬上限，默认 `8589934592`；超过后拒绝新请求。
- `RECORDING_MATERIALIZE_LAG_SLO_SECONDS`：活动、统计和会话正文可见性 SLO，默认 `5` 秒。
- `RECORDING_MATERIALIZE_INTERVAL_MS`：后台物化扫描间隔，默认 `100` 毫秒。

`identity_response_sessions` 保存 `store=true` 的精确 Responses 状态：本轮实际发送的 input items、上游返回的 output items、完成状态和过期时间。请求项和输出项使用 `ENCRYPTION_KEY` 加密保存，数据库和备份仍必须按敏感数据处理；它不是活动正文索引或统计来源。旧版本留下的行标记为 `legacy_internal_v1`，不能作为 `previous_response_id` 续接；版本化迁移 `responses_legacy_cleanup_v1` 在启动时删除这些行，旧列 `input_messages_json`、`output_items_json` 随表结构清理，读取只接受 `enc:v1:` 密文，之后每日清理只处理过期精确状态。`provider_id` 只是历史元数据，删除供应商不阻断状态读取；`conversation_id` 是内部活动分组，不是协议 `conversation`。

入口请求体仍受 `PROTOCOL_MAX_REQUEST_BODY_BYTES` 限制，默认 `256 MiB`；该限制只决定单次请求能否被服务接收，不截断已经接收的正文。

连接失败、超时、HTTP `408`、`429` 和 `5xx` 会在单次上游 HTTP 交换内重试，按需休息后再切换候选；重试不会重放已经完成的候选级处理。`400`、`422` 等请求形态错误会按接入点候选顺序尝试其他候选，但不会把该供应商记为不健康；`401`、`403`、`402` 会休息后切换候选，`404` 会切换候选但不休息。多个候选全部失败时默认返回 `502` 汇总；如果所有候选都因共享额度耗尽而失败，保留可操作的 `429`，不改写为 `502`。接入点只配置一个候选时保留该候选的原始状态；配置多个候选但被 `UPSTREAM_MAX_CANDIDATES` 截断时，仍按实际尝试的候选汇总。流式请求仅在上游尚未返回成功响应前切换候选；数据开始向客户端输出后不会重新请求上游。请求级调度预算耗尽时返回 `504`，不会继续尝试候选或把供应商记为不健康。

唯一的同候选 400 兼容重试是 `item_reference`：只有上游明确返回引用需要 stored responses 时，当前候选才移除本次请求的 `item_reference` 并重试一次。服务端不再包含 Command Code #1185 的 custom 工具兼容 shim，也不翻译 custom 工具、不缓存方言判断；custom 工具在该 Provider 上暂时按上游 `400` 处理。

流式请求只有在流正常结束且完成状态成立后才写入会话粘性和 Provider 观测；上游断流、空流或没有完成状态时，撤销本次会话粘性并短暂休息该 Provider。Chat 以 `[DONE]` 或 `finish_reason` 为完成信号，Responses 以 `response.completed` 为完成信号，图片流以 `image_generation.completed` 为完成信号。录制运行时或存储错误只撤销本次粘性，不改写 Provider 健康。

候选顺序由接入点配置中的供应商排序决定，供应商历史延迟不改变该顺序。同一会话内优先复用上次成功的供应商，避免会话中途切换上游；新会话按候选顺序重新选择。会话标识来自 `session-id`、`x-session-id`、`thread-id` 等请求头；没有会话标识时每次请求都从候选顺序开始。Responses 续接使用 `previous_response_id` 关联的会话作为兜底标识。

## 客户端准入

服务端可以按客户端计算机加入的 DNS 域限制连接范围。桌面客户端在注册身份时通过 `GetComputerNameExW(ComputerNameDnsDomain)` 上报完整 DNS 域名（如 `rd.kim`），不读取或上报 NetBIOS 域名；Windows 显示的网络名称简称（如 `RD`）不能匹配 `rd.kim`。服务端在 `POST /api/identities` 校验；不在名单内的客户端收到 403 和 `computer_domain_not_allowed`，桌面端提示当前计算机所在域不在允许范围内。提示使用客户端本机读取并上报的域，未检测到域时单独提示；响应和提示都不回显服务端配置的 allowlist。

- `CLIENT_DOMAIN_ALLOWLIST`：逗号分隔的完整域名列表，大小写不敏感；未设置或为空表示不限制。只做完整域名精确匹配，不自动包含子域，多个域需要逐个列出。
- 未上报域、处于工作组或未加入域的机器，在配置名单后一律拒绝。
- 校验发生在每次注册（客户端启动后的首次管理调用、切换服务地址）时，不逐请求校验；已保存的设备凭据不会因策略变化被删除，机器加入允许的域后可以继续使用。
- 域名由客户端自报，改过的客户端可以伪造；这是连接准入护栏，不是密码学身份验证。需要防伪造时应在部署侧使用 Kerberos、客户端证书或网络访问控制。

## 验证

Rust 代码修改后在仓库根目录执行：

```text
cargo fmt --all
cargo clippy --all-targets --all-features -- -D warnings
$env:TEST_POSTGRES_URL = "postgresql://<user>:<password>@<host>:5432/<test-database>"
cargo test --all-targets --all-features
git diff --check
```

测试需要一个专用 PostgreSQL 测试库（`TEST_POSTGRES_URL`）：每个用例会创建并清理自己的 `prelay_test_*` schema，缺失该变量时测试直接失败，不会回退到 SQLite。测试库可被清空，不要指向生产库。

自动化测试和本地构建不代表真实供应商或 Docker 镜像已经完成端到端验收。
