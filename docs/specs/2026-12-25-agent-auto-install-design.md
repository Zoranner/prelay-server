# 智能体静默安装与更新设计

## 结论

`prelay-client` 在启动后自动检测本机 ChatGPT 桌面端，并把机器收敛为“最多一个、由 Prelay 管理的离线安装”：没有桌面端时下载服务端安装包并静默安装；已有离线安装且版本较低时，先把安装包在后台解压到客户端缓存中的 staging 目录（不触碰安装目录），等安装目录内没有进程时再把 staging 与安装目录快速切换，并用同一安装包完成卸载器、注册表和配置收尾。

检测到多个离线安装（不同版本或不同目录）或 AppModel MSIX 时，客户端先保证目标离线安装完成安装或更新并复核成功，再卸载所有其它可枚举的离线安装和当前用户 `OpenAI.Codex_*` MSIX 包，最后重新注册目标离线安装，使最终状态只保留一个目标离线安装。只有 MSIX 且没有可用离线包时保留 MSIX，不先移除用户唯一可用的 ChatGPT。服务端通过 `/api/updates/agent` 两个路由提供版本信息与安装包文件；安装包由工作区 `prelay-agent/Build.ps1` 用 Inno Setup 构建（产物在 `prelay-agent/Releases/`），静默执行，不出现安装界面。智能体版本使用三段号 `X.Y.Z`（X 为基版大版本号，Y 换基版加一，Z 为修订号），不再使用上游版本加 `+kMMdd` 后缀。

## 依据

- `prelay-client/src-tauri/src/domains/agents/discovery.rs`：`chatgpt_desktop_version` 合并两类桌面端来源——AppModel 包族 `OpenAI.Codex_` 与卸载注册表 `DisplayName` 以 `ChatGPT` 开头且 `Publisher` 为 `OpenAI` 的 `DisplayVersion`；`domains/agents/integrations/codex.rs` 将其记为 `AgentInstallationForm::Desktop`。
- `prelay-client/src-tauri/src/domains/agents/model.rs`：`AgentStatus.version` 优先 CLI 版本，桌面端版本要从 `installations` 的 `desktop` 项取。
- `prelay-client/src-tauri/src/domains/update/client/remote.rs`、`install.rs`：客户端已有 `GET /api/client-update` 与 `/api/client-update/download` 的检查、下载、`/S /R` 启动 NSIS 安装包并退出自身的流程；`runtime/mod.rs` 在 setup 阶段启动 `UpdateCoordinator` 与 `extensions::spawn_update_checks`（启动后立即检查，并监听 `relay_settings_revision` 在服务地址保存或连接成功后补查）。服务端新路径为 `/api/updates/client`，旧路径保留兼容别名。
- `prelay-server/src/outbound/integrations/client_update.rs`：现有客户端更新目录规则为 `<CLIENT_UPDATE_DIR>/<platform>/<arch>/<version>/<file>`，按版本目录名选最高；`parse_version` 只接受 3 段 `[u64; 3]`。本次把更新根目录收口为 `UPDATES_DIR`（`CLIENT_UPDATE_DIR` 作为兼容别名），客户端和智能体分别使用其下的 `client/`、`agent/` 产品目录。`inbound/api/client_update.rs` 的 `/api/updates/client`、`/api/updates/client/download` 为规范路径，旧 `/api/client-update` 路径保留兼容别名，均在 `inbound/api/mod.rs` 的鉴权路由内，未命中返回 `client_update_unavailable`（HTTP 404）。
- `prelay-client/src-tauri/src/domains/update/client/model.rs`：`parse_version` 只接受 3 段 `[u64;3]`，`is_newer_version` 按三段数值比较；智能体版本定为 `X.Y.Z` 后可直接沿用该规则。
- `prelay-agent/Build.ps1`：Inno Setup 7 生成安装包；`[Setup]` 为 `AppId={{OpenAI-ChatGPT-Offline}}`、`AppName=ChatGPT`、`AppPublisher=OpenAI`、`AppVersion`、`PrivilegesRequired=lowest`、`DefaultDirName={autopf}\ChatGPT`、`RestartApplications=no`；`[Run]` 带 `skipifsilent`；`[Code]` 在 `CurStepChanged` 做 `.codex` 清理与配置、在 `CurUninstallStepChanged` 做卸载清理，静默安装时照常执行。
- 改造前 `Build.ps1` 使用 `$baseVersion + '+k' + MMdd` 版本并对关于页做构建时间 patch；当前已改为从 `version.json` 读取 `X.Y.Z`，同时写入 `app.asar` 根 `package.json`、`owl-app.ini` 的 `AppVersion`、Inno `AppVersion` 与输出文件名，并删除关于页构建时间 patch。
- `Build.ps1` 的 `Set-AsarRootPackageVersion` 在版本变短时用空格补齐，可写入 `26.1.0` 这样的三段版本。
- `prelay-client/src-tauri/src/adapters/server/client/request.rs` 的 `get_bytes` 把整包读进内存，约 510 MB 的智能体安装包不能用它下载。
- Inno Setup 文档：静默安装可用 `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-`；`CloseApplications` 默认 `yes`，静默模式下会自动关闭并重启占用文件的程序。
- `prelay-client/src-tauri/src/domains/update/agent/runner.rs`：启动后只在首次和 `relay_settings_revision` 变化时发起新一轮检查；进入占用等待后按周期和窗口聚焦继续，不通过定时轮询服务端版本。
- `prelay-client/src-tauri/src/domains/update/agent/install.rs`：当前只把安装包当完整安装器启动；进程占用检查按最终路径判断，任何可执行文件位于安装目录内的进程都算占用（含 `node_repl.exe`、`codex.exe`）。
- `prelay-agent/Build.ps1`：当前安装包约 510 MB（基版 MSIX 约 776 MB），`Compression=lzma`、`SolidCompression=yes`；安装时先按 `[InstallDelete]` 清空 `{app}` 顶层条目，再由 `[Files]` 写入完整负载。完整解压不能放进开机空窗。
- Inno Setup 7 文档：`Uninstallable`、`CreateUninstallRegKey` 支持脚本布尔表达式；所有带参数的条目都支持 `Check`（含 `[Files]`、`[InstallDelete]`、`[UninstallDelete]`、`[Icons]`）；支持 `{param:...}`、`{code:...}` 常量。`/DIR` 在 `DisableDirPage=yes` 时仍会改变 `{app}`（Inno 4.1 起不再忽略）；为让 `{app}` 始终指向真实安装目录（配合 `UsePreviousAppDir=no`），`/STAGE` 使用脚本化 `DestDir` 只重定向 `[Files]` 写入 staging。
- `prelay-client/src-tauri/src/preferences/autostart.rs`：客户端默认开启开机自启动（`--autostart`、`silent_start`），开机后可在后台执行切换检查。
- 当前发现结果只保留一个离线安装（按版本排序取最高）和 AppModel 版本/存在性，不保留完整离线安装清单和 MSIX `PackageFullName`；多目录、多版本安装会被忽略。
- `prelay-agent/Build.ps1` 的 Inno 卸载器在 `CurUninstallStepChanged` 调用 `CleanupCodexDesktopUninstall`，会修改共享 `%USERPROFILE%\.codex` 下的旧插件/配置节；卸载额外离线安装后，目标安装必须重新执行注册和配置收尾。
- Windows 当前用户 AppModel 包可通过 Windows PackageManager 枚举和卸载；全用户或 provisioned 包需要管理员权限，不在普通用户客户端权限内。

## 边界

- 只处理 Windows x64 的 ChatGPT 桌面端，最终只保留一个由 Prelay 管理的离线安装；迁移过程中允许短暂并存离线目标和 MSIX，清理完成后不允许并存。`codex` CLI 不参与安装和清理。
- 不把智能体安装器迁移到 NSIS，继续用 Inno Setup 静默安装。
- 智能体侧不加 launcher、不加自更新；安装包不做 sha256/签名校验（与现有客户端更新接口一致，可信度依赖内网部署与 TLS 终止层）。
- 不做降级、beta 通道、增量/差分下载、断点续传。
- 清理范围限定为当前用户可枚举的安装：HKCU/HKLM 卸载注册表中匹配的离线安装（允许不同版本、不同目录）、当前用户 AppModel `OpenAI.Codex_*` 包，以及固定默认目录作为兜底候选。不扫描全盘查找没有注册信息的任意副本。
- 需要 UAC 的 HKLM/Program Files 离线安装、全用户或 provisioned MSIX 包不强行删除；权限不足时停止该清理项并报告失败，不使用管理员提权或直接删除目录绕过。
- 额外离线安装必须由自身安装目录内经过校验的 Inno 卸载器卸载；MSIX 必须通过 Windows PackageManager/Remove-AppxPackage 卸载，不直接删除目录或 `WindowsApps` 文件。
- 卸载额外离线安装可能修改共享 `.codex` 配置和目录；目标安装必须在额外离线卸载之后执行一次 `/REGISTERONLY` 重注册，恢复到目标安装对应的卸载注册表、快捷方式和 `.codex` 配置状态。
- 两阶段准备与切换沿用已实现流程；单实例清理只在目标安装已验证或目标离线安装有效时执行，不能先卸载唯一可用的 ChatGPT 再尝试安装。
- 版本号改为 `X.Y.Z` 后，关于页不再显示从版本号解码出的编译时间（去掉关于页构建时间 patch）。
- 已有旧式 `26.1212.2500.0+k1225` 离线安装的机器会在首次检查时被当作旧版升级一次，之后进入新规则。
- 更新期间不在 ChatGPT 运行时写入 `{app}`：下载与 `/STAGE` 只写客户端缓存；只有安装目录内没有任何进程时才执行目录重命名切换和 `/REGISTERONLY`。
- 不自动结束或关闭 ChatGPT、`node_repl.exe` 等进程；`CloseApplications=no` 保持，不使用 force 关闭。若 ChatGPT 长期常驻且用户从不退出，只完成下载与 staging 并等待，不自动切换。
- 切换要求 staging 与 `{app}` 在同一卷；不满足时等安装目录无进程后退回默认全量安装。`/STAGE`、`/REGISTERONLY`、脚本化 `DestDir` 及 `Check` 条件已有最小 Inno 7 探针验证，清理流程沿用这些已验证语义。

## 目标与非目标

目标：

- 客户端启动（身份就绪后）自动完成「未安装 → 安装」「旧版本 → 升级」，全程无安装界面、无需用户操作。
- 已有离线安装时，下载与解压准备可在 ChatGPT 运行期间后台完成；安装目录解除占用后在秒级完成切换与注册。
- 检测到多个离线安装或当前用户 MSIX 时，最终收敛为一个目标离线安装；MSIX 和其它目录的离线安装都被清理，不留下并行安装形态。
- 版本比较、下载与安装成功的判据唯一；任何失败都不破坏已有安装。
- 服务端不新增通用多产品框架，只多这一个智能体的更新入口。

非目标：

- 不新增页面或必须点击的操作按钮；只在现有智能体页展示状态，不新增常驻状态。
- 不改 `prelay-client` 自身更新通道与 DTO；不改 `/api/updates/agent` 接口与服务端更新目录布局。
- 不记录智能体安装历史，不写数据库。
- 不自动关闭或结束 ChatGPT 等进程。
- 不保留 MSIX 与离线安装并存，不保留多个离线安装并存；不通过全盘扫描发现没有注册信息的任意副本，也不在普通用户流程中处理需要 UAC 的全用户/provisioned 包。

## 事实与约束

- 权限：`PrivilegesRequired=lowest` 安装到 `%LOCALAPPDATA%\Programs\ChatGPT`，`prelay-client` 以同一用户运行安装器，不需要 UAC。
- 目标升级：目标离线安装默认用同一 `AppId` 覆盖安装，`[InstallDelete]` 先删除 `{app}` 顶层条目再重新拷贝；目标不先走独立卸载。其它离线安装不走覆盖安装，必须使用各自卸载器清理。
- Inno 静默安装默认 `CloseApplications=yes`，静默模式下会自动关闭并重启占用文件的程序；必须显式关掉，避免静默升级关掉正在使用的 ChatGPT。
- 安装包约 510 MB、解出约 776 MB；下载必须流式写盘且放在后台任务里，不阻塞窗口。
- 管理 API 需要设备凭据：只有已保存服务地址且已注册身份时才可请求（`authenticated_api`）；唤醒方式与 `extensions/checks.rs` 一致。
- 卸载注册表里的 `DisplayVersion` 就是 `AppVersion`；当前已统一为三段 `X.Y.Z`，也是 prelay-client 检测到的桌面端版本。
- `Build.ps1` 现在把 `$version` 写四处：`app.asar` 根 `package.json`、`owl-app.ini` 的 `AppVersion`、Inno `AppVersion`、输出文件名；必须一起改。
- `AgentStatus.version` 在同时装有 CLI 时是 CLI 版本，不能拿来跟智能体包版本比较。
- 当前更新任务只在启动和服务地址变化时发起新一轮；进入等待后由周期/聚焦唤醒继续，不在后台定时重查服务端。
- 客户端缓存位于 `%LOCALAPPDATA%\ink.zoran.prelay\agent-update\<relay hash>\windows\x64\<version>\`；staging 建在该版本缓存目录下，`.stage-ready` 标记与 staging 同级并记录目标版本，切换备份建在 `{app}` 同父目录。
- staging 与 `{app}` 必须同卷（`{autopf}` 与 `%LOCALAPPDATA%` 一般在同一用户卷）；不同卷时不能快速切换，等无进程后退回默认全量安装。
- 当前发现层只保留一个离线安装和 MSIX 版本/存在性，无法直接支持“清理所有其它安装”；需要改为完整清单并保留卸载键、安装目录、卸载器和 MSIX `PackageFullName`。
- 额外离线卸载器会调用 Inno 的 `.codex` 清理逻辑，可能移除共享插件/市场配置；因此目标安装的注册和配置收尾必须排在额外离线卸载之后，或由目标安装包重新执行 `/REGISTERONLY`。

## 方案与取舍

### 职责与链路

`prelay-client` 是唯一的安装调度者，Prelay 服务端只读下发；解压、文件写入和注册副作用仍由 Inno 安装包完成。

```text
prelay-client 启动 / 设置变化 / 等待周期
  -> 枚举全部离线安装与当前用户 MSIX
  -> 选择目标离线安装（最高有效版本；同版本优先默认目录）
  -> GET /api/updates/agent?platform=windows&architecture=x64
  -> 首次安装：下载 -> 默认静默安装
  -> 已有目标离线安装且版本较低：下载 -> 后台 /STAGE 解压 -> 等待目录无进程
  -> 备份旧目录 -> staging 切换为 {app} -> /REGISTERONLY 注册
  -> 目标安装已验证后：等待其它安装无进程 -> 卸载其它离线安装
  -> /REGISTERONLY 重注册目标 -> 卸载当前用户 MSIX
  -> 复检只剩目标离线安装 -> 提交清理、推送状态
```

客户端在 `setup` 阶段启动一个后台协调任务：启动后立即检查一次，并监听 `relay_settings_revision`，服务地址保存或连接成功后补查；未配置服务或未注册身份时跳过。同一时刻只允许一轮检查/准备/安装/清理。

### 两阶段准备与快速切换

- 安装器模式（同一个 exe，默认行为不变；`IsStageMode` / `IsRegisterOnly` 由 `[Code]` 直接读取 `{param:...}` 判定，不依赖初始化顺序）：
  - `/STAGE=<stagingDir>`：只把负载写入 staging。`[Files]` 的 `DestDir` 使用 `{code:GetPayloadDestDir}`，stage 模式返回 `{param:STAGE}`（默认返回 `{app}`）；`[InstallDelete]` 加 `Check: not IsStageMode and not IsRegisterOnly`（不触碰真实 `{app}`）；`Uninstallable=not IsStageMode`、`CreateUninstallRegKey=not IsStageMode`；`[Icons]` 加 `Check: not IsStageMode`；`[Code]` 跳过 `.codex` 清理与 `ConfigureCodexDesktop`；`PrepareToInstall` 返回空，不检查占用。
  - `/REGISTERONLY=1`：只做注册收尾。`[Files]` 加 `Check: not IsRegisterOnly` 跳过复制；`[InstallDelete]` 同样跳过；照常生成卸载器、写卸载注册表、创建快捷方式、执行 `.codex` 清理与 `ConfigureCodexDesktop`；`PrepareToInstall` 保持占用检查。
  - 新增 `[UninstallDelete]`，条目名称和 Type 与 `[InstallDelete]` 的顶层清单一致（目录 + 文件 + `{app}\tools`，不带安装模式 `Check`），使 register-only 跳过 `[Files]` 后卸载器仍能清理完整安装目录。
- 客户端协调器：
  - 下载与 staging 不因占用而停止；复用既有 `ensure_installer` 缓存和独立 staging 目录，staging 成功后写入带目标版本的 `.stage-ready` 标记。
  - 启动时若 `.stage-ready` 记录的版本匹配当前目标且 staging 目录存在，直接进入切换检查，不重复下载与 `/STAGE`；版本不匹配或目录缺失则清理重建。
  - 等待时按 15–30 秒周期、窗口恢复焦点、系统唤醒和设置变化检查占用；占用解除后获取 `extension_activity.exclusive`，复检版本与占用再切换。
  - 切换完成后复检注册表版本；若本机版本已不低于目标则清理 staging；若服务端出现更高版本则丢弃旧 staging 重新准备。
- 切换事务（仅在 staging 就绪且无占用时执行）：
  1. 将当前卸载注册表项关键值（安装目录、DisplayName、DisplayVersion、UninstallString 等）、备份路径、staging 路径和目标版本持久化为切换日志，再进入目录变更。
  2. 将 `{app}` 重命名为同父目录下的备份目录；改名失败时复查进程，有占用则回到等待，否则发布 `failed`；改名后同时按原 `{app}` 路径与备份目录路径复查进程，发现占用则恢复备份并回到等待。
  3. 将 staging 根目录重命名为 `{app}`；失败时恢复备份并发布 `failed`。
  4. 运行同一安装包 `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /REGISTERONLY=1`，复检退出码与 `DisplayVersion == 目标版本`。
  5. 成功后异步删除备份、`.stage-ready` 标记和旧版本缓存；备份删除失败留待下次启动清理，不影响已完成的更新。
  - 任一步失败：若新目录已落到 `{app}`，先将其移出或删除，再把备份改回 `{app}` 并恢复卸载注册表快照，清理损坏的 staging，保留安装包缓存供重试；不删除旧安装。恢复失败时保留备份并发布 `failed`，不继续自动重试覆盖。
  - 启动恢复：协调器启动时先检查未完成的切换日志；备份尚在且版本未达到目标时恢复旧目录与注册表快照，已提交时清理备份，两者都不是时只删除日志，完成后才进入正常检测。日志先写临时文件再原子改名，恢复只依据日志、注册表与目录状态，不依赖内存状态。

### 单实例清理与 MSIX 迁移

- **发现清单**：
  - 枚举 HKCU/HKLM 卸载注册表中 `DisplayName` 以 `ChatGPT` 开头且 `Publisher=OpenAI` 的全部条目，保留注册表键、版本、`InstallLocation`、卸载器和可用性；不再只取版本最高的一个。
  - 枚举当前用户 AppModel 家族 `OpenAI.Codex_*` 的完整 `PackageFullName` 和版本，不只记录版本或存在性。
  - 把固定默认目录 `%LOCALAPPDATA%\Programs\ChatGPT` 作为无注册表时的兜底候选；不扫描全盘查找没有注册信息的任意目录。
  - 离线安装目录必须同时包含 `app\ChatGPT.exe` 和该目录内的 Inno 卸载器。目录不存在的 ARP 项视为残留，只清理注册表项；目录存在但形态不符时不执行卸载器、不删除任何文件，停止该项清理并报告失败。
- **目标选择**：
  - 先校验有效离线安装，按解析后的版本降序选择目标；旧式不可解析版本低于三段版本。
  - 版本相同优先固定默认目录；仍相同则按规范化路径稳定排序。目标选择必须确定性，避免重复运行在多个目录间来回切换。
  - 没有有效离线安装、只有 MSIX 时，默认目标目录为 `%LOCALAPPDATA%\Programs\ChatGPT`。
- **清理顺序**：
  1. 先让目标离线安装可用：无桌面端或只有 MSIX 时先下载并完整安装目标离线包；已有目标版本较低时走两阶段/全量升级；目标已是最新时保持目标不动。只有 MSIX 时，在目标离线包安装成功前不卸载 MSIX，安装失败则保留 MSIX。
  2. 目标离线安装已存在或已完成切换且版本验证通过后，进入清理阶段。清理前不可先卸载唯一可用的 ChatGPT。
  3. 等待目标、所有待卸载离线安装和当前用户 MSIX 对应位置没有运行进程；有占用时发布 `deferred` 等待，不终止进程。
  4. 额外离线安装逐个使用自身安装目录内经过校验的 Inno 卸载器静默卸载（`/VERYSILENT /SUPPRESSMSGBOXES /NORESTART`），不直接删除目录，不执行未校验的任意 `UninstallString`。每成功一项后再推进下一项。
  5. 只要执行过额外离线卸载，就使用目标安装包重新运行 `/REGISTERONLY=1 /DIR=<target>`。原因：额外离线卸载器可能清理共享 `.codex` 插件/市场配置、快捷方式，或删除共用 `AppId` 的卸载注册表键；重注册把目标目录、卸载器、ARP、快捷方式和 `.codex` 配置恢复到目标安装。
  6. 通过 Windows PackageManager 卸载当前用户所有 `OpenAI.Codex_*` 包，不操作 `WindowsApps` 文件；失败项保留并在下次启动重试。
  7. 重新扫描全部来源，确认只剩一个有效的目标离线安装且没有当前用户 `OpenAI.Codex_*` 包；有剩余时不能发布成功，保留待清理清单并发布 `failed`。
- **清理日志与崩溃恢复**：
  - 在 app cache 下写入独立的原子清理日志（与 `switch.json` 同级），记录目标目录/版本/安装包路径、剩余额外离线安装项、剩余 MSIX `PackageFullName`、是否已完成目标重注册及当前阶段。
  - 启动时和切换日志恢复一样，先恢复清理日志，再执行正常检测或 Prelay 客户端自更新。目标目录仍有效时继续未完成的卸载、目标重注册和 MSIX 清理；目标目录无效时停止继续卸载，保留日志并报告失败，避免在没有目标安装时继续破坏系统。
  - 已删除的卸载项在重启后重新扫描时自然消失；重注册目标、删除 MSIX 包和清理日志均可幂等重试。
- **仅清理、不升级的场景**：
  - 目标离线安装已经是最新但存在额外安装时，也执行上述清理。额外离线卸载需要目标版本安装包用于清理后的重注册：优先复用目标安装包缓存；缓存不存在时从服务端取得同版本安装包；服务端无包且本地无安装包时，不执行会清理共享 `.codex` 的额外离线卸载，保留待清理状态并下次重试。
  - MSIX 卸载不会调用 `.codex` 清理逻辑，目标离线安装有效时可以单独完成。
- **失败与回退**：
  - 目标安装或升级失败时，沿用原安装回滚流程，不进入卸载其它安装的阶段。
  - 目标验证成功后，额外离线卸载失败时仍尝试重注册目标，确保目标可用；保留剩余清理项和日志，发布 `failed`，下次继续。
  - MSIX 卸载失败不影响已安装的目标离线版本；保留失败包名，下次重试。

### 决策规则

- **桌面端存在性**：离线安装（卸载注册表 `DisplayName` 以 `ChatGPT` 开头、`Publisher=OpenAI`）或 AppModel `OpenAI.Codex_` 包族任一存在，即认为已有桌面端。
- **目标对象**：从所有通过目录形态校验的离线安装中选择一个目标，版本降序、同版本优先默认目录；其它离线安装全部属于待清理对象。没有有效离线安装时，默认目标目录为 `%LOCALAPPDATA%\Programs\ChatGPT`。
- 没有桌面端 → 安装服务端最新包。
- 只有 MSIX、没有离线安装：服务端有包时先安装目标离线包，复核成功后再卸载当前用户全部 `OpenAI.Codex_*` MSIX 包；服务端无包时不执行卸载，保留 MSIX。
- 有离线安装：目标版本按三段数值 `X.Y.Z` 比较，服务端版本更大才升级；相等或更小不升级。只要存在额外离线安装或 MSIX，仍执行单实例清理；清理不改变目标版本。
- 离线版本无法解析为三段 `X.Y.Z`（如旧 `26.1212.2500.0+k1225`）→ 视为旧版，安装最新包一次。
- 只装了 `codex` CLI 不算桌面端，仍会安装桌面端。
- 请求得到 `agent_update_unavailable`（404）→ 视为无可用包：仅 MSIX 时不做迁移；已有有效离线目标时仍可清理 MSIX，额外离线安装的清理需要已有目标安装包，否则保留待清理。其他错误只记录，下次启动或设置变化时重试。
- 任一目标、额外离线安装或 MSIX 安装位置下存在任意运行进程（包括 `ChatGPT.exe`、`codex.exe`、`node_repl.exe` 等）→ 不执行切换、卸载、终止或关闭任何进程；下载和 `/STAGE` 仍可继续，进入等待并按周期/聚焦重试。检测按进程可执行文件最终路径是否位于对应安装目录或包安装位置下判断，不按进程名判断。
- staging 与安装目录不同卷，或 `/STAGE` 不可用 → 等安装目录无进程后退回默认全量安装；占用期间不启动全量安装。
- 额外离线目录不存在时只清理其卸载注册表项；目录存在但不符合 ChatGPT 安装形态时，不执行卸载器、不删除文件，发布失败并要求人工处理。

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

- 更新与清理模块位于 `src-tauri/src/domains/update/agent/`：`mod.rs`（状态与命令）、`remote.rs`（请求）、`store.rs`（下载缓存）、`install.rs`（安装器、卸载器启动、进程检测）、`runner.rs`（调度与决策）、`switch.rs`（切换事务），新增清理清单/卸载器编排和清理日志管理。
- `adapters/server/client/request.rs` 保持流式下载到文件；下载写 `.tmp` 再原子改名，同版本已缓存则复用。
- `domains/agents/discovery.rs` 从“只返回一个离线安装和 MSIX 版本”扩展为：返回全部匹配的离线安装项（注册表键、版本、安装目录、卸载器、目录形态校验结果）和当前用户 AppModel `OpenAI.Codex_*` 包的 `PackageFullName`/版本；保留 `AgentStatus` 现有字段与 CLI 优先语义。
- 安装器调用：统一用 `Command::new(installer)` 等待退出；首次安装/无法 staging 时用默认 `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-`，升级准备追加 `/STAGE=<stagingDir>`，收尾追加 `/REGISTERONLY=1 /DIR=<install_dir>`。退出码非 0 或复检版本不等于目标版本视为失败。`[Run]` 的 `skipifsilent` 保证静默安装不自动启动 ChatGPT。
- 额外卸载调用：
  - 离线安装只使用安装目录内校验通过的 Inno 卸载器，参数 `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART`；不解析执行任意 `UninstallString`，不直接删除目录。
  - 当前用户 MSIX 使用 Windows PackageManager 列举和异步卸载完整包名；不操作 `WindowsApps`，不尝试需要提升权限的全用户/provisioned 操作。
  - 卸载每个对象前检查其可执行文件路径对应的进程；有占用时等待，不终止进程。卸载失败保留该对象供下次重试，不继续删除目标。
- 升级与清理：优先使用 `/STAGE` 准备 staging，等待占用解除后切换目录并调用 `/REGISTERONLY`；目标验证成功后按“额外离线卸载 -> 目标 `/REGISTERONLY` 重注册 -> 当前用户 MSIX 卸载 -> 最终复扫”的顺序清理。下载和准备阶段不占用 `extension_activity`，切换、卸载和重注册阶段持有活动闸门。不同卷或 `/STAGE` 失败时退回目标目录的全量安装，同样等到无进程后才启动。
- 清理日志：在 app cache 的 `agent-update/cleanup.json` 原子保存目标路径/版本、目标安装包、剩余额外离线安装、剩余 MSIX 包名和阶段；启动时先于客户端自更新恢复，按日志续跑并重新扫描校验，成功后删除。
- 并发：同一时刻只允许一轮检查/准备/安装/清理；`client_update_install` 期间不启动下载/stage/切换/卸载；活跃安装、清理和重注册期间延后客户端自更新，等待占用解除的静默期不阻塞客户端自更新（重启后从 staging、切换日志和清理日志恢复）。
- 状态：Tauri command `agent_install_status` 与事件 `agent-install:status`，对外仍使用 `checking / downloading / installing / deferred / failed(错误码) / installed`：下载用 `downloading`，staging、切换、卸载和重注册用 `installing`，等待目标或待清理对象占用解除用 `deferred`；内部清理阶段不新增 DTO 字段。`智能体` 页在空态或版本旁展示，安装成功后刷新 `agents_status`。不新增弹窗与操作按钮。

### 安装包（`Build.ps1`）

- 保留 Inno Setup。`[Setup]` 增加 `CloseApplications=no`（静默安装不关闭正在使用的 ChatGPT），以及已确认的固定路径设置 `DisableDirPage=yes`、`UsePreviousAppDir=no`。
- 保持 `AppId`、`AppName`、`AppPublisher`、`[Run]` 的 `skipifsilent` 和默认模式下的 `[Code]` 安装/卸载清理不变；`[Code]` 在 stage 模式跳过 `.codex` 清理与配置，并新增模式判定与辅助函数；`AppVersion` 改为我们的 `X.Y.Z`。
- 新增 `version.json`（与 `Build.ps1` 同目录）：`{ "base": "26.1212.2500.0", "version": "26.1.0" }`。
  - `base` 与选中的 MSIX 基版一致时直接使用 `version`；发修订就改 `Z`（或 `-Version` 指定）。
  - 基版变化时自动计算：同 `X` → `Y+1`、`Z=0`；`X` 变了 → `X=新基版第一段`、`Y=1`、`Z=0`；写回 `version.json`。
- `$version` 不再拼 `$baseVersion + '+k' + MMdd`：`app.asar` 根 `package.json`、`owl-app.ini` 的 `AppVersion`、Inno `AppVersion`、输出文件名统一使用 `version.json` 的 `X.Y.Z`。
- 删除关于页构建时间 patch（`Update-AboutDialogBuildStamp`，`Build.ps1:765-779` 及其调用）；版本号不再编码日期。
- 发布：把 `prelay-agent/Releases/OpenAI.Codex_26.1.0_x64.exe` 放进服务端 `<UPDATES_DIR>/agent/windows/x64/26.1.0/`。文件名不再含 `+`。
- 同一安装包增加 `/STAGE` 与 `/REGISTERONLY` 模式，默认（无参数）安装路径、`AppId`、`AppName`、`AppPublisher`、`[Run]` 的 `skipifsilent` 不变；新增脚本化 `DestDir`、`[InstallDelete]` / `[Icons]` 的 `Check`、`Uninstallable` / `CreateUninstallRegKey` 条件、stage 模式跳过 `[Code]` 配置，以及 `[UninstallDelete]`。

### 被否的备选

- 复用客户端更新接口加 `product` 参数：旧服务端会忽略未知参数，把 `prelay-client` 的安装包当智能体包返回，客户端可能装错包；单独的产品子路由对旧服务端是 404，可安全跳过。
- 迁移到 NSIS：现有 Inno 脚本含约 600 行 Pascal 的配置整理与清理及 `[InstallDelete]`/`[Icons]` 等，重写成本与回归风险远大于复用 `/VERYSILENT`。
- 在智能体里做 launcher/自更新：被否，改由 `prelay-client` 作为执行者。
- 用 `get_bytes` 读整包：约 487 MB 内存峰值，否决。
- 只调整压缩算法（`lzma2/fast`、`zip`、关闭 solid）：最多降低部分解压 CPU，安装包会变大，解决不了解压/写入总量、开机窗口和托盘占用；最多作为实测手段。
- 本次做增量下载：需要改协议/服务端清单/哈希校验与回滚，范围过大；两阶段准备已不依赖增量，后续可只替换 staging 的产物来源。
- 自动强制关闭 ChatGPT（`CloseApplications=force`）：违背“不自动结束用户进程”的既有决策，可能丢失未发送内容。
- 保留 MSIX 与离线安装并存：最终状态必须只有一个目标离线安装，并存会让系统出现多个入口、多个版本且无法确定权威版本。
- 先卸载 MSIX 再安装离线包：离线安装失败时机器没有任何可用 ChatGPT；因此选择先安装并验证目标离线包，再卸载 MSIX。
- 直接删除其它目录或 `WindowsApps` 文件：绕过安装器清理日志、共享配置和系统包管理，无法保证可恢复与卸载完整性；额外安装必须使用自身卸载器，MSIX 必须走包管理 API。
- 全盘扫描未注册目录：会误删同名用户目录且成本不可控；只处理注册表、AppModel 和固定默认目录中可确认的安装。
- 目标注册后卸载额外离线安装但不重新注册目标：额外卸载器可能清理共享 `.codex` 配置和共用 AppId 的 ARP 键，目标会失去正确注册和配置。

## 影响面

- `prelay-protocol`：新增 `src/agent_update.rs`、错误码、导出与测试；更新 `prelay-server`、`prelay-client` 的 submodule 指针。
- `prelay-server`：新增 `outbound/integrations/agent_update.rs`、`inbound/api/agent_update.rs`；修改 `inbound/api/mod.rs`、`lib.rs`（`AppState`）、`bootstrap/serve.rs`、`bootstrap/test_support.rs`、`service/response/status.rs`、README。
- `prelay-client`：修改更新/智能体域（`domains/update/agent/*`、`domains/agents/discovery.rs`）、`runtime/mod.rs`（setup 恢复顺序）和前端状态展示；新增完整安装清单、目标选择、额外离线/MSIX 卸载编排、目标重注册和清理日志；不修改 `ClientUpdate*` DTO 和公开智能体状态结构。
- `prelay-agent`：已新增 `version.json`；`Build.ps1` 用 `X.Y.Z` 覆盖四处版本、删除关于页构建时间 patch，并在 `[Setup]` 增加 `CloseApplications=no`、`DisableDirPage=yes`、`UsePreviousAppDir=no`，产物输出到 `Releases/`。
- 部署：在 `<UPDATES_DIR>/agent/windows/x64/<版本>/` 放入安装包（Compose 挂载的容器 `/app/updates` 根下）；新增 `UPDATES_DIR`（`CLIENT_UPDATE_DIR` 兼容别名），无数据库表或迁移。
- 单实例清理只改 `prelay-client` 的发现、更新/清理编排与本地日志；不改 `prelay-protocol`、`prelay-server` 和发布目录结构，也不新增数据库表。`prelay-agent` 沿用现有 Inno 卸载器和 `[UninstallDelete]`，若清理需要额外卸载参数，只作为安装包兼容验证项处理。

## 对象与归属

- 智能体安装包与「最新版本」是 Prelay 服务端部署目录里的只读内容，不进数据库。
- 本机已装智能体版本和安装清单的权威来源是卸载注册表（Inno 写入）与 AppModel；`prelay-client` 只在清理事务期间用 app cache 日志保存恢复上下文，不把日志当作长期安装账本。
- 安装包、staging 根目录、`.stage-ready` 标记与切换日志属于 `prelay-client` 的 app cache，可重建；切换备份位于 `{app}` 同父目录，只用于回滚，提交或恢复后删除；服务端不感知 staging。
- 安装副作用（解压写入、卸载器/卸载注册表、快捷方式、`.codex` 配置清理）由 Inno 安装包负责；`prelay-client` 负责调度、占用检查、目录切换、回滚与等待。
- 额外离线安装的清理副作用归属于该安装自己的 Inno 卸载器，当前用户 MSIX 的清理副作用归属于 Windows PackageManager；`prelay-client` 只做目标选择、顺序控制、进程等待、结果复核和日志记录，不直接删除安装目录或系统包文件。

## 状态轴

| 条件 | 判定 | 动作 |
| --- | --- | --- |
| 未配置服务地址或未注册身份 | 不可检查 | 跳过，等 `relay_settings_revision` |
| 无桌面端（无离线安装、无 MSIX） | 需安装 | 取最新包，下载并默认静默安装到目标目录 |
| 仅 MSIX，服务端有可用包 | 需迁移 | 先下载并安装目标离线包，复核成功后再卸载当前用户 MSIX |
| 仅 MSIX，服务端无可用包 | 暂不可迁移 | 保留 MSIX，不卸载；等下次有包再迁移 |
| 有效离线目标版本 ≥ 服务端版本，且存在额外安装 | 已最新但需清理 | 保持目标不动，按清理顺序移除其它离线安装/MSIX；缺少目标安装包时延迟额外离线清理 |
| 有效离线目标版本 < 服务端版本 | 需升级 | 目标下载 → 后台 `/STAGE` → 等待空窗切换 → 清理其它安装 |
| 服务端无包（404 `agent_update_unavailable`） | 无可用包 | 不安装/升级；已有目标可清理 MSIX，额外离线清理需目标安装包 |
| 目标或任一待清理安装位置有任意进程 | 等待 | 保留 staging/清理日志，按周期或聚焦重试；不终止进程 |
| 目标 staging 就绪且目录无进程 | 可切换 | 执行切换事务，进入 `installing` |
| staging 不可用（不同卷或 `/STAGE` 失败） | 退回全量 | 等目标目录无进程后默认静默安装；占用时继续等待 |
| 目标安装成功，存在额外离线安装或 MSIX | 清理中 | 额外离线卸载 → 目标 `/REGISTERONLY` 重注册 → MSIX 卸载 → 复扫 |
| 存在未完成的切换日志 | 恢复中 | 启动时按日志恢复旧目录与注册表快照，或清理已提交备份 |
| 存在未完成的清理日志 | 恢复中 | 启动时先于客户端自更新续跑；目标无效时停止继续卸载并报告失败 |
| 下载、stage、切换、卸载、重注册或注册失败 | 失败 | 目标失败则回滚；清理失败保留目标，发布 `failed`，后续重试 |

客户端对外仍只暴露现有相位：`idle / checking / downloading / installing / deferred / failed / installed`；内部准备阶段不新增 DTO 字段。

## 操作归属

- 启动检查与决策：`prelay-client` 后台任务，不阻塞窗口。
- 版本比较：三段数值 `X.Y.Z`（`parse_version` 规则）。
- 发现、目标选择、清理编排、下载、缓存、staging 调度、占用轮询、目录切换、回滚、复检与清理日志：`prelay-client`。
- 解压写入（`/STAGE`）与目标安装的卸载器、注册表、快捷方式、`.codex` 配置（默认模式或 `/REGISTERONLY`）：目标版本 Inno 安装包。
- 额外离线安装的卸载器、注册表和目录清理：对应离线安装自身的 Inno 卸载器；当前用户 MSIX 的卸载：Windows PackageManager。
- 发布新版本：发布者把 `Build.ps1` 产物放进服务端目录。
- 用户：下载与准备不需要退出 ChatGPT；切换、额外卸载和 MSIX 迁移只发生在相关安装位置没有任何进程时（退出托盘或重启后），不自动关闭任何进程。

## 不变量

- 检测依赖的卸载信息不变：`DisplayName` 以 `ChatGPT` 开头、`Publisher=OpenAI`、`DisplayVersion=$version`。
- `ClientUpdate*` DTO 不变；`/api/client-update` 与 `/api/client-update/download` 保留为兼容别名。
- 不主动终止或关闭任何进程，`CloseApplications=no`；安装目录下存在任意进程时不执行目录切换或 `/REGISTERONLY`。
- `/STAGE` 不执行 `[InstallDelete]`、不写 `{app}`、不生成卸载器/ARP/快捷方式、不修改 `.codex` 配置；默认（无参数）安装包行为不变，旧客户端可直接使用新安装包。
- 卸载器必须能清理完整安装目录：`[UninstallDelete]` 覆盖 `[Files]` 的顶层内容，register-only 生成的卸载器不依赖 `[Files]` 卸载日志。
- 成功清理后，当前用户最多保留一个有效的目标离线安装，且不存在其它可枚举离线 ChatGPT 安装或当前用户 `OpenAI.Codex_*` MSIX 包；仅 MSIX 且无可用包时是明确的例外，不执行破坏性清理。
- 目标安装必须先验证成功再移除其它安装；额外离线卸载不得以直接删除目录替代自身卸载器，MSIX 不得以删除 `WindowsApps` 替代 PackageManager。
- 任何额外离线卸载执行后，目标必须重新执行 `/REGISTERONLY`，保证目标的 ARP、快捷方式和 `.codex` 配置不会被额外卸载器清理掉。
- 清理日志必须原子写入并在启动时先于客户端自更新恢复；目标目录无效时停止继续卸载，不能在不安全状态下扩大破坏。
- 切换事务在提交前保留备份；任一步失败必须恢复旧安装目录和卸载注册表快照。
- 只升不降；版本相等不重装；只有能解析为 `X.Y.Z` 的离线版本参与大小比较，旧式非 `X.Y.Z` 版本升级一次后进入新规则。
- 版本号唯一来自 `version.json`，`X/Y/Z` 含义固定（基版大版本 / 基版序号 / 修订号）。
- 管理 API 仍需设备凭据，不新增匿名下载路由。
- 服务端只读扫描目录，重启后状态自动重建。

## 验证方式

- `prelay-protocol`：DTO 序列化；错误码注册表；`cargo fmt --all`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo test`。
- `prelay-server`：`AgentUpdateStore` 选最高版本、忽略非法目录、多文件返回无包；路由 200、404 `agent_update_unavailable`、缺凭据 401；下载头；同一套 cargo 检查与 `TEST_POSTGRES_URL` 测试。
- `prelay-client`：决策用例（无桌面端→安装、仅 MSIX 有包→先安装再迁移、仅 MSIX 无包→保留、多离线安装→选目标并清理其它、新式旧版→升级、等/新→跳过、旧式 `26.1212.2500.0+k1225`→升级一次、404→不清空唯一安装、占用时仍下载并 stage、staging 就绪后进入 `deferred`、重启识别 `.stage-ready` 和 `cleanup.json` 直接恢复）；静默参数；缓存复用与临时文件；状态迁移；`cargo fmt`/`clippy`/`test` 与前端 `bun test`/`typecheck`/`lint`。
- 发现与目标选择测试：全量返回 HKCU/HKLM 离线项、AppModel 包完整名称、固定默认目录兜底；最高有效版本优先、同版本默认目录优先；目录缺失只清 ARP、目录形态不符不执行卸载器；不把 CLI 或无关目录纳入清理。
- 卸载与清理测试：离线卸载器必须位于对应安装目录且参数固定；MSIX 只使用完整包名的 PackageManager 卸载；目标先验证后清理；额外离线卸载后必须调用目标 `/REGISTERONLY` 重注册；目标、额外离线或 MSIX 任一位置有进程时进入 `deferred` 且不终止进程；卸载器失败、MSIX 卸载失败、清理中崩溃重启、目标目录失效、ARP 中途丢失均能保持或恢复目标并保留清理日志。
- 人工验收（测试用户）：分别验证仅 MSIX、MSIX 与离线并存、两个不同目录的离线安装、不同版本并存、某个安装目录被占用、额外卸载器失败、MSIX 卸载失败、清理中断后重启，以及不满足权限的 HKLM/provisioned 项；最终通过重新扫描只有目标离线安装，目标版本、ARP、快捷方式和 `.codex` 配置正确。
- 安装包：`version.json` 规则（同基版、同 X 换基版、换 X）与四处版本一致；产物名为 `OpenAI.Codex_<X.Y.Z>_x64.exe`；在测试机执行 `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP-`，确认无界面、退出码 0、卸载项 `DisplayVersion` 为 `X.Y.Z`、`ChatGPT.exe` 未自动启动；默认全量安装在 ChatGPT 运行中时失败且该进程未被关闭。
- 联调（人工）：服务端放入 `<UPDATES_DIR>/agent/windows/x64/26.1.0/OpenAI.Codex_26.1.0_x64.exe`；干净机器首次启动 `prelay-client` → 自动安装；再次启动不重复安装；放入 `26.1.1` → 自动升级；删除目录 → 404 无动作。
- 两阶段更新探针（临时目录）：预置旧 `{app}` 文件后执行 `/STAGE`，确认只写 staging、真实 `{app}` 未被 `[InstallDelete]` 删除、注册表保持不变；`/REGISTERONLY` 跳过负载复制但能生成 `unins000.*`、更新 ARP 并执行配置，卸载后安装目录清空；验证 `{code:...}` `DestDir`、`[InstallDelete]`/`[Icons]` 的 `Check` 及 `Uninstallable`/`CreateUninstallRegKey` 在 Inno 7 中的实际行为。
- 切换与失败注入：用临时安装目录和 dummy 进程模拟占用，确认 stage 完成后进程退出触发切换；模拟 rename 失败、staging 已改名到 `{app}` 后 `/REGISTERONLY` 失败、进程中途启动、切换中途崩溃后重启，确认按日志恢复备份目录与注册表快照且旧版本仍可用；验证重启后 staging 持久化与版本变化后的旧 staging 清理。
- 真实机器计时：ChatGPT 运行中完成下载与 staging；退出 ChatGPT 或开机后测切换与注册耗时（目标秒级）；确认 `.codex` 配置与现有用户数据不受影响。
- 端到端清理计时与一致性：记录额外离线卸载、目标重注册和 MSIX 卸载耗时；确认卸载失败不会把目标卸载或删掉，清理日志和下一次启动重试可复现。

## 回退

- 服务端：删除 `<UPDATES_DIR>/agent` 目录即让客户端得到 404、不动作；移除新路由与 Store 无数据迁移。
- 客户端：移除 setup 中的启动调用即停用自动安装；已有安装不受影响。
- 安装包：保留上一版本 exe，需要降级时手工运行旧安装包（客户端不做降级）。
- app cache 下的下载文件可安全删除，不涉及用户数据。
- 两阶段流程停用：客户端退回默认全量安装路径；`/STAGE`、`/REGISTERONLY` 是附加参数，不改变无参数安装行为。
- 切换失败：用备份目录和注册表快照恢复旧安装；staging 与标记可直接清理，不影响已安装版本。
- 单实例清理停用：客户端保留目标安装、更新和两阶段切换，只停止额外离线/MSIX 清理；剩余额外安装保留，不尝试反向恢复已经由卸载器删除的对象。
- 清理日志可放弃：确认目标离线安装有效后，清理 `agent-update/cleanup.json` 即停止续跑剩余清理；目标安装不受影响。只有通过卸载器/PackageManager 实际删除的对象不可回滚，因此不能提供“先删再装”的回退路径。
