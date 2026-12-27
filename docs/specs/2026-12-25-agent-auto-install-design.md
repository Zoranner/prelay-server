# 智能体静默安装与更新设计

## 结论

`prelay-client` 在启动后自动检测本机 ChatGPT 桌面端：没有桌面端就从 Prelay 服务端下载智能体安装包并静默安装，已装但版本较低就静默升级。服务端通过新的 `/api/updates/agent` 两个路由提供版本信息与安装包文件；安装包由工作区 `prelay-agent/Build.ps1` 用 Inno Setup 构建（产物在 `prelay-agent/Releases/`），静默执行，不出现安装界面。智能体版本改用我们自己的三段号 `X.Y.Z`（X 为基版大版本号，Y 换基版加一，Z 为修订号），不再使用上游版本加 `+kMMdd` 后缀。

## 依据

- `prelay-client/src-tauri/src/agents/discovery.rs`：`chatgpt_desktop_version` 合并两类桌面端来源——AppModel 包族 `OpenAI.Codex_` 与卸载注册表 `DisplayName` 以 `ChatGPT` 开头且 `Publisher` 为 `OpenAI` 的 `DisplayVersion`；`agents/integrations/codex.rs` 将其记为 `AgentInstallationForm::Desktop`。
- `prelay-client/src-tauri/src/agents/model.rs`：`AgentStatus.version` 优先 CLI 版本，桌面端版本要从 `installations` 的 `desktop` 项取。
- `prelay-client/src-tauri/src/app/update/remote.rs`、`install.rs`：客户端已有 `GET /api/client-update` 与 `/api/client-update/download` 的检查、下载、`/S /R` 启动 NSIS 安装包并退出自身的流程；`app/mod.rs` 在 setup 阶段启动 `UpdateCoordinator` 与 `extensions::spawn_update_checks`（启动后立即检查，并监听 `relay_settings_revision` 在服务地址保存或连接成功后补查）。服务端新路径为 `/api/updates/client`，旧路径保留兼容别名。
- `prelay-server/src/outbound/integrations/client_update.rs`：现有客户端更新目录规则为 `<CLIENT_UPDATE_DIR>/<platform>/<arch>/<version>/<file>`，按版本目录名选最高；`parse_version` 只接受 3 段 `[u64; 3]`。本次把更新根目录收口为 `UPDATES_DIR`（`CLIENT_UPDATE_DIR` 作为兼容别名），客户端和智能体分别使用其下的 `client/`、`agent/` 产品目录。`inbound/api/client_update.rs` 的 `/api/updates/client`、`/api/updates/client/download` 为规范路径，旧 `/api/client-update` 路径保留兼容别名，均在 `inbound/api/mod.rs` 的鉴权路由内，未命中返回 `client_update_unavailable`（HTTP 404）。
- `prelay-client/src-tauri/src/app/update/model.rs`：`parse_version` 只接受 3 段 `[u64;3]`，`is_newer_version` 按三段数值比较；智能体版本定为 `X.Y.Z` 后可直接沿用该规则。
- `prelay-agent/Build.ps1`：Inno Setup 7 生成安装包；`[Setup]` 为 `AppId={{OpenAI-ChatGPT-Offline}}`、`AppName=ChatGPT`、`AppPublisher=OpenAI`、`AppVersion`、`PrivilegesRequired=lowest`、`DefaultDirName={autopf}\ChatGPT`、`RestartApplications=no`；`[Run]` 带 `skipifsilent`；`[Code]` 在 `CurStepChanged` 做 `.codex` 清理与配置、在 `CurUninstallStepChanged` 做卸载清理，静默安装时照常执行。
- 改造前 `Build.ps1` 使用 `$baseVersion + '+k' + MMdd` 版本并对关于页做构建时间 patch；当前已改为从 `version.json` 读取 `X.Y.Z`，同时写入 `app.asar` 根 `package.json`、`owl-app.ini` 的 `AppVersion`、Inno `AppVersion` 与输出文件名，并删除关于页构建时间 patch。
- `Build.ps1` 的 `Set-AsarRootPackageVersion` 在版本变短时用空格补齐，可写入 `26.1.0` 这样的三段版本。
- `prelay-client/src-tauri/src/relay/client/request.rs` 的 `get_bytes` 把整包读进内存，487 MB 的智能体安装包不能用它下载。
- Inno Setup 文档：静默安装可用 `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-`；`CloseApplications` 默认 `yes`，静默模式下会自动关闭并重启占用文件的程序。

## 边界

- 只处理 Windows x64 的 ChatGPT 桌面端离线安装（`Build.ps1` 产物形态）；不安装 `codex` CLI，不覆盖官方 AppModel MSIX。
- 不把智能体安装器迁移到 NSIS，继续用 Inno Setup 静默安装。
- 智能体侧不加 launcher、不加自更新；安装包不做 sha256/签名校验（与现有客户端更新接口一致，可信度依赖内网部署与 TLS 终止层）。
- 不做降级、beta 通道、增量包、断点续传。
- 未在真实 Windows 客户端与内网 Prelay 上联调；验证以单元测试和手工验收步骤为准。
- 版本号改为 `X.Y.Z` 后，关于页不再显示从版本号解码出的编译时间（去掉关于页构建时间 patch）。
- 已有旧式 `26.1212.2500.0+k1225` 离线安装的机器会在首次检查时被当作旧版升级一次，之后进入新规则。

## 目标与非目标

目标：

- 客户端启动（身份就绪后）自动完成「未安装 → 安装」「旧版本 → 升级」，全程无安装界面、无需用户操作。
- 版本比较、下载与安装成功的判据唯一；任何失败都不破坏已有安装。
- 服务端不新增通用多产品框架，只多这一个智能体的更新入口。

非目标：

- 不新增页面或必须点击的操作按钮；只在现有智能体页展示状态。
- 不改 `prelay-client` 自身更新通道与 DTO。
- 不记录智能体安装历史，不写数据库。

## 事实与约束

- 权限：`PrivilegesRequired=lowest` 安装到 `%LOCALAPPDATA%\Programs\ChatGPT`，`prelay-client` 以同一用户运行安装器，不需要 UAC。
- 升级：同一 `AppId` 下再次安装会先静默卸载旧版再安装；`[InstallDelete]` 删除 `{app}` 顶层条目后重新拷贝。
- Inno 静默安装默认 `CloseApplications=yes`，静默模式下会自动关闭并重启占用文件的程序；必须显式关掉，避免静默升级关掉正在使用的 ChatGPT。
- 安装包约 487 MB；下载必须流式写盘且放在后台任务里，不阻塞窗口。
- 管理 API 需要设备凭据：只有已保存服务地址且已注册身份时才可请求（`authenticated_api`）；唤醒方式与 `extensions/checks.rs` 一致。
- 卸载注册表里的 `DisplayVersion` 就是 `AppVersion`；现在含 `+kMMdd` 后缀，改成 `X.Y.Z` 后它也是 prelay-client 检测到的桌面端版本。
- `Build.ps1` 现在把 `$version` 写四处：`app.asar` 根 `package.json`、`owl-app.ini` 的 `AppVersion`、Inno `AppVersion`、输出文件名；必须一起改。
- `AgentStatus.version` 在同时装有 CLI 时是 CLI 版本，不能拿来跟智能体包版本比较。

## 方案与取舍

### 职责与链路

`prelay-client` 是唯一的安装执行者，Prelay 服务端只读下发，安装期副作用仍全部由 Inno 安装包完成。

```text
prelay-client 启动 / 服务地址或身份变化
  -> 检测本机桌面端（离线安装 / MSIX）
  -> GET /api/updates/agent?platform=windows&architecture=x64
  -> 未安装或本地版本较低 -> 下载到 cache -> /VERYSILENT ... 静默安装
  -> 复检 DisplayVersion == 服务端 version -> 推送状态、刷新 agents_status
```

客户端在 `setup` 阶段启动一个后台任务（与 `extensions::spawn_update_checks` 同位置、同模式）：启动后立即检查一次，并监听 `relay_settings_revision`，服务地址保存或连接成功后补查；未配置服务或未注册身份时跳过。同一时刻只允许一轮检查/安装。

### 决策规则

- **桌面端存在性**：离线安装（卸载注册表 `DisplayName` 以 `ChatGPT` 开头、`Publisher=OpenAI`）或 AppModel `OpenAI.Codex_` 包族任一存在，即认为已有桌面端。
- **可升级对象**：仅离线安装形态。取离线安装的 `DisplayVersion` 作为本机版本。
- 没有桌面端 → 安装服务端最新包。
- 只有 MSIX、没有离线安装 → 跳过，不并存两种安装形态。
- 有离线安装 → 按三段数值 `X.Y.Z` 比较：服务端版本更大才升级，相等或更小不动作。
- 离线版本无法解析为三段 `X.Y.Z`（如旧 `26.1212.2500.0+k1225`）→ 视为旧版，安装最新包一次。
- 只装了 `codex` CLI 不算桌面端，仍会安装桌面端。
- 请求得到 `agent_update_unavailable`（404）→ 视为无可用包，不动作；其他错误只记录，下次启动重试。
- ChatGPT 离线安装目录下存在任意运行进程（包括 `ChatGPT.exe`、`codex.exe`、`node_repl.exe` 等）→ 本轮延后（Deferred），不终止、不关闭任何进程，下次启动或下一次唤醒再试。检测按进程可执行文件路径是否位于卸载注册表记录的安装目录下判断，不按进程名判断。

### 协议与版本

智能体版本固定为三段十进制 `X.Y.Z`：

- `X`：基版（MSIX）的大版本号，取基版第一段数字（如 `26.1212.2500.0` → 26）。
- `Y`：该 `X` 下换基版的次数；第一个基版为 1，换一次基版 +1，大版本变化时重新从 1 开始。
- `Z`：同一基版内的修订号，从 0 开始；换基版归零。

例：基版 `26.1212.2500.0` 首次构建 `26.1.0`，同基版修订 `26.1.1`；换基版 → `26.2.0`；基版大版本变为 27 → `27.1.0`。

`prelay-protocol/src/agent_update.rs`：

- `AgentUpdateTarget { platform, architecture }`（camelCase）。
- `AgentUpdateResponse { version, file_name, download_path }`。
- `ProtocolErrorCode::AgentUpdateUnavailable => "agent_update_unavailable"`，HTTP 404（`http_status_for`）。

比较规则就是现有的三段 `parse_version`（`[u64;3]` 字典序），服务端选最高目录与客户端判是否升级共用同一条规则；不新增 `AgentVersion` 类型。`ClientUpdate*` DTO 不改。

### 服务端

- 路由：`GET /api/updates/agent?platform=&architecture=` 返回 `AgentUpdateResponse`；`GET /api/updates/agent/download?platform=&architecture=` 返回 `application/octet-stream` 与 `Content-Disposition`。两者挂在 `inbound/api/mod.rs` 的鉴权层内，沿用设备凭据。
- 更新根目录：`UPDATES_DIR`（默认 `updates`；Compose 容器 `/app/updates`）。`CLIENT_UPDATE_DIR` 仅在 `UPDATES_DIR` 未设置时作为同一根目录的兼容别名。产品目录统一在根下分叉：`<UPDATES_DIR>/client/<platform>/<arch>/<version>/<file>` 与 `<UPDATES_DIR>/agent/<platform>/<arch>/<version>/<file>`。
- 存储：`AgentUpdateStore { root }`，`root = <UPDATES_DIR>/agent`（默认 `updates/agent`）。布局 `<root>/<platform>/<arch>/<version>/<file>`：扫描 `<root>/<platform>/<arch>` 下能被三段 `parse_version` 解析的版本目录，每目录必须恰有一个安全文件名（字母数字与 `. - _`），取三段数值最大者；目录缺失、无可解析版本或多文件视为无包，返回 `agent_update_unavailable`。
- 不加 GitHub 刷新任务，不新增数据库表；发布即把安装包放进该目录。`ClientUpdateCache` 改读 `<UPDATES_DIR>/client`，GitHub 刷新也只写该目录。旧 `updates/<platform>/...` 布局需一次性迁到 `updates/client/<platform>/...`，不保留双路径扫描。
- `AppState` 增加 `agent_update`，`bootstrap/serve.rs`、`bootstrap/test_support.rs` 接线；README「客户端更新」一节补目录约定与路由。

### 客户端实现

- 新模块 `src-tauri/src/app/agent_update/`：`mod.rs`（状态与命令）、`remote.rs`（请求）、`store.rs`（下载缓存）、`install.rs`（安装器启动、进程检测）、`runner.rs`（调度与决策）。
- `relay/client/request.rs` 增加流式下载到文件的请求方法；下载写 `.tmp` 再原子改名，同版本已缓存则复用。
- `agents/discovery.rs` 增加可供决策读取的离线安装版本、MSIX 存在性与离线安装目录接口；不改 `AgentStatus` 现有字段与 CLI 优先语义。安装前枚举进程，若任一进程的可执行文件路径位于该安装目录下（包含 `node_repl.exe`、`codex.exe` 等），本轮判为占用并延后。
- 安装：`Command::new(installer).args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/SP-"])`，等待退出；退出码非 0 或复检版本不等于目标版本视为失败。`[Run]` 的 `skipifsilent` 保证静默安装不自动启动 ChatGPT。
- 并发：智能体安装期间占用既有活动闸门（`extension_activity` 或等价计数），`client_update_install` 期间不启动安装，安装中延后客户端自更新。
- 状态：Tauri command `agent_install_status` 与事件 `agent-install:status`，状态 `checking / downloading / installing / deferred / failed(错误码) / installed`；`智能体` 页在空态或版本旁展示，安装成功后刷新 `agents_status`。不新增弹窗与操作按钮。

### 安装包（`Build.ps1`）

- 保留 Inno Setup。`[Setup]` 增加 `CloseApplications=no`（静默安装不关闭正在使用的 ChatGPT），以及已确认的固定路径设置 `DisableDirPage=yes`、`UsePreviousAppDir=no`。
- 不改 `AppId`、`AppName`、`AppPublisher`、`[Run]` 的 `skipifsilent`、`[Code]` 的安装/卸载清理；`AppVersion` 改为我们的 `X.Y.Z`。
- 新增 `version.json`（与 `Build.ps1` 同目录）：`{ "base": "26.1212.2500.0", "version": "26.1.0" }`。
  - `base` 与选中的 MSIX 基版一致时直接使用 `version`；发修订就改 `Z`（或 `-Version` 指定）。
  - 基版变化时自动计算：同 `X` → `Y+1`、`Z=0`；`X` 变了 → `X=新基版第一段`、`Y=1`、`Z=0`；写回 `version.json`。
- `$version` 不再拼 `$baseVersion + '+k' + MMdd`：`app.asar` 根 `package.json`、`owl-app.ini` 的 `AppVersion`、Inno `AppVersion`、输出文件名统一使用 `version.json` 的 `X.Y.Z`。
- 删除关于页构建时间 patch（`Update-AboutDialogBuildStamp`，`Build.ps1:765-779` 及其调用）；版本号不再编码日期。
- 发布：把 `prelay-agent/Releases/OpenAI.Codex_26.1.0_x64.exe` 放进服务端 `<UPDATES_DIR>/agent/windows/x64/26.1.0/`。文件名不再含 `+`。

### 被否的备选

- 复用客户端更新接口加 `product` 参数：旧服务端会忽略未知参数，把 `prelay-client` 的安装包当智能体包返回，客户端可能装错包；单独的产品子路由对旧服务端是 404，可安全跳过。
- 迁移到 NSIS：现有 Inno 脚本含约 600 行 Pascal 的配置整理与清理及 `[InstallDelete]`/`[Icons]` 等，重写成本与回归风险远大于复用 `/VERYSILENT`。
- 在智能体里做 launcher/自更新：被否，改由 `prelay-client` 作为执行者。
- 用 `get_bytes` 读整包：约 487 MB 内存峰值，否决。

## 影响面

- `prelay-protocol`：新增 `src/agent_update.rs`、错误码、导出与测试；更新 `prelay-server`、`prelay-client` 的 submodule 指针。
- `prelay-server`：新增 `outbound/integrations/agent_update.rs`、`inbound/api/agent_update.rs`；修改 `inbound/api/mod.rs`、`lib.rs`（`AppState`）、`bootstrap/serve.rs`、`bootstrap/test_support.rs`、`service/response/status.rs`、README。
- `prelay-client`：新增 `app/agent_update/*`；修改 `app/mod.rs`（setup 启动任务）、`relay/client/request.rs`、`agents/discovery.rs`；前端 `app/composables/agent/*`、`app/components/agents/workspace/Content.vue`、`app/types/relay.ts`；错误文案。
- `prelay-agent`：已新增 `version.json`；`Build.ps1` 用 `X.Y.Z` 覆盖四处版本、删除关于页构建时间 patch，并在 `[Setup]` 增加 `CloseApplications=no`、`DisableDirPage=yes`、`UsePreviousAppDir=no`，产物输出到 `Releases/`。
- 部署：在 `<UPDATES_DIR>/agent/windows/x64/<版本>/` 放入安装包（Compose 挂载的容器 `/app/updates` 根下）；新增 `UPDATES_DIR`（`CLIENT_UPDATE_DIR` 兼容别名），无数据库表或迁移。

## 对象与归属

- 智能体安装包与「最新版本」是 Prelay 服务端部署目录里的只读内容，不进数据库。
- 本机已装智能体版本的权威来源是卸载注册表（Inno 写入）与 AppModel；`prelay-client` 只读，不另存权威版本。
- 下载缓存与本次安装状态属于 `prelay-client` 的 app cache（`agent-update/`），可重建。
- 安装副作用（文件、快捷方式、`.codex` 配置清理）由 Inno 安装包负责；`prelay-client` 只负责拉起与等待。

## 状态轴

| 条件 | 判定 | 动作 |
| --- | --- | --- |
| 未配置服务地址或未注册身份 | 不可检查 | 跳过，等 `relay_settings_revision` |
| 无桌面端（无离线安装、无 MSIX） | 需安装 | 取最新包，下载并静默安装 |
| 仅 MSIX | 非受管形态 | 跳过 |
| 离线安装版本 ≥ 服务端版本 | 已最新 | 跳过 |
| 离线安装版本 < 服务端版本 | 需升级 | 下载并静默安装 |
| 服务端无包（404 `agent_update_unavailable`） | 无可用包 | 跳过 |
| ChatGPT 安装目录下存在任意进程 | 占用 | Deferred，下次启动再试 |
| 下载或安装失败 | 失败 | 记录错误，下次启动重试 |

客户端安装状态：`idle -> checking -> downloading -> installing -> installed | failed`；`checking -> deferred`。

## 操作归属

- 启动检查与决策：`prelay-client` 后台任务，不阻塞窗口。
- 版本比较：三段数值 `X.Y.Z`（`parse_version` 规则）。
- 下载、缓存、启动安装器、等待、复检：`prelay-client`。
- 落盘、注册表、快捷方式、`.codex` 配置：Inno 安装包（静默参数下照常执行）。
- 发布新版本：发布者把 `Build.ps1` 产物放进服务端目录。
- 用户：无需操作；安装完成后手动打开 ChatGPT。

## 不变量

- 检测依赖的卸载信息不变：`DisplayName` 以 `ChatGPT` 开头、`Publisher=OpenAI`、`DisplayVersion=$version`。
- `ClientUpdate*` DTO 不变；`/api/client-update` 与 `/api/client-update/download` 保留为兼容别名。
- 不主动终止或关闭任何进程，`CloseApplications=no`；安装目录下存在任意进程时只延后，不启动安装器。
- 只升不降；版本相等不重装；只有能解析为 `X.Y.Z` 的离线版本参与大小比较，旧式非 `X.Y.Z` 版本升级一次后进入新规则。
- 版本号唯一来自 `version.json`，`X/Y/Z` 含义固定（基版大版本 / 基版序号 / 修订号）。
- 管理 API 仍需设备凭据，不新增匿名下载路由。
- 服务端只读扫描目录，重启后状态自动重建。

## 验证方式

- `prelay-protocol`：DTO 序列化；错误码注册表；`cargo fmt --all`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo test`。
- `prelay-server`：`AgentUpdateStore` 选最高版本、忽略非法目录、多文件返回无包；路由 200、404 `agent_update_unavailable`、缺凭据 401；下载头；同一套 cargo 检查与 `TEST_POSTGRES_URL` 测试。
- `prelay-client`：决策用例（无桌面端→安装、仅 MSIX→跳过、新式旧版→升级、等/新→跳过、旧式 `26.1212.2500.0+k1225`→升级一次、404→跳过、安装目录内存在 `ChatGPT.exe`/`node_repl.exe`/`codex.exe` 任一进程→Deferred）；静默参数；缓存复用与临时文件；状态迁移；`cargo fmt`/`clippy`/`test` 与前端 `bun test`/`typecheck`/`lint`。
- 安装包：`version.json` 规则（同基版、同 X 换基版、换 X）与四处版本一致；产物名为 `OpenAI.Codex_<X.Y.Z>_x64.exe`；在测试机执行 `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-`，确认无界面、退出码 0、卸载项 `DisplayVersion` 为 `X.Y.Z`、`ChatGPT.exe` 未自动启动；ChatGPT 运行中时安装失败且该进程未被关闭。
- 联调（人工）：服务端放入 `<UPDATES_DIR>/agent/windows/x64/26.1.0/OpenAI.Codex_26.1.0_x64.exe`；干净机器首次启动 `prelay-client` → 自动安装；再次启动不重复安装；放入 `26.1.1` → 自动升级；删除目录 → 404 无动作。

## 回退

- 服务端：删除 `<UPDATES_DIR>/agent` 目录即让客户端得到 404、不动作；移除新路由与 Store 无数据迁移。
- 客户端：移除 setup 中的启动调用即停用自动安装；已有安装不受影响。
- 安装包：保留上一版本 exe，需要降级时手工运行旧安装包（客户端不做降级）。
- app cache 下的下载文件可安全删除，不涉及用户数据。
