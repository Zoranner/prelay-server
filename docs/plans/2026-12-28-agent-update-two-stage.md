# 智能体更新两阶段切换实施计划

## 结论

按“安装包探针 → 安装包双模式 → 客户端主链路 → 联调验收”推进。先用最小 Inno 7 探针验证脚本语义，再给 `prelay-agent/Build.ps1` 增加 `/STAGE` 与 `/REGISTERONLY=1`，随后在 `prelay-client` 实现后台下载、staging、空窗等待、切换事务、崩溃恢复和客户端自更新并发衔接，最后在 Windows 测试机联调验收。只改 `prelay-agent` 与 `prelay-client` 的代码和测试；不改 `prelay-protocol`、`prelay-server` 运行时、更新接口与目录布局。

客户端必须设置“首个支持两阶段模式的智能体版本”门槛（建议 `26.4.7`，需确认）：旧安装包会忽略未知的 `/STAGE=...` 参数并执行默认全量安装，不能把 `/STAGE` 传给低于门槛的包；此时等待安装目录无进程后走默认全量安装。

## 依据

- 已确认设计：`prelay-server/docs/specs/2026-12-25-agent-auto-install-design.md`（两阶段准备与快速切换、决策规则、状态轴、验证方式）。
- `prelay-agent/Build.ps1` 使用 Inno Setup 7；当前由解包负载顶层条目生成 `[InstallDelete]`，`PrepareToInstall` 检查安装目录占用，`CurStepChanged` 执行 `.codex` 清理与配置；尚无 `[UninstallDelete]`，也没有 `/STAGE` 或 `/REGISTERONLY` 模式。当前版本 `26.4.6`，安装包约 510 MB、基版 MSIX 约 776 MB。
- `prelay-client/src-tauri/src/app/agent_update/runner.rs` 只在首次启动和 `relay_settings_revision` 变化时运行一轮；命中 `Deferred` 时在 `ensure_installer` 前返回，下载、准备和重试都不发生。`install.rs` 只支持默认全量静默安装；`store.rs` 已按 relay hash、平台、架构和版本缓存安装包。
- `prelay-client/src-tauri/src/agents/discovery.rs` 已从 HKCU/HKLM 卸载注册表读取离线安装版本和 `InstallLocation`，但没有保留命中的注册表键位置，也没有在 `InstallLocation` 缺失时回退到安装器固定目录。切换回滚需要读取并恢复该卸载键的值。
- `prelay-client` 已有 `extension_activity` 进程级租约（客户端自更新用 `try_exclusive`，启动安装器后立即退出自身）、`relay_settings_revision` 广播和窗口事件入口；当前没有智能体安装更新与客户端自更新之间的协调。
- Inno 7 官方帮助确认：所有带参数的段条目支持 `Check`；`Uninstallable`、`CreateUninstallRegKey` 支持脚本布尔表达式；`{param:...|...}` 支持默认值；`DisableDirPage=yes` 自 Inno 4.1 起仍应用 `/DIR`。为让 `{app}` 始终指向真实安装目录，`/STAGE` 采用脚本化 `DestDir` 而不是 `/DIR`。
- 现有测试风格是以 `agent_update/*_tests.rs` 为主的 Rust 模块测试；Windows 专属测试已用 `tempfile` 和进程路径检查，跨平台纯逻辑可以直接测试。
- 当前工作树有需要保护的既有改动：`prelay-client` 的团队记忆相关文件、`prelay-protocol` 的未提交改动，以及 `prelay-server` 中未提交的上述 spec；不得混入或覆盖。

## 边界

- 本次只修改 `prelay-agent` 与 `prelay-client` 的生产代码、测试和必要文档；不修改 `prelay-protocol`、`prelay-server` 运行时、管理 API、`/api/updates/agent` 契约或更新目录结构。
- 不自动终止或关闭 ChatGPT、Codex、`node_repl.exe` 等进程；不使用 `CloseApplications=force`。
- 不做增量/差分下载、断点续传、降级或 beta 通道；不调整压缩算法。
- 不改变 `ClientUpdate*` DTO、`AgentInstallStatus` 字段和既有相位集合；不新增页面、按钮或常驻状态。
- 不在本计划内提交、推送、打标签、发布或覆盖 `prelay-agent/Releases` 中已有安装包；新版本构建、上传和客户端发布需另行授权。
- 开发机验证只使用临时目录和最小探针；不执行会修改真实 ChatGPT 安装目录的正式安装器，真机升级/回滚/卸载在测试机或测试用户配置下验收。
- 首个双阶段智能体版本号尚未最终确认（建议 `26.4.7`），客户端门槛常量必须与该发布版本一致。

## 目标与非目标

目标：

- 已有离线安装升级时，ChatGPT 运行期间可完成后台下载与 `/STAGE` 准备，不触碰真实 `{app}`；安装目录无进程后秒级完成目录切换与 `/REGISTERONLY` 注册收尾。
- 切换失败或中途崩溃可回滚/恢复旧安装与卸载注册表，不破坏现有使用；启动时能复用已就绪 staging 或清理损坏 staging。
- 默认无参数安装行为保持不变，旧客户端可直接使用新安装包；新客户端遇到低于双阶段门槛的旧包时，等安装目录无进程后走默认全量安装，绝不误传 `/STAGE`。
- 活跃智能体安装期间不被客户端自更新打断；等待 ChatGPT 退出的静默期不阻塞客户端自更新。
- 对外仍只使用现有安装相位，等待占用只发布一次 `deferred`，不形成常驻提示。

非目标：

- 不新增协议字段、服务端接口、前端状态模型或安装历史记录。
- 不重构客户端自更新通道，不修改其既有 DTO 结构。
- 不改变 `Build.ps1` 的版本号生成规则、AppId/AppName/AppPublisher 或默认安装参数。
- 不对用户现有 ChatGPT 进程做任何终止、关闭或强制重启。

## 前置条件

- `prelay-server/docs/specs/2026-12-25-agent-auto-install-design.md` 设计已确认；该文件当前未提交，实施前保持现状，不混入其它文档改动。
- 本机有可用的 Inno Setup 7（`%LOCALAPPDATA%\Programs\Inno Setup 7\ISCC.exe`）。
- `prelay-agent/Resources` 保留可用于构建验证的 MSIX；完整构建耗时较长且约 510 MB，验证时使用临时项目目录和硬链接，避免覆盖真实 `prelay-agent/Releases` 与 `version.json`。
- 确认首个支持两阶段模式的智能体版本号（建议 `26.4.7`）；客户端常量与后续新安装包版本必须一致。
- 保护既有未提交改动：`prelay-client/app/components/dashboard/frame/Shell.vue`、`bun.lock`、`package.json`、`app/components/memory/`、`app/pages/memory.vue`、`app/types/memory.ts`、`tests/memory-page.test.ts`，以及 `prelay-protocol` 的未提交文件。
- `prelay-client` 的 Rust 测试在 Windows 上运行；本功能不需要 `TEST_POSTGRES_URL` 或开发中的服务端实例。

## 实施步骤

### 最小 Inno 7 行为探针

为什么先做：`/STAGE`、`/REGISTERONLY` 和所有条件跳过都依赖 Inno 7 的运行时脚本行为。先验证编译器语义，避免把不确定行为写进正式安装脚本。

工作内容：

- 在 `%TEMP%\prelay-inno-probe-<id>` 创建独立的最小 `.iss` 和微型负载，使用唯一 AppId、`PrivilegesRequired=lowest`、`DisableDirPage=yes`、`UsePreviousAppDir=no`、`CloseApplications=no` 和临时安装目录，不使用真实 ChatGPT 的 AppId 或目录。
- 在探针脚本中验证：`IsStageMode` / `IsRegisterOnly` 直接在 `[Code]` 读取 `{param:...}`；`Uninstallable=not IsStageMode` 与 `CreateUninstallRegKey=not IsStageMode` 能按预期生效；`[Files]` 的 `DestDir: "{code:GetPayloadDestDir}"` 和 `Check`；`[InstallDelete]`、`[Icons]` 的 `Check`；新增 `[UninstallDelete]` 的卸载清理。
- 运行时分别检查：
  - 预置旧 `{app}` 文件和注册表快照后执行 `/STAGE=<staging>`，确认只写 staging，真实 `{app}` 和 ARP 未被触碰，也没有生成卸载器/快捷方式。
  - 将 staging 改名为 `{app}` 后执行 `/REGISTERONLY=1`，确认跳过 `[Files]` 与 `[InstallDelete]`，但生成 `unins000.*`、更新 ARP、创建快捷方式并执行 `[Code]` 配置。
  - 卸载后确认安装负载目录和文件被 `[UninstallDelete]` 清空。
  - 默认参数执行一次安装，确认原有行为未改变。
  - 用不带 `STAGE` 参数处理的旧式最小脚本接收 `/STAGE=<dir>`，确认旧安装器会忽略该参数并执行默认安装（作为客户端版本门槛的依据）。
- 结束时通过卸载器或注册表清理探针自建项，删除临时目录；不留下系统或仓库产物。

完成标准：

- 上述每项行为都有实际退出码、目录/文件清单和注册表前后对比证据。
- 探针结论支持正式脚本采用 `Check`、脚本化 `DestDir`、`Uninstallable`/`CreateUninstallRegKey` 表达式和 `[UninstallDelete]`。
- 任何必需行为不成立时停止，不修改 `Build.ps1`，回到设计修订。

验证与证据：

- 用 `ISCC.exe` 编译探针脚本，记录编译日志和安装/卸载退出码。
- 用 PowerShell 对比探针前后的临时目录树和唯一 AppId 的卸载注册表键。

退路：

- 探针失败不改任何产品代码，保留记录后回到设计修订。

### 为 `prelay-agent/Build.ps1` 增加双模式

为什么现在做：客户端只有在安装包确实支持 `/STAGE` 和 `/REGISTERONLY=1` 后才能真正后台准备和快速切换。

工作内容：

- 在 `[Code]` 增加直接读取 `{param:...}` 的 `IsStageMode`、`IsRegisterOnly` 和脚本化 `DestDir` 取值函数，不依赖初始化顺序。
- `[Setup]` 增加 `Uninstallable=not IsStageMode`、`CreateUninstallRegKey=not IsStageMode`；保持 `AppId`、`AppName`、`AppPublisher`、`AppVersion`、`CloseApplications=no`、`DisableDirPage=yes`、`UsePreviousAppDir=no` 等现有设置不变。
- `[Files]` 改为 `DestDir: "{code:GetPayloadDestDir}"`（stage 模式返回 staging，默认返回 `{app}`），并加 `Check: not IsRegisterOnly`。
- 生成的每条 `[InstallDelete]` 加 `Check: not IsStageMode and not IsRegisterOnly`；`[Icons]` 两条快捷方式加 `Check: not IsStageMode`。
- 新增 `[UninstallDelete]`，条目名称和 Type 与 `[InstallDelete]` 的顶层清单一致（负载顶层目录/文件加 `{app}\tools`），不带安装模式 `Check`，使 register-only 生成的卸载器能清理完整负载。
- `CurStepChanged` 在 `IsStageMode` 时跳过 `.codex` 清理和 `ConfigureCodexDesktop`；register-only 仍执行这两项。`PrepareToInstall` 在 `IsStageMode` 直接返回空，在默认和 register-only 模式保留现有占用检查。`CurUninstallStepChanged` 不变。
- 输出构建日志时保留或补充生成出的 `[InstallDelete]` / `[UninstallDelete]` 行，便于人工核对条件；不改变无参数安装路径。

完成标准：

- `Build.ps1` 生成的 Inno 脚本包含上述全部条件与分段，且无参数默认行为与原来一致。
- Inno 7 编译通过，生成脚本中的条件与最小探针已验证语义一致。
- 不覆盖真实 `prelay-agent/Releases`、不修改 `version.json`。
- 旧客户端直接使用新安装包的默认静默安装路径不受影响。

验证与证据：

- 用临时项目目录复制 `Build.ps1` 和 `version.json`，对 `Resources` 中的 MSIX 建立硬链接，执行 `Build.ps1 -ProjectDirectory <临时目录>`；核对 ISCC 退出码为 0、临时产物生成、日志中的条件行完整，然后删除临时目录。
- 对照最小探针复核 stage、register-only、默认安装和卸载清理语义。
- 运行 `git -C prelay-agent diff --check`。

退路：

- 只恢复 `Build.ps1` 的本次差异；默认无参数安装行为仍在，不影响已发布安装包。

### 实现 `prelay-client` 两阶段更新主链路

为什么现在做：安装包模式已验证，客户端可以在不改变协议和状态模型的前提下完成准备、等待、切换、恢复和并发衔接。

工作内容：

- **安装识别与注册表快照**：扩展 `agents/discovery.rs` 暴露命中的卸载注册表键位置（hive/相对路径）和可用于切换的安装目录；`InstallLocation` 缺失时回退到安装器固定目录 `%LOCALAPPDATA%\Programs\ChatGPT`。保留现有 `AgentStatus` 字段与 CLI 优先语义。为卸载键提供原始值快照与恢复能力（删除新增值、恢复旧值），测试只操作独立的临时 HKCU 键并在结束时清理。
- **staging 缓存与持久化**：扩展 `agent_update/store.rs`，管理版本缓存内的 staging 目录、带目标版本与 relay 身份的 `.stage-ready` 标记、稳定位置的切换日志文件；标记和日志采用临时文件写完再原子改名。校验 staging 目录、标记版本、安装包文件和当前 relay 是否匹配；版本不匹配或缺失时清理重建，成功后清理旧版本 staging。
- **安装器命令**：在 `agent_update/install.rs` 定义并测试三组参数：默认静默参数、追加 `/STAGE=<stagingDir>`、追加 `/REGISTERONLY=1`；检查退出码，注册后复核 `DisplayVersion == 目标版本`。不在 stage/等待阶段终止任何进程。
- **版本门槛与降级路径**：增加首个双阶段智能体版本常量（建议 `26.4.7`，需确认）。服务端版本低于门槛时不调用 `/STAGE`，等待安装目录无进程后使用默认全量安装；不同卷或 `/STAGE` 不可用/失败时也走同一降级路径。等待期间不启动默认全量安装。
- **切换事务与恢复**：新增 `agent_update/switch.rs`，实现同卷检查、切换日志（卸载注册表快照、安装目录、备份路径、staging 路径、目标版本）、事务步骤（`{app}` 改名到备份 → 按原 `{app}` 和备份路径复查进程 → staging 改名到 `{app}` → `/REGISTERONLY=1` → 复核版本 → 提交清理）以及失败回滚。启动时先按切换日志恢复：备份尚在且未达到目标版本则恢复旧目录和注册表；已提交则清理备份；无备份且未提交则删除日志。备份清理失败留到下次启动，不阻塞已完成的更新。
- **协调器与等待**：重构 `agent_update/runner.rs` 和 `mod.rs`：启动时先执行切换恢复，再检测桌面端与远程版本；有效 `.stage-ready` 且版本目标匹配时跳过下载和 `/STAGE`。升级时先下载（`downloading`），再后台 `/STAGE`（`installing`），完成后进入占用等待；等待期间不占用 `extension_activity`，20 秒周期检查，窗口恢复焦点和设置变化立即检查，系统唤醒后由该周期覆盖；只在进入等待时发布一次 `deferred`。占用解除后获取 `extension_activity.exclusive`，复检版本与占用，切换前再查询服务端版本（更高则丢弃旧 staging，查询失败不否定已准备 staging），再执行切换；成功后发布 `installed`，失败发布 `failed`。relay 设置变化时取消等待并重新按新 relay 检查。
- **并发衔接**：在 `NativeState` 增加进程内更新活动状态（仅覆盖智能体下载/stage/切换与客户端更新启动窗口，不在等待占用期间持有）。客户端自更新自动路径在智能体活跃时不启动，手动安装沿用既有 `ExtensionBusy` 结果（同步把提示文案扩展为包含智能体正在安装/更新）；智能体在客户端更新正在安装时不启动新的下载/stage/切换。不改变 `UpdateStatus`/`InstallOutcome` 序列化结构。
- **前端**：仅按上述并发提示更新 `prelay-client/app/utils/clientUpdatePrompt.ts` 及对应测试；`AgentInstallStatus` 不改字段和相位，现有智能体页展示逻辑不新增状态。

完成标准：

- ChatGPT 运行期间完成下载与 `/STAGE`，真实 `{app}` 和卸载注册表不变；等待时只推送一次 `deferred`，不重复提示。
- 无进程后按事务完成备份、切换、`/REGISTERONLY`、版本复核与清理；任一步失败可恢复旧目录与注册表；模拟崩溃后启动能按日志恢复或清理。
- 重启时有效 staging 直接复用；新远程版本会丢弃旧 staging；低于双阶段门槛的旧包、跨卷和 `/STAGE` 失败都等到无进程后安全走默认全量安装。
- 智能体活跃时不阻塞等待阶段的客户端自更新，也不与客户端自更新启动冲突；不终止任何进程。
- 单元测试覆盖决策、缓存、命令参数、切换事务、失败注入、崩溃恢复、等待状态和并发衔接；现有测试保持通过。

验证与证据：

- `prelay-client/src-tauri`：`cargo fmt --all`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo test --all-targets --all-features`。
- 前端因修改 `clientUpdatePrompt.ts`，在 `prelay-client` 执行 `bun test`、`bun run typecheck`、`bun run lint`、`bun run format:check`。
- 针对性测试至少覆盖：无桌面端/仅 MSIX/新式旧版/旧式版本/404/非法版本；版本门槛前后两种策略；`.stage-ready` 复用与版本变化清理；`/STAGE` 与 `/REGISTERONLY` 参数；临时目录上的成功切换、占用、rename 失败、注册失败、版本不符和崩溃恢复；跨卷降级；等待只发布一次 `deferred`；客户端自更新与智能体活跃的互斥。
- 运行 `git -C prelay-client diff --check`，并确认未触碰已有团队记忆相关文件。

退路：

- 回退本次客户端改动即恢复现有全量安装流程；`agent-update` 下的 staging、标记和日志均位于 app cache，可直接清理，不影响已安装的 ChatGPT。
- 如切换事务回归无法在规划内收敛，保留“等待空窗后再全量安装”的安全降级路径，不强行发布快速切换。

### 联调、手工验收与发布前确认

为什么最后做：真实 510 MB 安装器的解压耗时、文件锁定、注册表行为和崩溃恢复无法完全由单元测试证明，必须在测试环境验证。

工作内容：

- 使用确认后的首个双阶段版本号，在临时项目目录构建一份新安装包（不改真实 `Releases`）。在测试机/测试用户配置和新的客户端上验证：
  - 无桌面端时首次安装仍走默认静默安装。
  - ChatGPT 运行中升级：下载和 `/STAGE` 在后台完成，`{app}`、ARP 和快捷方式不变；退出 ChatGPT 后秒级切换并更新 `DisplayVersion`；`.codex` 配置与现有用户数据不受影响。
  - 重启后已有 `.stage-ready` 时无需重新下载或解压。
  - 旧安装包（低于版本门槛）、跨卷或 `/STAGE` 失败时，等待无进程后才执行默认全量安装。
  - 模拟 `/REGISTERONLY` 失败、目录锁和切换中途崩溃，确认恢复旧安装与注册表，且可继续重试。
  - 执行卸载，确认通过 `[UninstallDelete]` 清空负载目录。
  - 记录下载、staging、切换和注册耗时；切换与注册目标为秒级。
- 发布准备（需另行授权后才执行）：确认新智能体版本号与客户端门槛常量一致，构建安装包放入 `<UPDATES_DIR>/agent/windows/x64/<版本>/`，再按独立流程发布客户端版本。本计划不自动构建发布或上传。

完成标准：

- 上述手工场景在测试环境通过并留下结果；无法覆盖的场景明确写明未验证原因。
- 两个仓库的自动化检查和 `git diff --check` 通过；工作树只包含本任务改动。

验证与证据：

- 使用测试机/测试用户配置的实际目录与注册表前后快照、版本号、退出码和耗时记录；不得用生产 ChatGPT 安装目录做破坏性验证。
- 完整执行下方“验证命令”，并保留未验证项说明。

退路：

- 验收不通过时不发布新智能体或客户端版本，保留上一版安装包；已安装机器继续使用旧版本。

## 依赖

- 最小 Inno 7 探针是安装包改动的门禁；任何必需 Inno 行为不成立都停止后续实施并回到设计。
- 安装包双模式必须先于客户端主链路完成，客户端只能调用已验证的 `/STAGE` 与 `/REGISTERONLY` 参数。
- 客户端主链路内部按“存储/识别 → 切换事务 → 协调器接入 → 并发与前端文案”顺序串行完成；共享的 `NativeState` 活动状态和 `agent_update` 模块由主线一次修改，避免并行写入冲突。
- 联调与手工验收依赖前面全部阶段完成；新智能体版本号确认是版本门槛常量与最终发布的前提。
- `prelay-client` 与 `prelay-agent` 没有编译期依赖，但发布时必须保证客户端门槛常量不大于实际发布的新安装包版本。
- 不涉及 `prelay-protocol` 和 `prelay-server` 代码依赖；`prelay-server` 只承载未提交的 spec 与本计划文档。

## 涉及文件

- 文档：`prelay-server/docs/specs/2026-12-25-agent-auto-install-design.md`（已修改未提交）、`prelay-server/docs/plans/2026-12-28-agent-update-two-stage.md`（本计划）。
- 安装包：`prelay-agent/Build.ps1`。
- 客户端识别与状态：`prelay-client/src-tauri/src/agents/discovery.rs` 及 `agents/tests/`；`prelay-client/src-tauri/src/app/state.rs`。
- 客户端安装更新：`prelay-client/src-tauri/src/app/agent_update/mod.rs`、`runner.rs`、`install.rs`、`store.rs`，新增 `switch.rs`（及相应 `*_tests.rs`、`switch_tests.rs`）。
- 客户端自更新衔接：`prelay-client/src-tauri/src/app/update/coordinator/driver.rs`、`reducer.rs`；`prelay-client/src-tauri/src/preferences/tray.rs`（窗口恢复焦点触发）。
- 依赖配置：`prelay-client/src-tauri/Cargo.toml`（为同卷判断启用 `windows` 的 `Win32_Storage_FileSystem` 功能）。
- 前端提示文案：`prelay-client/app/utils/clientUpdatePrompt.ts`、`prelay-client/tests/client-update-prompt.test.ts`。
- 不修改：`prelay-protocol`、`prelay-server/src`、`prelay-client` 的 `AgentInstallStatus`/`ClientUpdate*` DTO、智能体页面组件和类型定义、既有团队记忆相关文件。

## 完成标准

- `/STAGE` 只写 staging，不执行 `[InstallDelete]`、不生成卸载器/ARP/快捷方式、不修改 `.codex`；`/REGISTERONLY` 只做注册收尾；默认无参数安装和旧客户端兼容行为不变；卸载器能清理完整负载。
- 客户端在 ChatGPT 运行时完成下载与 `/STAGE`，占用解除后完成快速切换；任何步骤失败或崩溃可恢复旧安装与注册表；重启可复用有效 staging。
- 新客户端遇到旧安装包、跨卷或 `/STAGE` 失败时不会误用 staging，而是等无进程后走默认全量安装。
- 不自动终止或关闭任何进程；智能体活跃安装与客户端自更新不互相打断，等待阶段不阻塞客户端自更新；对外相位与 UI 状态集合不变。
- 自动化测试、格式检查、clippy 与手工验收通过；未验证环境与未覆盖项目被如实记录。

## 验证命令

客户端 Rust：

```powershell
Set-Location prelay-client/src-tauri
cargo fmt --all
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets --all-features
Set-Location ../..
git -C prelay-client diff --check
```

客户端前端（修改 `clientUpdatePrompt.ts` 后）：

```powershell
Set-Location prelay-client
bun test
bun run typecheck
bun run lint
bun run format:check
Set-Location ..
```

安装包检查（临时目录，另需最小 Inno 探针操作）：

```text
git -C prelay-agent diff --check
```

完整构建验收时，在临时项目目录中硬链接 `Resources` 的 MSIX、复制 `Build.ps1` 与 `version.json`，执行 `Build.ps1 -ProjectDirectory <临时目录>`，确认 ISCC 退出码 0、日志包含预期条件行、临时产物生成后删除临时目录；不运行真实发布目录构建。

文档：

```text
git -C prelay-server diff --check
```

## 风险与待确认

- **版本门槛值**：需确认首个支持两阶段模式的智能体版本（建议 `26.4.7`）。若不确定，不能发布带 `/STAGE` 调用的客户端，否则旧安装包会把未知参数当作无参数默认安装。
- **Inno 行为**：`Uninstallable`/`CreateUninstallRegKey` 的脚本布尔表达式和 `Check` 的实际运行时行为以最小探针为准；若不成立，先修订设计。
- **Windows 文件与注册表风险**：目录 rename、进程占用竞态、卸载注册表快照恢复和崩溃恢复需真机测试；测试必须使用隔离目录/测试机，不触碰用户现有 ChatGPT 安装。
- **构建成本**：完整安装包约 510 MB、MSIX 约 776 MB，完整构建与真机 staging 耗时较长；开发机只做临时目录编译和微型探针，不覆盖现有 `Releases`。
- **既有未提交改动**：`prelay-client` 团队记忆相关文件与 `prelay-protocol` 改动必须在提交/检查时隔离，不能混入本任务。
- **系统唤醒延迟**：不新增 Windows 电源消息窗口；系统唤醒后由 20 秒周期检查覆盖（窗口聚焦和设置变化立即触发），如要求唤醒瞬间切换再单独设计。

## 退路

- 最小探针或安装包双模式失败：恢复 `Build.ps1` 差异，保留现有默认安装包行为，不进入客户端改造。
- 客户端主链路出现无法收敛的回归：回退客户端本次改动，恢复当前默认全量安装路径；app cache 中的 staging、标记和切换日志可直接清理。
- 联调验收失败：不发布新智能体版本与客户端版本，继续使用上一版；安装包和文档改动保留在本地供修订。
- 任一阶段都不得通过 `CloseApplications=force`、自动杀进程或跳过回滚来换取通过。
