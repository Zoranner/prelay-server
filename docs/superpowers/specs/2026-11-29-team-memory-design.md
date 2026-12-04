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
| 审核 | 无人工审核；自动状态和阈值决定展示或隐藏 |
| 生产链路 | 会话落盘 -> PostgreSQL 队列表 -> worker 抽取 -> 归一化 -> 入库/索引 |
| 真相源 | PostgreSQL 是唯一真相源；全文、向量、图都是可重建索引 |
| 检索 | 结构化过滤 + 全文/trigram + pgvector + 图扩展 |
| 客户端 | 一个“团队记忆”页面；图谱为主视图，列表为备选，详情只读 |
| 实体类型 | 固定顶层词表，抽取模型只能从词表选择；主题自动聚类 |
| 规则 | 会话抽取的规则只是团队约定/经验，不作为硬授权；注入时作为上下文 |
| 外部依赖 | 当前实现不引入外部队列服务或独立图/向量数据库；全文、向量、图使用 PostgreSQL 内建能力和扩展，接口保留可替换适配器 |

## 非目标

- 不建立审核台、待办队列、确认弹窗或人工修正流程。
- 不要求会话、活动或记忆绑定项目、仓库或工作目录。
- 不向客户端暴露原始会话正文、工具输出或内部任务状态。
- 不把全文、向量或图数据库当作记忆真相源。
- 不把自动抽取的“规则”当作授权、门禁或强制约束。
- 不改变现有插件、规则包和技能安装体系。
- 不建设完整审计系统；只保留记忆来源、抽取版本和任务状态。

## 领域模型

### 会话与活动

会话内容继续使用每线程一份 append-only JSONL，路径为 `data/sessions/<identity_id>/<YYYY>/<MM>/<DD>/<thread_id>.jsonl`，日期取线程首次创建时间。`activity_rollouts` 保存线程、活动、窗口、行号和校验信息。

记忆抽取以 turn 为单位，使用 `RolloutFile::memory_events()` 读取内容事件，使用 `context_refs_for_turn()` 确定模型当轮实际看到的上下文。历史重放不重复抽取。

### 记忆

记忆是一条可展示、可追溯的团队知识。每条记忆包含：

- 规范化陈述；
- 类型；
- 自动判定状态；
- 置信度；
- 一个或多个来源；
- 可选的有效期和取代关系。

类型使用 `fact`、`decision`、`preference`、`convention`、`lesson`、`incident`。其中 `convention` 表示团队约定或经验，不是授权规则。

### 实体

实体是记忆中的可复用对象，使用固定顶层类型。抽取模型只能从词表选择类型，不能自由发明；无法归类时使用 `other`。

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

实体归一化按别名和名称合并，类型按置信度加权投票确定。类型不确定的实体保留 `raw_type`、`type_confidence` 和候选，不强行归入某个类型。

### 关系

关系使用固定谓词，模型输出原始谓词后归一化：

`part_of`、`depends_on`、`uses`、`owned_by`、`applies_to`、`affects`、`supersedes`、`conflicts_with`、`decided_by`、`related_to`。

关系必须关联断言它的记忆，并保留证据。无法归一的谓词不画边，或降级为 `related_to`。

### 主题

主题是实体和关系图的社区聚类，使用 Leiden/Louvain 等离线算法，属于展示投影，不是存储归属。主题标签由高频实体和词自动生成；同一条记忆可以属于多个主题。

主题用于客户端总览和导航，不用于权限，也不作为检索硬过滤。

## 数据流

```text
会话 turn 完成
  -> 写 memory_ingest_jobs
  -> worker 领取
  -> 读取 JSONL 片段并脱敏
  -> 抽取记忆、实体、关系
  -> 精确去重、语义聚类、冲突检测、实体归一化
  -> 写 memories / sources / entities / relations
  -> 异步更新全文、向量、图索引
  -> 客户端只读查询
```

## 服务端设计

### 入队

每个完成的 turn 写入一条抽取任务。任务只保存定位信息，不复制正文：

```text
memory_ingest_jobs
  id
  thread_id
  activity_id
  seq_start
  seq_end
  extractor_version
  status          pending | processing | completed | failed
  attempts
  next_run_at
  lease_until
  last_error
  created_at
```

幂等键为 `(thread_id, activity_id, extractor_version, seq_start, seq_end)`。重复入队直接忽略。

### 队列

当前使用 PostgreSQL 持久化任务表，不引入外部队列。

- worker 使用 `FOR UPDATE SKIP LOCKED` 领取任务。
- 同一 `thread_id` 使用 advisory lock，保证按 turn 顺序处理。
- 任务有租约、退避重试和最大尝试次数；超过次数进入 `failed` 并告警。
- 队列失败不影响会话记录、协议响应和已入库记忆。
- 队列接口独立，未来可替换为 NATS、Redis Streams 等实现。

### 抽取

worker 读取 `activity_rollouts` 指向的 JSONL 片段，按以下步骤处理：

- 使用 `memory_events()` 跳过 error 和 usage 事件。
- 使用 `context_refs_for_turn()` 还原当轮上下文，避免重复处理历史重放。
- 在发送给抽取模型前完成凭据、请求头、路径中的敏感信息脱敏。
- 只保留文本、工具调用名称、工具参数和必要的工具结果摘要。
- 图片、音频、文件和二进制内容只保留类型占位。
- 通过现有 Provider/Endpoint 配置调用抽取模型，不在记忆模块写死供应商。
- 输出结构化 JSON：记忆、实体、关系、证据、置信度、有效期候选。

抽取提示词、模型和 schema 共同构成 `extractor_version`。版本变化时，旧任务可以按新版本重跑，结果按幂等键更新。

### 归一化与自动状态

候选记忆入库前执行：

- 精确去重：按规范化类型和陈述生成 `normalized_key`。
- 语义聚类：对相似陈述合并候选，保留全部来源。
- 实体归一化：别名合并、类型投票、候选保留。
- 冲突检测：同一 `conflict_key` 出现矛盾陈述时，双方都保留。
- 有效期和取代关系：新事实可以取代旧事实，旧记录保留历史。

不设置 `pending_review`。状态只表示自动处理结果：

| 状态 | 条件 | 客户端 |
| --- | --- | --- |
| `active` | 达到置信度阈值、无冲突、在有效期内 | 展示，可参与检索 |
| `suppressed` | 低置信度、来源不足或证据不完整 | 入库但不展示 |
| `conflicted` | 同一冲突键存在矛盾且未自动裁决 | 默认不展示 |
| `expired` | 超过有效期或被新版本取代 | 不展示 |

自动抽取的 `convention` 只有满足以下条件之一才进入 `active`：用户在会话中明确表达，或多个独立来源重复出现。即使进入 `active`，也只作为团队上下文，不作为硬授权或强制门禁。迁移已有 `pending_review` 数据时，按置信度和证据完整性转为 `active` 或 `suppressed`，不保留人工审核状态。

### 存储模型

在现有表上扩展，不重建记忆存储：

| 表 | 职责 |
| --- | --- |
| `memories` | 记忆当前状态；保留 `kind`、`content`、`confidence`、`status`，增加有效期、取代关系、抽取版本 |
| `memory_sources` | 记忆来源；增加 `thread_id`、`activity_id`、`seq_start`、`seq_end` |
| `memory_entities` | 实体身份、规范名称、固定类型、别名和类型置信度 |
| `memory_entity_mentions` | 记忆与实体的提及关系 |
| `memory_relations` | 记忆断言的主体、谓词、客体、置信度和有效期 |
| `memory_embeddings` | 记忆向量；按模型、版本和维度存储，支持并行重建 |
| `memory_ingest_jobs` | 会话抽取任务 |
| `memory_projection_jobs` | 全文、向量、图索引的幂等投影任务 |
| `memory_context_traces` | 反哺时使用的记忆 ID、规则 ID 和 token 预算，可选 |

不新增 `scope` 或 `project_key` 字段。当前实例内的记忆统一按公司可见处理；敏感内容通过脱敏和 `suppressed` 状态控制。

### 索引与检索

PostgreSQL 是唯一真相源。全文、向量和图索引都可以从 SQL 重建：

- 全文：`tsvector` 或应用侧分词后的 `search_text`，配合 `pg_trgm` 处理名称、错误码和子串。
- 向量：`pgvector`，按 `embedding_model`、`dimension`、`version` 存储。
- 图：`memory_entities`、`memory_relations` 加递归 CTE，支持 1 到 2 跳扩展。

检索顺序：

```text
结构化过滤（状态、类型、时间）
  -> 全文/trigram 召回
  -> 向量召回
  -> RRF 合并
  -> 图扩展
  -> 回 SQL 校验状态、来源和证据
  -> 按置信度、时效、来源数重排
```

规则和约定优先走结构化过滤，不依赖向量相似度。所有索引命中都必须回 SQL 重新读取当前状态，不能直接信任索引里的旧副本。

中文全文检索不能假设 PostgreSQL 默认分词可用。实现时二选一：使用 `zhparser`/`pg_jieba`，或应用侧分词后写 `search_text`。分词器版本变化时重建索引。

当前 Compose 使用 `postgres:16` 官方镜像，不包含 pgvector。启用向量索引时需要换带扩展的镜像或安装扩展，并在测试环境验证。SeaORM 对向量类型没有稳定原生映射时，向量查询放在独立 repository 中使用 raw SQL。

### 读接口

客户端只使用以下读接口，具体路径可按现有路由风格调整，语义固定：

- `GET /api/memory/overview`：主题总览和统计。
- `GET /api/memory/search?q=&type=&topic=`：搜索和筛选。
- `GET /api/memory/{id}`：单条记忆、来源和关联实体。
- `GET /api/memory/graph?entity_id=&depth=1`：当前子图。

没有 POST、PATCH、DELETE 路由。

## 客户端展示

### 导航与页面

侧栏新增“团队记忆”，路由 `/memory`。页面只有一个主视图，不再分“记忆库 / 待审核 / 规则”多个工作台。

```text
[搜索...] [类型▾] [主题▾] [图谱|列表] [刷新]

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
- 节点按 4 个视觉分组着色：组织、系统、知识、事件；具体类型用图标和详情区分。
- 边使用固定谓词；低置信度或推断关系用虚线，冲突关系用红色虚线。
- 边标签在悬停或选中时显示，平时不堆字。
- 点击节点只更新详情，不弹确认框。

### 列表与详情

列表列：陈述、类型、主题、可信度、更新时间。没有项目列。

点击行打开右侧详情，展示：

- 陈述和类型；
- 所属主题；
- 可信度；
- 来源会话和时间；
- 关联实体；
- “以此为中心”和“查看来源”两个只读动作。

### 状态与边界

- 只展示 `active` 记忆；`conflicted`、`suppressed`、`expired` 不进主图。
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

- 根据用户消息和抽取出的实体，检索 `active` 记忆。
- 选择和排序时使用实体重叠、向量相似度、置信度、时效和来源数。
- 约定和决策作为团队上下文注入，不作为硬指令。
- 记录 `memory_context_traces`，活动详情可以只读显示“本次参考了 N 条团队记忆”。
- 没有审核、确认或人工选择步骤。

如果当前只做展示，反哺可以暂不启用；数据模型和读接口仍按同一形态保留。

## 安全与隐私

- 抽取前完成凭据、请求头、密钥和敏感路径脱敏。
- 不把 Provider API Key、Endpoint Token、设备凭据、Cookie 或完整请求头写入记忆。
- 不展示原始会话正文，只展示记忆陈述、脱敏证据和来源位置。
- 一个实例内的记忆默认公司可见；敏感内容通过自动抑制和脱敏控制。
- 原始会话按现有活动保留策略管理；记忆和来源按长期数据管理。
- 删除或过期记忆时，同时删除对应的全文、向量和图索引；索引可重建。
- 使用外部模型抽取时，遵守公司数据出境和供应商审批要求；不允许时使用内部模型。

## 实施规划

以下工作流表示依赖关系，不是架构阶段；目标模型和接口已经确定，实施顺序不改变领域边界。

| 工作流 | 内容 | 依赖 | 完成标准 |
| --- | --- | --- | --- |
| 数据模型 | 扩展 `memories`、`memory_sources`；新增实体、关系、向量、任务表；完成迁移 | 无 | 空库初始化和已有库迁移均可重复执行 |
| 队列与 worker | PostgreSQL 任务表、领取、租约、重试、线程顺序、幂等 | 数据模型 | 重复任务只产生一份记忆和来源；失败可恢复 |
| 抽取与归一化 | 读取 JSONL、脱敏、结构化抽取、实体归一、冲突检测、自动状态 | 队列 | 抽样会话能产出带证据的记忆、实体和关系 |
| 索引与检索 | 全文、pgvector、图查询、RRF、SQL 回读 | 抽取 | 三类查询可用；索引删除后可重建 |
| 读接口 | 图谱总览、子图、搜索、详情；只读鉴权 | 索引 | 客户端不需要任何写接口 |
| 客户端 | 团队记忆导航、图谱、列表、详情、状态与边界 | 读接口 | 页面无审核和编辑入口 |
| 评估与验收 | 真实会话抽样、查询集、延迟、成本、图谱可读性 | 全链路 | 形成可复现的验收记录 |

## 验收标准

- 同一 turn 重复入队或重复处理，不产生重复记忆和重复来源。
- 同一线程的 turn 按顺序处理；服务重启后任务可继续。
- 抽取结果包含脱敏证据、实体和关系；没有证据的候选不进入 `active`。
- `conflicted`、`suppressed`、`expired` 不出现在客户端主图。
- 全文、向量、图查询都能回 SQL 校验状态和证据。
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
- 记忆和来源的保留期限，以及敏感内容的删除策略。
- pgvector 扩展在部署镜像中的启用方式。

## 与现有设计的关系

- 复用 `2026-08-31-activity-memory-design.md` 的记忆、来源和长期数据思路。
- 取代该设计中关于人工审核、项目作用域、SQLite 并行支持和 FalkorDB 必需的部分。
- 活动正文采集以 `2026-11-04-conversation-content-source-design.md` 为准。
- 活动文件索引以 `2026-10-22-activity-rollout-storage-design.md` 为准。
- 当前代码已有 `memories`、`memory_sources` 和 `Storage::upsert_memory/search_memories`，但没有 worker、实体关系、索引和客户端接口；本设计在其上扩展。

## 权威来源

- `prelay-server/src/store/schema/tables/memories.rs`
- `prelay-server/src/store/schema/tables/memory_sources.rs`
- `prelay-server/src/store/storage/memories.rs`
- `prelay-server/src/store/rollout/mod.rs`
- `prelay-server/docs/superpowers/specs/2026-11-04-conversation-content-source-design.md`
- `prelay-server/docs/superpowers/specs/2026-10-22-activity-rollout-storage-design.md`
- `prelay-client/app/components/dashboard/frame/Shell.vue`
- `prelay-client/package.json`
