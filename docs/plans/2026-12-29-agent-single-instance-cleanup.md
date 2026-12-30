# 智能体单实例清理与 MSIX 迁移实施计划

## 结论

按“完整发现 → 目标选择 → 清理计划与日志 → Windows 卸载适配 → Runner 接入 → 隔离环境验收”推进。客户端先把全部有效离线安装和当前用户 `OpenAI.Codex_*` MSIX 纳入清单，选择一个目标离线安装；目标安装或更新验证成功后，依次卸载其它离线安装、重注册目标、卸载当前用户 MSIX，并重新扫描确认最终只剩目标离线安装。

实现只改 `prelay-client` 的发现、更新清理编排、Windows 适配和本地清理日志；不改 `prelay-protocol`、`prelay-server`、`/api/updates/agent`、服务端更新目录或 `ClientUpdate*` / `AgentInstallStatus` 公开 DTO。`prelay-agent/Build.ps1` 预计不改，沿用已有 Inno 卸载器和 `[UninstallDelete]`；卸载器实际行为先做隔离验证，不满足时停止并回到设计。

## 依据

- 已确认设计：`prelay-server/docs/specs/2026-12-25-agent-auto-install-design.md`，尤其是“单实例清理与 MSIX 迁移”“决策规则”“状态轴”和“不变量”。
- 当前 `prelay-client/src-tauri/src/domains/agents/discovery.rs` 的 `chatgpt_offline_installs()` 虽然枚举 HKCU/HKLM，但 `chatgpt_desktop_install_state()` 只保留排序后的最高一个离线安装；`chatgpt_package_versions()` 只把 AppModel 包转成版本字符串，不保留 `PackageFullName`。
- 当前 `prelay-client/src-tauri/src/domains/update/agent/runner.rs` 对“只有 MSIX”返回 `SkipManagedMsix`；目标决策、下载、staging、切换和清理日志分别已有独立模块，适合把新清理流程拆到独立模块，避免继续膨胀 `runner.rs` 和 `runner/upgrade.rs`。
- 当前 `prelay-agent/Build.ps1` 的 Inno 卸载器包含 `[UninstallDelete]`，并在 `CurUninstallStepChanged` 调用 `CleanupCodexDesktopUninstall`，会修改共享 `%USERPROFILE%\.codex` 下的旧插件/配置节。因此额外离线卸载不能简单放在目标注册之后不处理；卸载后必须重注册目标。
- 当前 `switch.rs` 已使用事务日志、备份目录和卸载注册表快照保证目标切换可恢复；`update_activity` 与 `extension_activity` 已提供客户端自更新和扩展操作的进程级互斥，可直接复用。
- Windows 当前用户 AppModel 包可枚举完整包名；`PackageManager` / `Remove-AppxPackage` 的可用性和所需 `windows` crate feature 需在开始 Windows 适配前用最小编译探针确认。
- 当前项目的 Rust 验证入口为 `cargo fmt --all`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo test --all-targets --all-features`，`prelay-client` 的源文件行数门禁为 450 行；新增测试需拆分到合适模块，避免再次触发布局门禁。
- 工作树已有未提交的模块迁移和其它改动；实施前重新核对基线，不覆盖不属于本任务的变更，不触碰团队记忆、协议和其它脏文件。

## 边界

- 只处理 Windows x64 当前用户可枚举的 ChatGPT 桌面端安装；不处理 `codex` CLI，不扫描全盘查找无注册信息的任意目录。
- 发现的离线安装必须位于 HKCU/HKLM 卸载注册表记录中，且安装目录包含 `app\ChatGPT.exe` 和目录内 Inno 卸载器；目录不存在时只清卸载注册表项，目录存在但形态不符时不执行卸载器、不删除文件。
- 只处理当前用户 MSIX；全用户/provisioned 包和需要 UAC 的 HKLM/Program Files 安装不强行删除，也不使用管理员提权或直接删除 `WindowsApps` 绕过。
- 额外离线安装必须调用自身安装目录内校验通过的 Inno 卸载器；MSIX 必须使用 Windows PackageManager 或等价系统包管理 API；不直接删除安装目录。
- 不自动终止、关闭或强制重启任何 ChatGPT/Codex/`node_repl.exe` 进程；相关位置有进程时等待，必要时发布 `deferred`。
- 不修改公开 DTO、相位集合、服务端接口、更新目录布局、数据库表或安装历史；不新增页面、按钮或常驻状态。
- 不在本计划内提交、推送、构建发布包或执行真实用户目录上的安装/卸载；真机验证使用隔离测试用户和临时安装目录。
- 目标安装未验证前不卸载唯一可用的 ChatGPT；目标更新失败不进入清理阶段。仅 MSIX 且服务端无包时保留 MSIX。

## 目标与非目标

目标：

- 将本机收敛为一个由 Prelay 管理的目标离线安装；成功清理后不存在其它可枚举离线 ChatGPT 安装或当前用户 `OpenAI.Codex_*` MSIX 包。
- 目标选择确定且保持兼容：最高有效版本优先，同版本优先固定默认目录；没有离线目标时默认目录为 `%LOCALAPPDATA%\Programs\ChatGPT`。
- 目标先安装/升级并验证，再清理其它离线安装和 MSIX；额外离线卸载后重新执行目标 `/REGISTERONLY=1 /DIR=<target>`，恢复 ARP、快捷方式和 `.codex` 配置。
- 清理过程有可恢复日志，支持重启续跑、卸载器失败、MSIX 卸载失败和 ARP 中途丢失；失败不破坏目标离线安装。
- 等待和卸载阶段不阻塞等待期的 Prelay 客户端自更新；实际安装、清理、卸载和重注册期间与客户端自更新、扩展独占操作互斥。

非目标：

- 不提供全盘扫描或任意未注册目录删除，不实现全用户/provisioned MSIX 卸载，不引入管理员提权。
- 不增加安装历史、数据库记录、服务端清理接口或新的公开状态阶段。
- 不改变两阶段准备/切换、下载缓存、版本比较、下载鉴权和错误重试的既有行为；不实现增量下载、降级或 beta 通道。
- 不替换 Inno Setup，不把卸载逻辑迁移到 NSIS，不修改 `Build.ps1` 的无参数安装模式。

## 前置条件

- `prelay-server/docs/specs/2026-12-25-agent-auto-install-design.md` 的设计已确认；本计划不修改设计结论，实施中发现需要扩边界时先停下修订设计。
- 先确认当前 `prelay-client` 的未提交模块迁移已稳定，实施文件以实际工作树中的 `domains/agents`、`domains/update/agent`、`runtime` 路径为准。
- 在 Windows 上用最小 Rust 编译探针确认 `windows` crate 中 Windows PackageManager 相关 feature 名称和 `RemovePackageAsync` 可用；探针不安装或卸载系统包。
- 隔离测试用户或测试机可用；不触碰开发机现有 ChatGPT 安装。Inno 卸载器行为先用临时安装目录验证。
- 保护既有未提交改动；不修改 `prelay-protocol`、服务端运行时代码，不覆盖其它会话产生的文件。

## 实施步骤

### 完整发现与目标选择

为什么先做：当前发现层只返回一个最高离线安装和 MSIX 版本，后续清理无法知道其它版本、其它目录和完整 MSIX 包名。

工作内容：

- 扩展离线安装模型，保留每条匹配项的卸载注册表键、`DisplayVersion`、规范化 `InstallLocation`、卸载器路径/来源，以及目录形态校验结果；HKCU/HKLM 全部纳入，不再只保留排序后的一个。
- 扩展 AppModel 发现，保留匹配 `OpenAI.Codex_*` 的完整 `PackageFullName` 和版本；`chatgpt_desktop_version()` 仍按既有语义返回桌面端最高版本，不能改变 `AgentStatus` / CLI 优先行为。
- 增加固定默认目录兜底候选 `%LOCALAPPDATA%\Programs\ChatGPT`，但不做全盘扫描；实现离线目录校验（`app\ChatGPT.exe` + 目录内 Inno 卸载器）和 MSIX family 精确过滤。
- 实现确定性的目标选择纯函数：只考虑有效离线安装，按三段/旧式版本排序，版本相同优先默认目录，再按规范化路径排序。
- 补充发现测试：HKCU/HKLM 多个不同版本/目录、仅有 MSIX、MSIX 多个包、目录缺失、目录形态不符、只安装 CLI、默认目录兜底和无关注册表项。

完成标准：

- 发现函数返回完整清单而不只返回一个目标；目标选择不依赖排序偶然性。
- `chatgpt_desktop_version()`、`AgentStatus` 和 CLI 优先语义保持兼容。
- 目录缺失、形态不符、HKLM 不可写项都有可判定的结果，不在发现阶段执行删除。

验证与证据：

- 运行新增发现/选择单元测试和现有 `discovery` 测试。
- 用临时测试目录和只读注册表夹具覆盖 HKCU/HKLM 行为；测试不修改真实 ChatGPT 键。

退路：

- 发现模型变更可回退到原“单目标 + 版本”结构；不触碰真实安装，回退不影响既有两阶段更新。

### 清理计划、清理日志与卸载器抽象

为什么现在做：目标选择完成后，需要把“先目标、再额外离线、重注册目标、最后 MSIX”的顺序固化为可测试、可中断恢复的事务，而不是把步骤散落在 `runner.rs`。

工作内容：

- 在 `domains/update/agent/` 下新增独立清理模块，定义清理计划、清理项、阶段状态、原子清理日志和 `CleanupHost`/测试用 fake host；不把大量清理分支塞进现有 `runner.rs`。
- 清理日志位于 app cache 的 `agent-update/cleanup.json`，记录目标目录、目标版本、目标安装包路径、剩余额外离线安装、剩余 MSIX `PackageFullName`、是否已重注册目标和当前阶段；所有状态变更先原子落盘再执行下一步。
- 固化执行顺序：
  - 目标离线安装已存在且验证通过，或目标升级/安装成功；
  - 逐个校验并卸载额外离线安装；
  - 额外离线卸载执行后，使用目标安装包执行 `/REGISTERONLY=1 /DIR=<target>` 重注册目标；
  - 卸载当前用户 MSIX；
  - 重新扫描并验证只剩一个目标离线安装；失败保留日志和剩余项。
- 实现恢复逻辑：启动时先校验目标目录；目标有效则按日志续跑幂等步骤，目标无效则停止继续卸载并保留失败现场。已不存在的卸载项自动跳过，目标重注册和 MSIX 卸载可重入。
- 纯逻辑测试覆盖正常顺序、额外离线卸载失败、MSIX 卸载失败、目标目录失效、ARP 丢失、重启续跑、清理成功后日志删除、重复执行不重复删除。

完成标准：

- 清理顺序在代码和测试中唯一，不在多个 runner 分支复制。
- 清理日志在每一步可恢复，目标离线安装不会被清理逻辑直接删除。
- FakeHost 可以完整验证卸载/重注册/MSIX/复扫顺序。

验证与证据：

- 运行清理模块单元测试和失败注入测试；检查 `cleanup.json` 原子写和重启读取结果。
- 用测试夹具确认“目标先验证”“额外离线后重注册”“目标无效停止卸载”三个核心不变量。

退路：

- 只保留清理日志与纯逻辑，不接入 Runner；旧两阶段流程保持原状。

### Windows 卸载与进程占用适配

为什么现在做：清理顺序的可测试抽象确定后，才需要把真实离线卸载器、MSIX PackageManager 和进程检测接到 host，避免把系统 API 细节扩散到状态机。

工作内容：

- 离线卸载适配：
  - 只接受位于对应离线安装目录内、路径校验通过的 Inno 卸载器；优先使用已知的 `unins000.exe`，不执行任意来源的 `UninstallString`。
  - 使用固定静默参数 `/VERYSILENT /SUPPRESSMSGBOXES /NORESTART`，等待退出码并检查安装目录/卸载注册表是否消失；失败不直接删除目录。
- MSIX 适配：
  - 从发现结果取得当前用户 `PackageFullName`，使用 Windows PackageManager 异步卸载并等待结果；只处理 `OpenAI.Codex_*`，不处理全用户/provisioned 包，不操作 `WindowsApps`。
  - 如果 Windows API/feature 不可用，停止并报告依赖缺口，不静默改用 PowerShell 或直接删文件。
- 进程占用适配：
  - 进程检测扩展到目标目录、每个额外离线目录和 MSIX 对应安装位置；只按可执行文件最终路径判断，不按进程名判断。
  - 任一项有占用即进入等待，绝不终止或关闭进程；继续沿用现有窗口聚焦/周期唤醒和 `deferred` 语义。
- 适配测试覆盖路径校验、参数、退出码、目录/注册表复核、MSIX 完整包名、当前用户过滤、占用阻止卸载和 API 失败。

完成标准：

- 离线卸载与 MSIX 卸载都通过 `CleanupHost` 暴露，runner 不直接拼接系统命令。
- 路径不在安装目录、包名不属于 `OpenAI.Codex_*`、进程占用或权限不足时均失败关闭。

验证与证据：

- `cargo clippy --all-targets --all-features -- -D warnings` 和适配相关单元测试。
- 用隔离测试用户执行真实 Inno 卸载器与 MSIX 卸载探针，记录退出码、目录和包清单前后状态。

退路：

- Windows 适配可单独停用并保持清理计划测试；不删除任何系统文件，不把失败包装成成功。

### Runner 接入与启动恢复

为什么最后做：发现、清理计划和系统适配已经可独立测试，才能安全替换现有“只选一个离线目标、仅 MSIX 跳过”的主链路。

工作内容：

- 把 `run_once` 的决策扩展为完整矩阵：
  - 无桌面端 → 安装目标离线包；
  - 仅 MSIX 且有包 → 先安装并验证目标离线包，再清理当前用户 MSIX；
  - 仅 MSIX 且无包 → 保留 MSIX，不发卸载命令；
  - 多离线安装/离线+MSIX → 选目标，目标升级或保持，再执行清理；
  - 目标已是最新但有额外安装 → 清理；缺少目标安装包时保留额外离线安装待重试，MSIX 可在目标有效时独立清理。
- 目标安装/升级完成后进入清理阶段；保持当前暂存、切换事务和回滚不变。清理和卸载阶段持有活动闸门，等待占用期间释放闸门，允许等待期客户端自更新；等待结束后重新复核目标、额外安装和占用。
- 保留公开状态集合不变：下载 `downloading`，目标安装/staging/切换、卸载和重注册 `installing`，等待占用 `deferred`，完成 `installed`，失败 `failed`；如新增内部错误码，仅补错误文案，不改 DTO 字段。
- 启动恢复顺序接入 `runtime/mod.rs`：切换日志恢复后、Prelay 客户端自更新前，恢复 `cleanup.json`；目标无效或恢复失败时跳过客户端自更新并保持可诊断状态。
- 补充决策、顺序和故障注入测试；覆盖只有 MSIX、多离线安装、目标升级后清理、仅清理不升级、404 无包、额外卸载失败目标仍可用、清理中断后重启。

完成标准：

- 现有两阶段安装、切换、回滚和启动恢复测试不退化。
- 所有清理入口只在一个主链路，不在多个命令或定时任务中复制。
- 目标安装/升级失败不会进入额外卸载；清理失败不会破坏目标；仅 MSIX 无包不会卸载唯一可用安装。
- `cleanup.json` 的启动恢复发生在客户端自更新之前。

验证与证据：

- `cargo fmt --all`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo test --all-targets --all-features`。
- 运行既有两阶段更新、发现、状态和并发测试，以及新增清理矩阵测试。
- `git -C prelay-client diff --check` 和源文件不超过 450 行检查。

退路：

- 保留目标安装/升级和两阶段切换，只关闭清理分支；剩余额外安装保留，清理日志可放弃。已通过卸载器删除的对象不能反向恢复，所以不得用“先删后装”作为回退方案。

### 隔离环境端到端验收

为什么最后做：卸载器、MSIX PackageManager、共享 `.codex` 配置和真实进程占用无法完全由单元测试证明。

工作内容：

- 使用隔离 Windows 测试用户或测试机准备以下场景：仅 MSIX、MSIX + 离线目标、两个不同目录离线安装、不同版本并存、目标占用、额外离线卸载器失败、MSIX 卸载失败、清理中断后重启、需要 UAC 的 HKLM/Provisioned 项。
- 验证目标先安装/更新、额外离线卸载后目标 `/REGISTERONLY` 重注册、MSIX 最终卸载、重新扫描只剩目标离线安装；核对目标版本、ARP、快捷方式和 `.codex` 配置。
- 检查进程占用时不终止任何进程，失败后目标仍可启动，清理日志保留且下次启动可续跑。
- 记录实际命令、退出码、卸载前后目录和注册表/包清单；不把临时探针产物留在用户环境。

完成标准：

- 上述场景有实际结果；无法在测试环境覆盖的权限/MSIX 项明确记录影响和人工处理方式。
- 真实副作用回读证明最终只剩目标离线安装，目标版本和配置正确，失败场景保留目标。

验证与证据：

- Windows 测试用户上的命令输出、安装目录树、卸载注册表快照、MSIX 包清单和 `.codex` 配置前后对比。
- 失败注入和重启后的第二次运行记录。

退路：

- 验收失败时关闭清理分支并保留现有目标更新/两阶段切换；不发布带清理逻辑的客户端版本。

## 依赖

1. 设计 spec 确认；Windows PackageManager API/feature 探针确认。
2. 完整发现与目标选择必须先用测试固定，清理计划和 Runner 才能依赖稳定的清单模型。
3. 清理日志与 FakeHost 先于 Windows 真实卸载适配，真实适配先于 Runner 接入。
4. Runner 接入和启动恢复必须在真实端到端验收前完成；验收失败则停止发布，不回退目标安装流程。
5. 现有 `switch.json` 恢复和 `UpdateActivityGate` 并发机制是前置依赖，本次不重写或替换它们。

## 涉及文件

- 文档：`prelay-server/docs/specs/2026-12-25-agent-auto-install-design.md`（已更新）、`prelay-server/docs/plans/2026-12-29-agent-single-instance-cleanup.md`（本计划）。
- 发现与模型：`prelay-client/src-tauri/src/domains/agents/discovery.rs`、`domains/agents/discovery/registry.rs`、相关 discovery 测试；保留 `domains/agents/model.rs` 的 `AgentStatus` 公开语义。
- 更新与清理：`prelay-client/src-tauri/src/domains/update/agent/` 下的 `mod.rs`、`runner.rs`、`runner/upgrade.rs`、`install.rs`、`store.rs`，新增清理模块/测试文件。
- 启动与并发：`prelay-client/src-tauri/src/runtime/mod.rs`；必要时只做错误文案调整，不改 `ClientUpdate*` 和 `AgentInstallStatus` DTO。
- Windows 依赖：`prelay-client/src-tauri/Cargo.toml`（仅当 PackageManager API 需要新增 windows feature）。
- 不修改：`prelay-protocol`、`prelay-server` 运行时 API、`prelay-agent/Build.ps1`、服务端更新目录、数据库和前端页面结构。

## 完成标准

- 发现阶段返回全部可枚举离线安装与当前用户 `OpenAI.Codex_*` 完整包名，目标选择确定且保持 `AgentStatus` 兼容。
- 额外离线安装使用自身校验通过的 Inno 卸载器；MSIX 使用 Windows PackageManager；不直接删除安装目录或 `WindowsApps`。
- 顺序固定为目标安装/升级并验证 → 额外离线卸载 → 目标 `/REGISTERONLY` 重注册 → MSIX 卸载 → 最终复扫；任一步失败保留目标并留下可恢复日志。
- 仅 MSIX 但有包时先安装再迁移；仅 MSIX 且无包时保留 MSIX；多目录/多版本最终只剩目标离线安装。
- 等待占用不持活动闸门，实际卸载和重注册与客户端自更新/扩展活动互斥；不终止进程。
- 崩溃恢复、ARP 丢失、卸载器失败、MSIX 卸载失败、目标失效均有测试或明确的验证边界。
- `cargo fmt`、`cargo clippy --all-targets --all-features -- -D warnings`、`cargo test --all-targets --all-features` 和 `git diff --check` 通过；真实卸载/MSIX 场景在隔离环境完成验收。

## 验证命令

```text
Set-Location prelay-client/src-tauri
cargo fmt --all
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets --all-features
Set-Location ../..
git -C prelay-client diff --check
```

若新增或调整错误码并修改前端文案，再执行：

```text
Set-Location prelay-client
bun test tests/error-catalog.test.ts
bun run typecheck
bun run lint
bun run format:check
```

## 风险与未决

- Windows PackageManager 的 `windows` crate feature/API 名称需探针确认；不可用时不采用未经设计的 PowerShell 替代。
- 共用 `AppId` 的额外离线卸载器可能删除目标 ARP 键或修改 `.codex`；清理日志和目标重注册必须覆盖该情况，真机验收需检查共用键场景。
- MSIX 卸载只覆盖当前用户；全用户/provisioned 包需要管理员权限，本轮按边界报告失败而不强删。
- 当前工作树存在未提交模块迁移和既有改动；实施前再次核对路径与基线，避免覆盖其它会话改动。
- 当前环境没有已完成的多目录/真实 MSIX 端到端结果；清理功能在隔离环境验收前不得发布。

## 退路

- 客户端回退到现有目标安装/升级路径，只关闭清理和 MSIX 迁移；目标安装、两阶段切换和备份恢复继续可用。
- 清理日志可在确认目标离线安装有效后放弃并删除，剩余额外安装保留；不回滚已由卸载器/PackageManager 实际删除的对象。
- Windows API 探针或真机卸载器验证失败时停止清理实现，保持现有版本，不通过直接删目录或强制结束进程换取通过。
