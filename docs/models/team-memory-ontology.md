---
status: draft
owner: 待指定
---

# 团队记忆本体模型卡

本卡定义团队记忆的轻量本体：实体类型、关系谓词、约束、版本和降级规则。它不定义数据库表、接口字段或迁移步骤，这些以主设计文档为准。

2026-12-12 初稿：采用受控词表，不采用 OWL、RDF、推理机或在线本体编辑。

2026-12-23 修订：明确 `other` 无视觉分组，图谱关系边是断言关系的聚合投影，本体版本变化必须使投影版本和主题引用失效。

## 决策摘要

| 决策 | 结论 | 状态 |
| --- | --- | --- |
| 本体形态 | 轻量本体 / 受控语义层，由代码和协议维护 | 待确认 |
| 真相源 | PostgreSQL 仍是唯一真相源，不引入图数据库或本体服务 | 已确认 |
| 类型范围 | 实体固定 11 类加 `other`，关系固定 10 个谓词 | 已确认 |
| 约束强度 | domain/range 用于校验和降级，不阻断记忆写入 | 待确认 |
| 推理 | 不做自动推理；派生关系只进入投影并标记 `inferred` | 待确认 |
| 主题 | 主题是社区投影，不是本体类，不进入实体类型或关系谓词 | 已确认 |
| 客户端 | 只读展示；本体不在客户端编辑 | 已确认 |

## 分层

```text
本体层
  实体类型、关系谓词、domain/range、别名规则、版本

断言层
  memories、memory_sources、memory_entity_mentions、memory_relations

投影层
  memory_topics、主题归属、全文、向量、图谱读模型
```

本体层只回答“允许怎么表达”，不决定“事实是什么”。断言层保存会话中实际出现的记忆、实体和关系；投影层可以重建，不能覆盖断言层。

## 实体类型

实体类型是实体自身的稳定属性，不从所属记忆、主题或枢纽继承。

| 类型 | 定义 | 视觉分组 | 典型例子 |
| --- | --- | --- | --- |
| `project` | 项目或产品 | 组织 | Prelay、发布控制台 |
| `team` | 团队或部门 | 组织 | Prelay 团队、平台组 |
| `person` | 人员 | 组织 | 某位负责人 |
| `customer` | 客户或外部组织 | 组织 | 外部客户、合作方 |
| `service` | 服务、组件或模块 | 系统 | 网关、抽取 worker、任务队列 |
| `repository` | 代码仓库 | 系统 | 客户端仓库、服务端仓库 |
| `technology` | 技术、框架、数据库或工具 | 系统 | PostgreSQL、pgvector |
| `decision` | 决策对象 | 知识 | 发布策略、技术选型 |
| `convention` | 约定或规范 | 知识 | 回归测试规范、脱敏规则 |
| `document` | 文档、方案或报告 | 知识 | 变更说明、事故报告 |
| `incident` | 事件、故障或问题 | 事件 | 上游超时、数据迁移失败 |
| `other` | 无法归类 | 未分组（无 `visual_group`） | 保留 `raw_type` 和候选 |

约束：

- 实体类型只能来自上表，抽取模型不能自由发明。
- 无法归类时使用 `other`，保留 `raw_type`、`type_confidence` 和候选；不强行猜成某类。
- 类型按来源加权投票，不按同一来源内的重复提及重复计数。
- 视觉分组是客户端投影，不是本体子类；只取组织、系统、知识、事件四个值。`other` 不设置 `visual_group`，客户端用未分组样式显示。
- 不建立实体子类层级。以后增加层级时，旧类型仍是合法类型。

## 关系谓词

| 谓词 | 含义 | 建议主体 domain | 建议客体 range | 对称/传递 | 约束 |
| --- | --- | --- | --- | --- | --- |
| `part_of` | 属于某个整体 | service、repository、technology、document、team | project、service、team、technology、document | 传递 | 不自动产生反向关系 |
| `depends_on` | 依赖 | project、service、repository、technology | service、repository、technology | 非传递 | 依赖环只记录事实，不做推理 |
| `uses` | 使用 | project、service、team、person | service、repository、technology | 非传递 | 不等同于 `depends_on` |
| `owned_by` | 负责方 | project、service、repository、technology、document | team、person、customer | 非传递 | 客体是组织类实体 |
| `applies_to` | 适用于 | decision、convention、document | project、service、team、person、technology、repository | 非传递 | 约定和决策的适用范围 |
| `affects` | 影响 | incident、service、technology、decision | project、service、team、document、customer | 非传递 | 事件和服务影响面 |
| `supersedes` | 取代 | decision、convention、document | 同主体类型 | 非传递 | 不改变记忆 `visibility`，不触发状态迁移 |
| `conflicts_with` | 冲突 | 任意实体 | 任意实体 | 对称 | 不改变记忆 `visibility` |
| `decided_by` | 由谁决定 | decision | team、person | 非传递 | 主体必须是决策对象 |
| `related_to` | 相关 | 任意实体 | 任意实体 | 对称 | 兜底谓词；无法归一时使用 |

domain/range 是校验提示，不是抽取硬门禁：

- 类型不满足 domain/range 时，优先降级为 `related_to`，或省略这条关系。
- 不因为关系不合法而丢弃整条记忆。
- 不把原始谓词直接暴露给客户端；客户端只读归一后的谓词和中文显示名。
- `supersedes` 和 `conflicts_with` 只表示实体之间的业务关系，不改变记忆可见性。

## 两套类型轴

实体类型和记忆类型是两套独立轴，不能混用。

| 轴 | 取值 | 作用 |
| --- | --- | --- |
| 实体类型 `entity_type` | 11 类加 `other` | 描述实体是什么 |
| 记忆类型 `memory_kind` | `fact`、`decision`、`preference`、`convention`、`lesson`、`incident` | 描述这条记忆是什么断言 |

`decision`、`convention`、`incident` 同时出现在两套轴里，但语义不同：

- 实体类型 `decision` 是一个决策对象；记忆类型 `decision` 是一条记录该决策的断言。
- 实体类型 `convention` 是一条规范对象；记忆类型 `convention` 是一条约定断言。
- 实体类型 `incident` 是一个事件对象；记忆类型 `incident` 是一条事件断言。

客户端必须分别标注，不能把记忆类型当作实体类型显示。

## 主题与图谱

- 主题是实体和关系图的社区投影，不是本体类。
- 同一条记忆和同一个实体都可以属于多个主题。
- 主题到实体的边是 `topic_contains`，实体之间的关系边是 `relation`。
- `topic_contains` 不套用关系谓词，不参与 domain/range 校验。
- 主题 ID 只在当前 `projection_version` 内有效，不能作为持久业务引用。
- 主题不用于权限，也不作为检索硬过滤。
- 图 `relation` 边是按规范化三元组聚合的投影，不承载 `memory_relations.relation_id`，不能替代断言层面的关系身份。
- `conflicts_with`、`related_to` 等对称谓词只用于语义判断时，断言层保留原始主体和客体；图投影聚合前可以规范化端点顺序，但不能把规范化后的方向写回断言层。
- `memory_relations.inferred=true` 表示抽取器把该关系标为推断所得；它仍是带记忆来源的断言，不等同于系统自动推理。
- 系统推导的关系只进入投影并带 `inferred` 标记，不写回 `memory_relations`；图边只有在没有任何 `inferred=false` 的直接断言支撑时才标记为完全推断。推导边不能覆盖直接断言。

## 版本

本体版本是部署常量，不是用户可编辑数据。

```text
ontology_version = 实体类型集合 + 关系谓词集合 + domain/range 规则 + 别名归一规则
```

版本规则：

- 新增、删除或重命名实体类型、关系谓词、domain/range 规则时，提升 `ontology_version`。
- 新抽取使用新版本；旧记忆、实体和关系保留写入时的版本，不做破坏性重写。
- 投影、校验和客户端读模型可以按版本重建。
- 版本变化不自动改变记忆 `visibility`，不自动删除实体或关系。
- `prelay-protocol` 的图谱响应已带 `ontology_version`；数据库 schema 的落点和迁移方式仍待确认。
- `ontology_version` 变化涉及图谱或主题投影时，必须同时产生新的 `projection_version`；旧图谱游标、主题 ID 和主题选中态随之失效。

## 降级与证据

| 情况 | 处理 |
| --- | --- |
| 实体类型未知 | 写 `other`，保留 `raw_type` 和候选 |
| 关系谓词未知 | 降级 `related_to`，或省略关系 |
| domain/range 不满足 | 降级 `related_to`，或省略关系 |
| 关系置信度低 | 保留事实，服务端检索可降权；读模型返回 `confidence` 数值，客户端不自行设阈值改变状态或线型 |
| 关系是推导结果 | 只进入投影，标记 `inferred=true`，不写回 `memory_relations` |
| 证据不足 | 记忆保持 `suppressed`，不展示给客户端 |

任何降级都不能伪造实体类型或关系谓词，也不能删除已有记忆。

## 智能体查询契约

智能体不直接写 SQL，也不直接遍历全图；通过类型化记忆工具查询。

| 工具 | 输入 | 输出 |
| --- | --- | --- |
| `search_memories` | 查询文本、记忆类型、`entity_id`、`topic_id + projection_version`、时间范围 | 记忆摘要、脱敏证据片段、置信度、可见性 |
| `get_entity` | `entity_id`，或用于候选检索的查询文本 | 候选实体引用、类型、别名、所属主题 |
| `get_relations` | `entity_id`、谓词、方向、深度不超过 2 | 关系断言、`relation_id`、来源、置信度、`inferred` |
| `get_memory` | `memory_id` | 记忆详情、来源、实体、关系、证据 |

查询结果必须带：

- 记忆陈述
- 来源和证据片段
- 置信度
- `visibility`
- `inferred`
- `ontology_version`
- 实体规范名和别名

查询结果中的实体、主题、来源和关系使用稳定 ID；包含主题引用的结果同时带 `projection_version`。本体用于查询扩展、类型过滤、关系方向和多跳约束；全文、向量、图扩展和时间/置信度重排仍然是召回主体。本体不能替代混合检索。

## 不变量

- 一个实体只有一个稳定 `entity_id`；别名和类型不产生第二份实体。
- 实体类型和关系谓词只能来自受控词表；降级出口是 `other` 和 `related_to`。
- 关系 subject/object 必须是 canonical entity；合并后通过 canonical entity 读取。
- `topic_contains` 不是业务关系，不能套用关系谓词。
- 图 `relation` 边是聚合投影，不是关系断言身份；来源和逐关系证据必须能回读到记忆详情或关系断言。
- `other` 不进入四个视觉分组，也不产生第五个本体类型分组。
- 本体版本变化不改变记忆事实和 `visibility`。
- 推导关系不能覆盖、替代或删除已断言关系。
- 客户端只读；不提供本体编辑、类型确认或关系编辑入口。

## 非目标

- 不引入 OWL、RDF、推理机或本体服务。
- 不引入图数据库或独立向量数据库。
- 不允许用户在线定义实体类型或关系谓词。
- 不把主题当作本体类。
- 不把团队约定当作授权、门禁或权限规则。
- 不用本体完整性替代抽取质量和证据链。

## 待确认

| 问题 | 影响 | 当前处理 |
| --- | --- | --- |
| `ontology_version` 落库位置 | 迁移、校验和读模型 | 先作为部署常量和模型卡字段 |
| domain/range 是否硬校验 | 抽取召回和关系质量 | 先作为校验提示，不阻断记忆写入 |
| `part_of` 是否做传递闭包 | 图查询结果和性能 | 先不推理，只在查询层按需展开 |
| `owned_by` 是否允许 customer | 组织关系语义 | 先允许，待真实数据验证 |
| 关系原始谓词是否保留 | 调试和迁移 | 先只写日志，不进入客户端读模型 |

## 参考方向

- Graphiti / Zep：增量 episode、实体关系、时间有效性和混合检索。
- Microsoft GraphRAG：实体关系图、社区投影和分层摘要。
- Neo4j GraphRAG、LlamaIndex PropertyGraphIndex：受控 schema 抽取与混合检索。
- Stardog、Ontotext GraphDB、Palantir Foundry Ontology：显式本体和约束的成熟实践；只借用约束与版本纪律，不引入重本体栈。

## 权威来源

- 主设计：`prelay-server/docs/specs/2026-11-29-team-memory-design.md`
- 团队记忆模型卡：`prelay-server/docs/models/team-memory.md`

本卡只记录本体决策和边界；字段、索引、接口和迁移细节以主设计文档为准。
