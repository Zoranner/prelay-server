# 客户端连接准入设计

## 结论

服务端在管理 API 的每次请求上同时校验客户端版本和计算机域，桌面客户端通过请求头上报这两项。

## 依据

- `prelay-server/src/service/client_domain.rs` 与 `src/inbound/api/identities.rs:42`：域只在 `POST /api/identities` 校验，之后用已保存凭据连接不再检查；手动改写本地服务地址或复制凭据即可绕过。
- `src/inbound/api/mod.rs:21-45`：管理 API 目前分公开与鉴权两层，`/api/client-update` 在鉴权层内。
- `prelay-client/src-tauri/src/identity/registration.rs:177`：`ApiClient` 构造点已注入 `display_name`，可复用同一入口注入连接头。
- `prelay-client/src-tauri/src/relay/client/request.rs`：`send_json` 是所有管理请求的唯一出口。
- `prelay-client/.github/workflows/release.yml` 校验 `package.json`、`src-tauri/Cargo.toml`、`tauri.conf.json` 与 tag 版本一致。
- `prelay-server/Cargo.toml` 已有 `semver` 依赖。

## 边界

- 不对 `/v1/*` 推理入口做版本或域校验。
- 版本与域都由客户端自报，可被修改过的客户端伪造，是准入护栏，不是身份验证。
- 未在真实 Windows 客户端与服务端做联合验证；本次只覆盖设计。
- 迁移采用严格策略：不发头的旧客户端被拒，通过升级客户端解决。

## 目标与非目标

目标：

- 服务端可以按最低版本拒绝旧客户端，配置方式与 `CLIENT_DOMAIN_ALLOWLIST` 同形。
- 版本和域的校验覆盖所有管理 API 请求，而不只是注册。

非目标：

- 不把域或客户端版本写入数据库，不建立身份与域的绑定。
- 不提供 Kerberos、客户端证书或 IP 段校验。
- 不改变 `/v1` 的 Endpoint Token 授权模型。
- 不修改客户端状态栏，也不展示服务端版本。

## 事实与约束

- 客户端版本在 `Cargo.toml`、`tauri.conf.json`、`package.json` 三处由发布流程保持一致，运行时取 `env!("CARGO_PKG_VERSION")` 即可。
- 计算机域由 Windows API 读取：`NetGetJoinInformation` 判断是否加入域，`GetComputerNameExW(ComputerNameDnsDomain)` 取完整 DNS 域名。
- 管理 API 的现有错误体只有 `code` 和 `message`，没有携带配置值的字段。
- 客户端已有 `x-prelay-display-name` 头作为自报信息的先例。

## 方案与取舍

### 路由分层

`/api` 拆成三层：

| 层 | 内容 | 准入校验 |
| --- | --- | --- |
| 公开 | `POST /api/identities`、`/api/client-update`、`/api/client-update/download` | 注册接口校验版本和域；更新接口不校验 |
| 鉴权 + 准入 | 其余全部 `/api/*` | 设备凭据、域、版本 |

`/v1/*` 与 `/health` 不变。

### 请求头契约

```text
x-prelay-client-version: 0.4.3
x-prelay-computer-domain: rd.kim
```

- 客户端在 `ApiClient` 构造时传入，`send_json` 统一注入，注册请求同样携带。
- 域名去空白、去尾点、转小写后上报；未加入域或读取失败时不上报该头。
- 注册接口优先取头，缺头时回退 `CreateIdentityRequest.computer_domain`，兼容旧客户端。

### 服务端策略

- `CLIENT_MIN_VERSION`：semver；未设置或为空不限制；启动时解析失败直接启动失败。
- `CLIENT_DOMAIN_ALLOWLIST`：沿用现有实现和匹配规则。
- 校验顺序：设备凭据 → 域 → 版本；任一不通过返回 403。
- 策略开启时，缺少或非法上报值一律拒绝。
- 拒绝时记录上报的域和版本，不记录设备凭据。

### 协议

- `ProtocolErrorCode` 增加 `client_version_not_allowed`，HTTP 403。
- 复用 `computer_domain_not_allowed`。
- 错误响应不回显最低版本和域名列表；客户端按错误码提示升级，并通过免鉴权的更新接口获取最新版本。

### 被否的备选

- 只校验注册接口：已注册的旧客户端和复制凭据都能绕过。
- 注册时把域写入身份行、按存储值校验：凭据复制后存储域仍是合法值，拦不住。
- 版本放进 `CreateIdentityRequest`：只能覆盖注册，且要改协议 DTO；请求头覆盖所有管理请求。

## 影响面

- `prelay-protocol`：错误码一行及注册表测试。
- `prelay-server`：新增 `service/client_version.rs`；`AppState`、`bootstrap/serve.rs`、`bootstrap/test_support.rs` 接线；`inbound/api/mod.rs` 拆分三层路由；`inbound/api/auth.rs` 增加准入校验；`inbound/api/identities.rs` 注册校验；`inbound/error_status.rs`；`.env.example` 与 README。
- `prelay-client`：`ApiClient` 注入连接头；错误码文案；连接失败的提示路径。
- 两个父仓的 submodule 指针。
- 部署：新增 `CLIENT_MIN_VERSION`；更新接口改为免鉴权后，任何能访问管理端口的人都能下载安装包。

## 对象与归属

- 版本和域是部署与连接属性，不进入身份记录，不参与业务数据。
- 最低版本和域名单属于服务端部署配置，只由环境变量决定。

## 状态轴

| 策略 | 上报 | 结果 |
| --- | --- | --- |
| 未配置 | 任意 | 放行 |
| 已配置 | 缺失或非法 | 403 |
| 已配置 | 低于最低版本 / 不在名单 | 403 |
| 已配置 | 满足 | 放行 |

## 操作归属

- 注册：客户端首次连接时校验版本和域。
- 管理请求：每次连接都校验，覆盖已保存凭据的场景。
- 更新下载：不校验，保证被拒客户端仍能取到安装包。
- 推理请求：不校验。

## 不变量

- `/v1/*` 行为不变。
- 未配置策略时，任何管理请求都不因版本或域被拒。
- 客户端凭据、Endpoint Token、供应商密钥不进入新日志和新响应。
- 域和版本不写入数据库。

## 验证方式

- `prelay-protocol`：错误码注册表与 DTO 往返测试。
- `prelay-server`：策略单元测试覆盖未配置、缺失、非法、低于、等于、高于；集成测试覆盖注册、已鉴权请求、更新接口免校验和 `/v1` 不受影响（需要 `TEST_POSTGRES_URL`）。
- `prelay-client`：请求头注入、注册回退、403 错误码文案。
- 联合验证：旧客户端升级前后各连接一次，确认拒绝和放行分支。

## 回退

- 清空 `CLIENT_MIN_VERSION` 或 `CLIENT_DOMAIN_ALLOWLIST` 即恢复放行，不需要回滚代码。
