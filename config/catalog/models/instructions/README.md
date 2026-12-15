# 模型基础指令

按模型 id 存放语言模型的基础指令，用于填入 `language.toml` 中未配置 `base_instructions` 的条目。官方模型的基础指令保留来源原文；项目定制的基础指令用于补充与本地工作流匹配的行为约束。

- 命名：`<模型 id>.md`，与 `../language.toml` 的 `id` 一一对应；只按文件名精确查找，不扫描目录。`_default.md` 是保留的默认基础指令，供没有专属文件的模型使用。
- 来源：官方 Codex 模型的基础指令取自 openai/codex 仓库 `codex-rs/models-manager/models.json` 的 `model_messages.instructions_template`，所属文件统一对齐最新稳定标签 `rust-v0.177.4`；`_default.md` 与该版本的 `prompt.md` 逐字节一致。DeepSeek 基础指令以官方 GPT 基础指令的职责结构为基线，提供中文精简的 Codex 运行契约，不复制规则包内容；模型能力差异由 catalog 字段表达。
- 保真：官方基础指令与来源逐字节一致，不添加文件头、注释或排版调整；所有基础指令文件行尾固定 LF，且不做行尾转换。
- 同步：升级 Codex 后按同一方式重新提取官方基础指令并核对长度与内容；DeepSeek 基础指令只核对与官方职责结构的一致性，不复制新规则。
- 生效：服务端加载目录时按 id 读取本目录，用它填充 `base_instructions` 缺省或为空的条目；顺序为 `language.toml` 显式值 > `<id>.md` > `_default.md`。
- 体量：默认基础指令会套用到没有专属文件的模型；所有基础指令会随 `/api/catalog/models/language` 下发并由客户端写入本机模型档案。增删或替换基础指令后核对模型数量与字符数。

`language.toml` 的模型条目默认不配置 `base_instructions`；需要覆盖时再在条目内显式填写。

现有文件包括 `_default.md`、`gpt-6-luna.md`、`gpt-6.3-astra.md`、`gpt-6.2-sol.md`、`gpt-6.1-terra.md` 四份 GPT 专用基础指令，以及 `deepseek-flash.md`、`deepseek-v4-pro.md` 两份 DeepSeek 专用基础指令。`gpt-6-astra.md`、`gpt-6-sol.md`、`gpt-6.1-sol.md`、`gpt-6.2-astra.md` 对应的模型已从目录下架，基础指令暂留未清理。DeepSeek 两份基础指令当前内容一致，均提供中文精简的 Codex 运行契约，不包含完整的团队授权、提交发布流程或文档规范，只保留不可逆操作授权的安全底线。团队规则由客户端安装的规则包提供，基础指令不承担该职责。没有专用文件的模型继续使用 `_default.md`。
