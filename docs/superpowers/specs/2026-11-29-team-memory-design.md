# 团队记忆与知识图谱设计

> 状态：设计稿。本文定义 Prelay 团队记忆的目标形态、服务端处理链路和客户端只读展示，不包含实现代码。
>
> 本文在现有 `memories` / `memory_sources` 存储基础上扩展。活动正文采集继续遵循 `2026-11-04-conversation-content-source-design.md`，活动文件索引继续遵循 `2026-10-22-activity-rollout-storage-design.md`。

## 背景

Prelay 按线程保存会话内容 JSONL，`activity_rollouts` 记录线程、活动和行号索引。服务端已有 `memories` 和 `memory_sources` 两张表及最小存储/搜索能力，但没有自动抽取 worker、实体和关系、全文/向量索引，也没有客户端展示。

现有设计中的“待审核”“项目作用域”“FalkorDB 必需”等前提不再适用。团队记忆按一个 Prelay 实例所属公司共享，不要求会话归属项目，不引入人工审核。

## 目标

- 服务端自动记录会话、入队、抽取、归一化、入库和建索引。
- 记忆以内容、实体和主题组织，不以项目元数据组织。
- 客户端只读展示团队记忆：知识图谱、列表、详情。
- 不设审核、确认、驳回、合并或编辑流程。
- 目标架构按长期形态设计；工作分解只表示依赖关系，不改变领域模型。

## 核心决定

| 决定 | 内容 |
| --- | --- |
| 共享范围 | 一个 Prelay 实例 = 一个公司团队；不引入 team/project 作用域，项目/团队只在被提及时作为实体 |
| 会话归属 | 不要求 `project_key`；项目名出现时作为实体，不出现就没有项目节点 |
| 审核 | 无人工审核；`visibility/conflict_state/validity` 三轴和阈值决定展示或隐藏 |
| 功能开关 | `MEMORY_ENABLED=false` 为硬关闭：不入队、不抽取、不投影、不提供记忆读接口；已有数据保留 |
| 生产链路 | 会话落盘 -> PostgreSQL 队列表 -> worker 抽取 -> 归一化 -> 入库/索引 |
| 真相源 | PostgreSQL 是唯一真相源；全文、向量、图都是可重建索引 |
| 检索 | 结构化过滤（状态三轴、类型、时间）+ 全文/trigram + pgvector + 图扩展 |
| 向量检索 | pgvector 可选；启用时使用独立嵌入模型配置，关闭时降级为全文/trigram/时间/图检索 |
| 客户端 | 一个“团队记忆”页面；图谱为主视图，列表为备选，详情只读 |
| 实体类型 | 固定顶层词表，抽取模型只能从词表选择；主题自动聚类 |
| 团队约定 | 会话抽取的 `convention` 只是团队约定/经验，不作为硬授权；注入时作为上下文 |
| 抽取模型 | 独立的实例级模型配置，不复用应用侧身份、Provider 或 Endpoint；固定使用 OpenAI 兼容 Chat Completions |
| 外部依赖 | 当前实现不引入外部队列服务或独立图/向量数据库；全文、向量、图使用 PostgreSQL 内建能力和扩展，接口保留可替换适配器 |

## 非目标

- 不建立审核台、待办队列、确认弹窗或人工修正流程。
- 不要求会话、活动或记忆绑定项目、仓库或工作目录。
- 不向客户端暴露原始会话正文、工具输出或内部任务状态。
- 不把全文、向量或图数据库当作记忆真相源。
- 不把自动抽取的 `convention` 当作授权、门禁或强制约束。
- 不改变现有插件、规则包和技能安装体系。
- 不建设完整审计系统；只保留记忆来源、抽取版本和任务状态。

## 术语契约

| 术语 | 固定含义 | 使用约束 |
| --- | --- | --- |
| 团队记忆 | 从会话中自动抽取、供当前实例共享的长期知识 | 不使用“项目记忆”“知识库”指代本功能；知识库只指外部文档资料 |
| 记忆类型 / `memory_kind` | `fact`、`decision`、`preference`、`convention`、`lesson`、`incident` | 文档中不裸写“类型” |
| 实体类型 / `entity_type` | 固定 11 类加 `other` | 文档中不裸写“类型” |
| 展示状态 / `display_status` | 读模型派生的 `active/suppressed/conflicted/expired` | 不作为存储权威；存储拆成可见性、冲突、有效性三轴 |
| 可见性 / `visibility` | `active/suppressed`，自动判定是否具备展示资格 | 低置信度、证据不足、convention 条件不满足时置 `suppressed` |
| 冲突状态 / `conflict_state` | `none/conflicted`，同一冲突键是否存在未裁决矛盾 | 冲突不是删除；双方保留 |
| 有效性 / `validity` | `valid/expired`，是否在有效期内且未被取代 | 与可见性、冲突状态正交 |
| 来源 / source | `memory_sources` 中的一条来源记录 | 不是证据文本，也不是身份作用域 |
| 证据 / evidence | 来源中的脱敏文本片段 | 不能替代原始会话正文 |
| 来源位置 / source location | `thread_id`、`activity_id`、`seq_start`、`seq_end` | `visibility=active` 的记忆至少有一个完整来源位置 |
| 主题 / topic | 实体和关系图的社区投影 | 不是存储归属，不作为权限或检索硬过滤 |
| 图边 / graph edge | `topic_contains` 或 `relation` | 主题包含边不是业务关系谓词 |
| 任务 / job | 抽取、投影等有开始、结束和重试的过程 | 任务状态不进入记忆状态 |

## 领域模型

### 会话与活动

会话内容继续使用每线程一份 append-only JSONL，路径为 `data/sessions/<identity_id>/<YYYY>/<MM>/<DD>/<thread_id>.jsonl`，日期取线程首次创建时间。`activity_rollouts` 保存线程、活动、窗口、行号和校验信息。

记忆抽取以 turn 为单位，使用 `RolloutFile::memory_events()` 读取内容事件，使用 `context_refs_for_turn()` 确定模型当轮实际看到的上下文。历史重放不重复抽取。

### 记忆

记忆是一条可展示、可追溯的团队知识，也是唯一拥有稳定身份的业务对象。候选记忆只是抽取过程的输出，不单独持久化；来源、提及和关系依附于记忆或实体。每条记忆包含：

- 规范化陈述；
- 类型；
- 三个状态轴（可见性、冲突、有效性）；
- 置信度；
- 一个或多个来源；
- 可选的有效期和取代关系。

类型使用 `fact`、`decision`、`preference`、`convention`、`lesson`、`incident`。其中 `convention` 表示团队约定或经验，不是授权规则。

记忆使用三层时间语义，不能混用：

- `memory_sources.observed_at`：逐来源的事实陈述或发生时间。
- `memories.first_observed_at` / `last_observed_at`：聚合来源的最早/最晚事实时间，用于列表排序和时间检索。
- `memories.created_at`：抽取并写入记忆的时间。`recorded_at` 只作为解释性别名，不新增同义列。
- `memories.updated_at`：最近一次写入或状态变化时间，不是新鲜度基准。
- `valid_from` / `valid_until`：事实有效期，不等同于记录时间。
- `superseded_by`：被哪条新记忆取代。

时间检索和排序使用 `first_observed_at`、`last_observed_at` 或有效期字段；审计抽取批次使用 `created_at`。不能用 `created_at` 代替事实发生时间。

时间与年龄不变量：

- 同一条记忆的 `first_observed_at` 和 `created_at` 不可变。
- `last_observed_at` 只前进，不回退；只有出现新证据时更新。
- 只修改置信度、冲突状态或可见性时，不更新 `last_observed_at`；`updated_at` 可以变化，但不参与新鲜度排序。
- 同一记忆再次被确认时，身份年龄继续累积，新鲜度从新的 `last_observed_at` 重新计算。
- 内容变化产生新事实时，新建 memory；旧 memory 保留自己的时间和 `superseded_by`，新 memory 从新事实重新开始。
- 精确合并复用同一 memory ID，只追加来源、推进 `last_observed_at`，不重置 `first_observed_at`。
- 重建全文、向量或主题投影不改变任何记忆时间。

保留策略：记忆和来源默认长期保留，不设 TTL；`active` 不按年龄自动过期。`suppressed`/`expired` 的清理是独立数据治理策略，不默认启用。来源的生命周期不得短于所属记忆，记忆删除时来源和关系证据级联删除。

### 实体

实体是记忆中的可复用对象，拥有稳定 ID，可被多条记忆、关系和主题引用。图节点只是实体的读模型投影，不是第二份实体。实体使用固定顶层类型，抽取模型只能从词表选择类型，不能自由发明；无法归类时使用 `other`。

| 语义类型 | 说明 | 视觉分组 |
| --- | --- | --- |
| `project` | 项目或产品 | 组织 |
| `team` | 团队或部门 | 组织 |
| `person` | 人员 | 组织 |
| `customer` | 客户或外部组织 | 组织 |
| `service` | 服务、组件或模块 | 系统 |
| `repository` | 代码仓库 | 系统 |
| `technology` | 技术、框架、数据库或工具 | 系统 |
| `decision` | 决策 | 知识 |
| `convention` | 约定或规范 | 知识 |
| `document` | 文档、方案或报告 | 知识 |
| `incident` | 事件、故障或问题 | 事件 |

`project` 只是实体类型之一，不是每条记忆的必填维度。

实体归一化按别名和名称合并，类型按来源加权投票确定，不按同一来源内的重复提及重复计数。类型不确定的实体保留 `raw_type`、`type_confidence` 和候选，不强行归入某个类型。

实体状态轴为 `entity_status=active|merged`。合并保留原实体行，写 `merged_into_entity_id`；提及和关系重指向 canonical entity，客户端只展示 canonical entity。合并不是删除再新建。

### 关系

关系使用固定谓词，模型输出原始谓词后归一化：

`part_of`、`depends_on`、`uses`、`owned_by`、`applies_to`、`affects`、`supersedes`、`conflicts_with`、`decided_by`、`related_to`。

每条关系有独立 ID，属于一个 `memory_id`，并通过 `memory_relation_sources` 关联一个或多个同记忆来源。关系是存储事实，不是图视图里的边；无法归一的谓词不画边，或降级为 `related_to`。

### 主题

主题是实体和关系图的社区聚类，使用 Leiden/Louvain 等离线算法，属于派生投影，不是存储归属。主题标签由高频实体规范名和 `memory_search_documents.search_text` 关键词生成；同一条记忆可以属于多个主题。

主题用于客户端总览和导航，不用于权限，也不作为检索硬过滤。

主题 ID 只在当前 `projection_version` 内有效，不作为持久业务引用。主题到实体的边是 `graph_edge_kind=topic_contains`；实体之间的关系边是 `graph_edge_kind=relation`，二者必须由 API 和客户端区分。

后续若引入 Observation、摘要或“心智模型”，只能作为派生投影，不进入 `memories.kind`，不改变当前六类内容类型。

## 数据流

```text
会话 turn 完成
  -> 写 memory_ingest_jobs
  -> worker 领取
  -> 读取 JSONL 片段并脱敏
  -> 抽取记忆、实体、关系
  -> 精确去重、语义聚类、冲突检测、实体归一化
  -> 写 memories / sources / entities / relations
  -> 入队全文、向量、主题投影任务
  -> 重建检索和主题派生结果
  -> 客户端只读查询
```

## 服务端设计

### 功能开关

`MEMORY_ENABLED` 是实例级总开关，默认 `false`。关闭时：

- 不创建 `memory_ingest_jobs` 或 `memory_projection_jobs`。
- 不启动抽取 worker 和投影 worker，不调用抽取器或嵌入器。
- 不挂载 `/api/memory/*` 路由；请求按现有 `not_found` 处理。
- 客户端引导状态 `memory_enabled=false`，不渲染“团队记忆”入口，也不发起记忆读请求。
- 已存在的 `memories`、`memory_sources`、实体和关系保留，不删除、不修改；重新启用后仍可见。
- 启动时把 `pending`/`processing` 的抽取和投影任务标记 `canceled`，关闭期间不处理积压。
- `MEMORY_VECTOR_ENABLED` 必须为 `false`；与总开关冲突时拒绝启动。
- 关闭记忆不关闭会话记录：RecordingRuntime、WAL、活动 JSONL、`identity_activities` 和 `identity_response_sessions` 继续按现有配置工作，不受 `MEMORY_ENABLED` 控制。

重新启用时，只处理启用后新完成的 turn；不自动回填关闭期间的历史 turn。已取消任务不恢复，投影按需重建。

关闭不阻止核心记忆表初始化，避免下次启用时做结构迁移；但不会写入记忆数据。向量表只在 `MEMORY_VECTOR_ENABLED=true` 时初始化。

当前没有独立的 recording 总开关；如果要求停止会话记录或缩短正文保留，必须另行设计并修改 recording 链路，不能用 `MEMORY_ENABLED` 代替。

### 入队

每个完成的 turn 写入一条抽取任务。任务只保存定位信息，不复制正文：

```text
memory_ingest_jobs
  id
  identity_id
  thread_id
  activity_id
  turn_id
  turn_started_at
  start_line
  end_line
  seq_start
  seq_end
  extractor_version
  status          pending | processing | completed | failed | canceled
  attempts
  next_run_at
  lease_until
  last_error
  created_at
```

`start_line`/`end_line` 从 `activity_rollouts` 复制，用于读取 JSONL 片段；`seq_start`/`seq_end` 是内容事件序号，worker 读取后回填。幂等键为 `(activity_id, extractor_version)`，因为一个活动已经唯一对应一个 turn；`seq_start/seq_end` 只做来源定位，不参与任务身份。重复入队直接忽略。

任务只保存定位信息和过程状态，不复制会话正文，不进入记忆业务对象集合。

### 队列

当前使用 PostgreSQL 持久化任务表，不引入外部队列。

- worker 使用 `FOR UPDATE SKIP LOCKED` 领取任务。
- 同一 `thread_id` 使用 advisory lock，保证按 turn 顺序处理。
- 同一线程按 `turn_started_at` 排序；更早的 `pending/processing` 任务存在时，后续任务不可领取。
- 任务有租约、退避重试和最大尝试次数；超过次数进入 `failed` 并告警。
- 总开关关闭时，`pending`/`processing` 任务进入 `canceled`；投影任务使用同一规则。
- 队列失败不影响会话记录、协议响应和已入库记忆。
- 队列接口独立，未来可替换为 NATS、Redis Streams 等实现。

### 抽取

worker 读取 `activity_rollouts` 指向的 JSONL 片段，按以下步骤处理：

- 使用 `memory_events()` 跳过 error 和 usage 事件。
- 使用 `context_refs_for_turn()` 还原当轮上下文，避免重复处理历史重放。
- 在发送给抽取模型前完成凭据、请求头、路径中的敏感信息脱敏。
- 只保留文本、工具调用名称、工具参数和必要的工具结果摘要。
- 图片、音频、文件和二进制内容只保留类型占位。
- 通过独立的实例级抽取器配置直接调用上游，固定使用 OpenAI 兼容 Chat Completions，不复用任何身份、Provider 或 Endpoint。
- 输出结构化 JSON：记忆、实体、关系、证据、置信度、有效期候选。

抽取提示词、模型和 schema 共同构成 `extractor_version`。版本变化时，旧任务可以按新版本重跑，结果按幂等键更新。

### 抽取器配置

抽取器是实例级、部署级的外部集成，与应用侧 Provider、Endpoint、身份、供应商共享和额度完全无关：

```text
MEMORY_ENABLED=false
MEMORY_EXTRACTOR_BASE_URL=
MEMORY_EXTRACTOR_MODEL=
MEMORY_EXTRACTOR_API_KEY=
MEMORY_EXTRACTOR_TIMEOUT_SECS=120
MEMORY_EXTRACTOR_MAX_OUTPUT_TOKENS=4096
MEMORY_EXTRACTOR_PROXY=                      # 可选，仅用于抽取器
```

约束：

- 抽取器固定请求 `POST {MEMORY_EXTRACTOR_BASE_URL}/chat/completions`；`MEMORY_EXTRACTOR_BASE_URL` 是 OpenAI 兼容 API 根地址，例如 `https://api.example/v1`。
- 不实现 Responses 适配器，不提供协议切换，不按模型自动选择协议。只提供 Responses 接口的模型不符合本抽取器接入条件。
- 不建立指向 `identity_provider_configs`、`identity_endpoint_configs` 或身份的外键，不参与应用侧选路和供应商共享。
- 应用侧 Provider、Endpoint、身份或共享规则增删改，不改变抽取行为；抽取器删除或更换也不影响 `/v1`。
- `MEMORY_EXTRACTOR_API_KEY` 只从进程环境读取，不写数据库、不返回客户端、不写日志；错误日志只记录稳定错误类别。
- `MEMORY_EXTRACTOR_PROXY` 只影响抽取器出站请求；留空表示直连，只接受 `http/https`。它不读取应用侧 Provider 的 `proxy_url`，也不读取 `CLIENT_UPDATE_PROXY`；代理凭据不得写入日志，展示时必须脱敏。
- `MEMORY_ENABLED=true` 时，`base_url`、`model`、`api_key` 必须齐全，URL 只接受 `http/https`，超时和输出上限必须为正整数；缺失或非法直接阻止启动。
- 上游不可达不阻止启动；首个任务按退避重试，超过次数进入 `failed`。
- 单模型、无候选回退：模型或上游不可用时抽取暂停，不静默切换到应用侧 Provider。
- 抽取调用为非流式、温度 0，使用 Chat Completions `response_format` 请求 JSON 对象；仍必须严格解析和校验，解析或 schema 校验失败重试一次，再失败进入 `failed`。
- `extractor_version` 由固定协议标识、模型、提示词版本和输出 schema 版本共同决定；任一项变化都必须提升版本。

### 嵌入模型配置

向量检索是部署能力开关，不是隐式依赖。默认关闭；关闭时不要求 pgvector、嵌入模型或向量表，检索降级为全文、trigram、时间和图：

```text
MEMORY_VECTOR_ENABLED=false
MEMORY_EMBEDDING_BASE_URL=
MEMORY_EMBEDDING_MODEL=
MEMORY_EMBEDDING_API_KEY=
MEMORY_EMBEDDING_DIMENSION=
MEMORY_EMBEDDING_VERSION=v1
MEMORY_EMBEDDING_TIMEOUT_SECS=60
MEMORY_EMBEDDING_BATCH_SIZE=16
MEMORY_EMBEDDING_PROXY=
```

约束：

- 嵌入器固定请求 `POST {MEMORY_EMBEDDING_BASE_URL}/embeddings`；`BASE_URL` 是 OpenAI 兼容 API 根地址。
- `MEMORY_VECTOR_ENABLED=true` 时，`base_url`、`model`、`api_key`、`dimension`、`version` 必须齐全，`dimension` 必须为正整数；缺失或非法直接阻止启动。
- 返回向量长度必须等于 `MEMORY_EMBEDDING_DIMENSION`；不截断、不填充，不一致时任务失败。
- 模型、维度、版本和嵌入输入模板共同构成 `embedding_version`；任一项变化都新建版本并重建，不混用旧向量。
- 嵌入输入由记忆陈述、canonical 实体规范名和别名组成；输入模板属于版本的一部分。
- 记忆陈述、规范实体名或别名变化时，相关向量标记过期并由投影任务重建；不原地改写旧向量。
- 嵌入器与应用侧 Provider、Endpoint、身份和供应商共享无关；不经过 `/v1`，不产生活动记录。
- `MEMORY_EMBEDDING_API_KEY` 只从进程环境读取，不写数据库、不返回客户端、不写日志。
- `MEMORY_EMBEDDING_PROXY` 只影响嵌入器出站请求；留空直连，只接受 `http/https`，不读取应用侧 `proxy_url`、`CLIENT_UPDATE_PROXY` 或 `MEMORY_EXTRACTOR_PROXY`。
- 未启用向量时，不要求 `memory_embeddings` 表和向量索引存在；启用时初始化 pgvector 并校验扩展。
- 嵌入失败不回滚已提交的记忆事实；投影任务按退避重试，超过次数进入 `failed`，全文、时间、图检索仍可用。

### 归一化与自动状态

候选记忆入库前执行：

- 精确去重：按规范化类型和陈述生成 `normalized_key`。
- 语义聚类：对相似陈述合并候选，保留全部来源。
- 实体归一化：别名合并、类型投票、候选保留。
- 冲突检测：同一 `conflict_key` 出现矛盾陈述时，双方都保留。
- 有效期和取代关系：新事实可以取代旧事实，旧记录保留历史。

不设置 `pending_review`。记忆状态拆成三个正交存储轴，`display_status` 只是读模型：

| 轴 | 取值 | 判定 |
| --- | --- | --- |
| `visibility` | `active` / `suppressed` | 置信度、证据完整性、convention 条件是否满足展示资格 |
| `conflict_state` | `none` / `conflicted` | 同一 `conflict_key` 是否存在未裁决矛盾 |
| `validity` | `valid` / `expired` | 是否在有效期内且未被 `superseded_by` 取代 |

`display_status` 派生规则：

```text
validity=expired      -> expired
conflict_state=conflicted -> conflicted
visibility=suppressed -> suppressed
否则                  -> active
```

客户端只展示 `display_status=active` 的记忆；`display_status` 不作为存储权威，不能反向覆盖三个存储轴。

`visibility=active` 还必须满足：至少一个来源包含 `thread_id`、`activity_id`、`seq_start`、`seq_end`；关系至少有一个同记忆的 `memory_relation_sources`；实体提及必须通过 `source_id` 回溯到来源。只有摘要、没有来源位置的候选只能进入 `visibility=suppressed`。

自动抽取的 `convention` 只有满足以下条件之一才进入 `visibility=active`：用户在会话中明确表达，或至少两个独立来源重复出现。独立来源按不同 `identity_id` 且不同 `activity_id` 计数；同一身份的重复陈述不构成多来源。即使进入 `active`，也只作为团队上下文，不作为硬授权或强制门禁。迁移已有 `pending_review` 数据时，按置信度和证据完整性回填三个轴，不保留人工审核状态。

### 存储模型

在现有表上扩展，不重建记忆存储：

| 表 | 职责 |
| --- | --- |
| `memories` | 记忆实体；保存 `kind`、`content`、`confidence`、`visibility`、`conflict_state`、`validity`、`first_observed_at`、`last_observed_at`、`valid_from`、`valid_until`、`superseded_by`、`extractor_version`；`created_at` 是记录时间，`updated_at` 是变更时间 |
| `memory_sources` | 记忆来源；稳定 `id`，增加 `thread_id`、`activity_id`、`seq_start`、`seq_end`；`identity_id` 只做来源归属，不是范围过滤 |
| `memory_entities` | 实体身份、规范名称、固定类型、类型置信度；增加 `entity_status` 和 `merged_into_entity_id`；别名单独存储 |
| `memory_entity_aliases` | 实体别名；`normalized_alias` 唯一，属于实体，可随实体合并迁移 |
| `memory_entity_mentions` | 记忆与实体的提及关系；必须带 `source_id` |
| `memory_relations` | 记忆断言的主体、谓词、客体、置信度、有效期和 `inferred`；关系身份不按来源复制 |
| `memory_relation_sources` | 关系与来源的多对多证据；同一关系可被多个同记忆来源断言 |
| `memory_search_documents` | 全文检索投影，保存 `search_text` 和 `tokenizer_version`；可重建 |
| `memory_embeddings` | 记忆向量；按 `embedding_model`、`embedding_version`、`dimension` 存储，保存输入 hash，可重建；未启用向量时不要求存在 |
| `memory_topics` | 主题投影；主题 ID 只在 `projection_version` 内有效 |
| `memory_entity_topics` | 主题与实体的派生归属；可重建 |
| `memory_ingest_jobs` | 会话抽取任务，属于过程 |
| `memory_projection_jobs` | 全文、向量、主题投影的幂等任务，属于过程 |
| `memory_context_traces` | 反哺历史，可选，不参与当前状态判断 |

不新增 `scope` 或 `project_key` 字段。当前实例内的记忆统一按公司可见处理；敏感内容通过脱敏和 `visibility=suppressed` 控制。

抽取器配置不落数据库，也不建立到身份、Provider 或 Endpoint 的外键；`memories.extractor_version` 只记录版本，不记录密钥或上游地址。

来源唯一性：新来源按 `(memory_id, identity_id, activity_id, seq_start, seq_end, evidence_hash)` 去重；旧数据缺少 `activity_id`/`seq_*` 时按原 `(memory_id, identity_id, evidence_hash, observed_at)` 兼容，迁移后新来源必须带完整来源位置。

提及按 `(memory_id, entity_id, source_id)` 去重；关系来源按 `(relation_id, source_id)` 去重。关系本身按 `(memory_id, subject_entity_id, predicate, object_entity_id)` 唯一，重复来源只追加关系证据，不新建关系。

### 操作契约

记忆功能没有客户端写接口，以下是系统操作。每个操作只有一个主作用层级，跨层效果写进“效果”，不变量必须明确。

| 操作 | 主作用层级 | 前置 | 效果 | 不变量 | 回退 |
| --- | --- | --- | --- | --- | --- |
| 入队抽取 | 过程 | turn 已终态且 rollout 可读 | 创建 `memory_ingest_jobs` | 不修改记忆核心对象 | 重试或删除任务 |
| 写入抽取结果 | 过程 | job 处于 processing 且租约有效 | 事务内 upsert memory/source/entity/mention/relation，并入队投影任务 | memory/source/entity ID 稳定；不删除已有事实；重复执行幂等 | job 重试，未提交事务回滚 |
| 精确合并 | 单个记忆 | 同 `normalized_key` | 追加来源，更新 `last_observed_at` 和置信度 | 记忆 ID、`content`、`first_observed_at` 不变；来源只追加 | 幂等重试，重复来源不重复写入 |
| 冲突/取代 | 单个记忆 | 同 `conflict_key` 或明确 `supersedes` | 设置 `conflict_state`、`validity`、`superseded_by` | 冲突双方都保留；旧记忆时间不变；新记忆独立；不物理删除 | 只恢复状态轴，不改事实内容 |
| 实体合并 | 单个实体 | 别名/规范名匹配 | 设置 `merged_into_entity_id`，提及和关系重指向 canonical entity，按关系唯一键合并 `memory_relation_sources` | 原实体行保留；不删除历史引用 | 通过 canonical entity 反查原实体 |
| 重建投影 | 派生结果 | projection 版本变化或索引损坏 | 重建 search/embedding/topic 投影 | 不修改 memory/source/entity/relation 事实 | 丢弃派生数据后重新生成 |
| 读取视图 | 视图 | 设备凭据有效 | 返回 overview/search/detail/graph | 不产生写入 | 无 |

来源归属不变量：`memory_entity_mentions.source_id` 和 `memory_relation_sources.source_id` 必须属于同一个 `memory_id`；实体合并只能改变实体引用，不能把来源迁移到另一条记忆。

### 任务、视图、派生与历史

| 名称 | 类别 | 来源层级 | 说明 |
| --- | --- | --- | --- |
| `memory_ingest_jobs` | 任务 | 过程 | 会话 turn 抽取，产出记忆核心对象 |
| `memory_projection_jobs` | 任务 | 过程 | 全文、向量、主题投影，产出派生结果 |
| overview / search / detail / graph | 视图 | 记忆/实体集合 | 从记忆、来源、实体、关系投影读取 |
| `memory_search_documents` | 派生结果 | 派生结果 | 可由记忆和实体重建 |
| `memory_embeddings` | 派生结果 | 派生结果 | 可由记忆和嵌入模型重建 |
| `memory_topics` / `memory_entity_topics` | 派生结果 | 派生结果 | 可由实体关系图重建 |
| `memory_context_traces` | 历史 | 过程 | 记录反哺使用历史，可选，不参与当前状态判断 |

### 索引与检索

PostgreSQL 是唯一真相源。全文、向量和图索引都可以从 SQL 重建：

- 全文：`memory_search_documents.search_text` 配合 `tsvector`，再用 `pg_trgm` 处理名称、错误码和子串；`tokenizer_version` 变化时重建。
- 向量：`pgvector`，按 `embedding_model`、`dimension`、`embedding_version` 存储；仅 `MEMORY_VECTOR_ENABLED=true` 时参与召回。
- 图：`memory_entities`、`memory_relations` 加递归 CTE，支持 1 到 2 跳扩展。
- 时间：基于 `first_observed_at`、`last_observed_at`、`valid_from`、`valid_until` 的 SQL 过滤和排序，作为独立召回信号参与 RRF。

检索顺序：

```text
结构化过滤（visibility、conflict_state、validity、memory_kind、时间）
  -> 全文/trigram 召回
  -> 向量召回
  -> RRF 合并
  -> 图扩展
  -> 回 SQL 校验状态轴、来源和证据
  -> 按置信度、时效、来源数重排
```

`MEMORY_VECTOR_ENABLED=false` 时跳过向量召回，RRF 只使用全文、trigram 和时间信号。

规则和约定优先走结构化过滤，不依赖向量相似度。所有索引命中都必须回 SQL 重新读取状态轴、来源和证据，不能直接信任索引里的旧副本。检索只返回 `display_status=active` 的结果。

时间过滤默认排除 `validity=expired`，按有效期判断是否可展示；时间排序使用 `last_observed_at`，不使用 `created_at` 代替事实发生时间。图扩展后的结果仍要回读当前有效期和来源证据。

图扩展必须保留边类型：`topic_contains` 只用于主题总览，业务关系只走 `relation`。两者不能混成同一组谓词。

中文全文检索不能假设 PostgreSQL 默认分词可用。实现时二选一：使用 `zhparser`/`pg_jieba`，或应用侧分词后写 `memory_search_documents.search_text`。分词器版本变化时重建索引。

当前 Compose 使用 `postgres:16` 官方镜像，不包含 pgvector。启用向量索引时需要换带扩展的镜像或安装扩展，并在测试环境验证。SeaORM 对向量类型没有稳定原生映射时，向量查询放在独立 repository 中使用 raw SQL。

### 读接口

客户端只使用以下读接口，具体路径可按现有路由风格调整，语义固定：

- `GET /api/memory/overview`：主题总览和统计。
- `GET /api/memory/search?q=&memory_kind=&topic=`：搜索和筛选。
- `GET /api/memory/{id}`：单条记忆、来源和关联实体。
- `GET /api/memory/graph?entity_id=&depth=1`：当前子图。

`/api/memory/graph` 的节点必须有 `node_kind=topic|entity`；边必须有 `edge_kind=topic_contains|relation`，客户端不能把主题包含边渲染成业务关系。

没有 POST、PATCH、DELETE 路由。

## 客户端展示

### 导航与页面

侧栏新增“团队记忆”，路由 `/memory`。页面只有一个主视图，不再分“记忆库 / 待审核 / 规则”多个工作台。

客户端根据引导状态 `memory_enabled` 决定是否渲染该入口；为 `false` 时不渲染，也不发起记忆读请求。该字段随现有身份引导响应下发；若纳入 `prelay-protocol` 管理 DTO，先修改协议仓，再更新两个父仓。

```text
[搜索...] [记忆类型▾] [主题▾] [图谱|列表] [刷新]

┌──────────────────────────────┬──────────────┐
│         知识图谱              │ 选中节点详情  │
│  组织 / 系统 / 知识 / 事件     │ 说明、来源    │
│  点击展开 1 跳，右侧更新       │ 关联实体      │
└──────────────────────────────┴──────────────┘
```

页面没有新增、编辑、通过、驳回、合并、确认等写操作。客户端只调用读接口。

### 图谱

默认展示按主题社区聚合的总览，不按项目聚合：

- 顶层节点是主题社区，标签由高频实体和词生成。
- 点击主题展开 1 跳；再点实体展开下一跳；面包屑返回。
- 默认最多 50 到 80 个节点；超过时聚合或提示缩小范围。
- 服务端返回当前子图，前端不加载全量图。
- 主题节点使用主题样式；实体节点按 4 个视觉分组着色：组织、系统、知识、事件，具体类型用图标和详情区分。
- 关系边使用固定谓词；低置信度或推断关系用虚线，冲突关系用红色虚线；主题包含边单独标记为 `topic_contains`，不套用关系谓词。
- 边标签在悬停或选中时显示，平时不堆字。
- 点击节点只更新详情，不弹确认框。

### 列表与详情

列表列：陈述、记忆类型、主题、可信度、更新时间。没有项目列。

点击行打开右侧详情，展示：

- 陈述和类型；
- 所属主题；
- 可信度；
- 来源会话和时间；
- 关联实体；
- “以此为中心”和“查看来源信息”两个只读动作。

### 状态与边界

- 只展示 `display_status=active` 的记忆；`conflicted`、`suppressed`、`expired` 不进主图。
- 总开关关闭后，已打开的页面收到 `not_found` 时显示“团队记忆未启用”，不伪造空态。
- 图谱加载失败时，列表视图仍可用。
- 空态显示“还没有可展示的团队记忆”，不引导审核。
- 无结果时显示“没有匹配的记忆”，提供清除筛选。
- 节点过多时显示聚合结果，不一次渲染全图。
- 无权限或来源不可见时显示“部分内容不可见”，不伪造节点。

### 技术选择

客户端现有技术栈为 Nuxt 4、Vue、Tauri 2、`@stellar/ui` 和 ECharts。`@stellar/ui` 没有图组件，ECharts 当前只注册了柱状图和折线图。

- 完整关系图使用 Cytoscape.js 作为业务侧图组件，支持社区聚合、布局、展开和选中。
- ECharts 继续用于统计图表，不用 ECharts graph 承担完整知识图谱交互。
- 如果后续多个产品共用图谱能力，再向 `@stellar/ui` 提图组件契约；不要先在业务侧用 SVG/Canvas 自绘冒充组件库能力。
- 复用现有 `PanelSection`、`Table`、`RadioGroup`、`Tag`、`Badge` 和主题 token。

## 自动反哺

反哺是同一知识核心的服务端消费端，不要求客户端参与确认：

- 根据用户消息和抽取出的实体，检索 `display_status=active` 的记忆。
- 选择和排序时使用实体重叠、向量相似度、置信度、时效和来源数。
- 约定和决策作为团队上下文注入，不作为硬指令。
- 记录 `memory_context_traces`，活动详情可以只读显示“本次参考了 N 条团队记忆”。
- 没有审核、确认或人工选择步骤。

如果当前只做展示，反哺可以暂不启用；数据模型和读接口仍按同一形态保留。

## 安全与隐私

- 抽取前完成凭据、请求头、密钥和敏感路径脱敏。
- 不把 Provider API Key、Endpoint Token、抽取器 API Key、设备凭据、Cookie 或完整请求头写入记忆。
- 不展示原始会话正文，只展示记忆陈述、脱敏证据和来源位置。
- 一个实例内的记忆默认公司可见；敏感内容通过自动抑制和脱敏控制。
- 原始会话按现有活动保留策略管理；记忆和来源按长期数据管理。
- 删除或过期记忆时，同时删除对应的全文、向量和图索引；索引可重建。
- 使用外部模型抽取时，遵守公司数据出境和供应商审批要求；不允许时使用内部模型。

## 实施规划

以下工作流表示依赖关系，不是架构阶段；目标模型和接口已经确定，实施顺序不改变领域边界。

| 工作流 | 内容 | 依赖 | 完成标准 |
| --- | --- | --- | --- |
| 数据模型 | 扩展 `memories`、`memory_sources`；增加首末观察时间、状态三轴、有效期和来源位置；新增实体、别名、关系、关系来源、检索投影、主题投影、任务表；完成迁移 | 无 | 空库初始化和已有库迁移均可重复执行，时间语义、状态轴和来源位置字段齐全 |
| 队列与 worker | PostgreSQL 任务表、领取、租约、重试、线程顺序、幂等；独立抽取器配置与启动校验 | 数据模型 | 重复任务只产生一份记忆和来源；失败可恢复；抽取器与应用侧 Provider/Endpoint 隔离 |
| 抽取与归一化 | 读取 JSONL、脱敏、结构化抽取、实体归一、冲突检测、状态三轴；`visibility=active` 必须有来源位置 | 队列 | 抽样会话能产出带证据和来源位置的记忆、实体和关系；抽取调用不依赖应用侧 Provider/Endpoint |
| 索引与检索 | 全文、pgvector、时间过滤、图查询、RRF、SQL 回读 | 抽取 | 四类查询可用；索引删除后可重建 |
| 读接口 | 图谱总览、子图、搜索、详情；只读鉴权 | 索引 | 客户端不需要任何写接口 |
| 客户端 | 团队记忆导航、图谱、列表、详情、状态与边界 | 读接口 | 页面无审核和编辑入口 |
| 评估与验收 | 真实会话抽样、查询集、时间语义、来源位置、延迟、成本、图谱可读性 | 全链路 | 形成可复现的验收记录 |

## 验收标准

- 同一 turn 重复入队或重复处理，不产生重复记忆和重复来源。
- 同一线程的 turn 按顺序处理；服务重启后任务可继续。
- `MEMORY_ENABLED=false` 时不创建抽取/投影任务、不启动 worker、不调用抽取器或嵌入器、不挂载记忆 API；已有记忆数据保留且不可读。
- `MEMORY_ENABLED=false` 时 `/v1` 请求仍按现有 recording 策略写入会话 JSONL、活动行和活动 rollout 索引；只是不创建记忆任务。
- `MEMORY_ENABLED=false` 时客户端不显示“团队记忆”入口；已有页面显示“团队记忆未启用”。
- `MEMORY_ENABLED=false` 与 `MEMORY_VECTOR_ENABLED=true` 同时配置时，服务拒绝启动。
- 关闭再启用不删除记忆数据；重新启用只处理新 turn，不自动恢复已取消任务或回填关闭期间历史。
- 抽取结果包含脱敏证据、实体和关系；没有证据的候选不进入 `visibility=active`。
- `display_status=active` 的记忆至少有一个带 `thread_id`、`activity_id`、`seq_start`、`seq_end` 的来源；实体提及通过 `source_id`、关系通过 `memory_relation_sources` 回溯到来源。
- `display_status` 由 `visibility`、`conflict_state`、`validity` 正确派生，且不能被读接口反向写回。
- `conflicted`、`suppressed`、`expired` 不出现在客户端主图。
- 全文、向量、时间、图查询都能回 SQL 校验状态轴、来源和证据。
- `first_observed_at`、`last_observed_at`、`valid_from`、`valid_until` 与 `created_at` 语义分离；时间过滤和排序使用正确字段。
- 同一记忆再次确认时 `first_observed_at` 不变、`last_observed_at` 前进；只改状态或置信度时 `last_observed_at` 不变。
- 被取代时新建 memory，旧 memory 保留自己的时间和 `superseded_by`；`updated_at` 不作为新鲜度基准。
- 删除或修改应用侧 Provider、Endpoint、身份或共享规则，不改变记忆抽取结果；删除或更换抽取器不影响 `/v1` 调用。
- 抽取器 API Key 不出现在数据库、管理 API 响应、客户端状态和日志；`MEMORY_ENABLED=false` 时不启动 worker。
- `MEMORY_ENABLED=true` 且抽取器配置缺失或非法时，服务拒绝启动。
- 抽取器只存在 Chat Completions 调用路径；代码中不存在 Responses 抽取分支或协议自动回退。
- `MEMORY_VECTOR_ENABLED=false` 时不需要嵌入模型配置，全文、trigram、时间和图检索仍可用。
- `MEMORY_VECTOR_ENABLED=true` 时嵌入配置缺失或非法拒绝启动；返回维度不一致的任务失败，不写入错误维度向量。
- 嵌入器 API Key 不出现在数据库、管理 API 响应、客户端状态和日志；嵌入器与应用侧 Provider/Endpoint 隔离。
- 主题投影和检索投影重建不改变记忆、来源、实体和关系事实；主题 ID 不作为持久业务引用。
- 客户端只有读操作；没有审核、确认、编辑或删除入口。
- 客户端不显示项目列，不要求项目筛选。
- 图谱默认不超过 80 个节点，支持主题聚合和逐层展开。
- 服务端通过 `cargo fmt --all`、严格 Clippy、`cargo test --all-targets --all-features` 和受影响集成测试。
- 客户端通过现有 `typecheck`、`lint`、`test`，并完成真实数据和主题切换下的视觉验证。

## 风险与待确认

- 嵌入模型选择：内部模型还是外部模型，维度和成本需要确认。
- 实体类型词表是否需要增加行业特有类型；当前先使用固定 11 类。
- 反哺是否纳入当前交付；数据模型和读接口已为其保留。
- 图谱组件的归属：业务侧 Cytoscape.js 还是后续进入 `@stellar/ui`。
- `suppressed`/`expired` 的清理策略和敏感内容删除流程；`active` 记忆和来源默认不设 TTL。
- pgvector 扩展在部署镜像中的启用方式。
- 关闭总开关会取消未处理的抽取/投影任务；关闭期间的历史 turn 不自动回填，若需要回填必须另设显式操作。
- 关闭总开关不删除已有记忆数据，存储仍按长期数据占用容量；删除是独立的数据治理动作。
- 如果合规要求“不保存会话正文”，`MEMORY_ENABLED=false` 不够；需要独立的 recording 关闭或保留策略。
- PostgreSQL 递归 CTE 在 1–2 跳图扩展下的性能尚未验证；Graphiti、Hindsight 等参考方案的图检索多依赖专用图库或记忆服务，需用真实数据压测，不能直接假定 PostgreSQL 足够。
- 实体合并后关系重指向和 `memory_relation_sources` 去重需要真实数据验证，避免合并造成关系丢失或重复边。
- 主题 ID 只在当前投影版本内有效，客户端不能把它当作持久引用；主题重建后的选中态需要重置。
- 抽取器 API Key 存在于部署环境，需要与 `ENCRYPTION_KEY` 同等级管理；轮换后需要重启服务。
- 抽取器是单模型、无回退；模型或上游不可用时记忆抽取暂停，但不影响协议调用。
- 抽取器模型必须提供 OpenAI 兼容 Chat Completions 接口；只提供 Responses 的模型不能用于团队记忆抽取。
- 嵌入模型、维度和成本需要确认；维度变化必须按新 `embedding_version` 重建，不能原地改写旧向量。
- 嵌入器是单模型、无回退；模型或上游不可用时向量召回暂停，但全文、时间、图检索仍可用。

## 与现有设计的关系

- 复用 `2026-08-31-activity-memory-design.md` 的记忆、来源和长期数据思路。
- 取代该设计中关于人工审核、项目作用域、SQLite 并行支持和 FalkorDB 必需的部分。
- 活动正文采集以 `2026-11-04-conversation-content-source-design.md` 为准。
- 活动文件索引以 `2026-10-22-activity-rollout-storage-design.md` 为准。
- 当前代码已有 `memories`、`memory_sources` 和 `Storage::upsert_memory/search_memories`，但没有 worker、实体关系、索引和客户端接口；本设计在其上扩展。

## 外部参考与取舍

- Graphiti（Zep）：时序知识图谱、增量 episode、混合检索和时态失效。借用双时态、图扩展和冲突失效思路，不引入 Neo4j/FalkorDB。
- Hindsight（Vectorize.io）：Retain/Recall/Reflect 记忆生命周期、多路召回和 RRF。借用记忆服务分层与检索组合，不引入 Memory Bank 多租户。
- WeKnora、ChatWiki、RAGFlow：企业知识库的 BM25、向量、图谱混合检索，引用溯源和容器化部署。借用检索与溯源，不把文档解析流水线作为会话记忆主链路。
- Docs2KG：异构文档的实体/关系抽取、结构关系与语义关系、锚点节点加 n 跳扩展。借用图构建方法，不引入 Neo4j。
- GitNexus：代码知识图谱和 MCP。当前不做项目或代码域记忆，仅作为未来扩展参考。
- Confluence、Notion、SharePoint 等商业方案未在本轮 IMA 检索中覆盖，不作为设计依据。

## 权威来源

- `prelay-server/src/store/schema/tables/memories.rs`
- `prelay-server/src/store/schema/tables/memory_sources.rs`
- `prelay-server/src/store/storage/memories.rs`
- `prelay-server/src/store/rollout/mod.rs`
- `prelay-server/docs/superpowers/specs/2026-11-04-conversation-content-source-design.md`
- `prelay-server/docs/superpowers/specs/2026-10-22-activity-rollout-storage-design.md`
- `prelay-client/app/components/dashboard/frame/Shell.vue`
- `prelay-client/package.json`
