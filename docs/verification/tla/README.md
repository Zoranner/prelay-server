# TLA+ 状态机模型

本目录包含记录管线与候选额度两个模型，分别检查崩溃恢复语义和共享额度结算的并发窗口。两者都是有限抽象的状态机模型，不证明真实系统无漏洞。

## RecordingPipeline

本模型用于检查 Prelay 服务端记录管线在崩溃、物化失败、checkpoint 与 response state 可见性上的状态机问题。模型只覆盖 M1，不覆盖候选调度、共享额度、身份管理和多副本。

### 文件

- `RecordingPipeline.tla`：WAL 提交、物化、checkpoint、段清理、身份清理、pending response state、崩溃/重启和健康状态的抽象模型。
- `RecordingPipeline_safe.cfg`：目标不变量的安全基线。
- `RecordingPipeline_safe_liveness.cfg`：目标不变量的安全基线和活性属性。
- `*_pending_before_commit.cfg`、`*_cleanup_gate.cfg`、`*_durability.cfg`、`*_startup_backlog.cfg`、`*_resume_duplicate.cfg`、`*_poison_liveness.cfg`、`*_nonstream_safe.cfg`：针对当前实现风险的配置。

### 运行

使用 Java 17 和 `tla2tools.jar`，在本目录执行：

```text
java -cp <path-to-tla2tools.jar> tlc2.TLC -workers 1 -config <config>.cfg RecordingPipeline.tla
```

本次实际使用：

- Java: OpenJDK 17.0.21.1
- TLC: 2.19 (2024-08-08)

运行日志和状态输出只保留在本地，不纳入版本库。

### 结果

安全基线：通过。`RecordingPipeline_safe.cfg` 生成 188 个状态、80 个不同状态，未发现不变量违反。

安全基线活性：通过。`RecordingPipeline_safe_liveness.cfg` 检查 6 个时序分支，未发现违反。

风险配置均产生了反例：

- pending response state 在 WAL commit 前可见；
- 身份清理没有 pending WAL 门禁；
- checkpoint 未持久化就删除旧段，崩溃后恢复不可读；
- 启动回放在积压时提前进入 ready；
- 部分写入的 turn 在恢复时重复追加事件；
- 非流式 `TurnCompleted` 的部分 turn 进入 blocked，`Committed` 记录不能最终 `Applied`。

### 边界

模型使用有限抽象：一个身份、一个活动、一个线程、一条或两条记录、两个 WAL 段；不建模真实 JSON、SQL、文件字节、加密、CRC、HTTP/SSE 或真实时间。TLC 只验证该抽象状态空间，不证明真实系统无漏洞。

普通 Ubuntu 文件系统的目录元数据持久性作为可配置环境行为建模：`DirFsync = FALSE` 时 checkpoint rename 和旧段删除可能以不同顺序在崩溃后保留。该假设对应当前代码没有父目录 `fsync` 的事实。

## CandidateQuota

`CandidateQuota.tla` 检查共享额度 `held`、`pending`、`accounted` 与请求守卫生命周期，重点覆盖当前实现中“先释放 held、后登记 pending”的并发窗口。

### 文件

- `CandidateQuota.tla`：共享额度结算与请求守卫的状态机模型。
- `CandidateQuota_safe.cfg`：原子结算的安全基线。
- `CandidateQuota_safe_liveness.cfg`：原子结算的活性检查。
- `CandidateQuota_gap.cfg`：当前两步结算的风险配置。

### 运行

同样使用 Java 17 和 `tla2tools.jar`：

```text
java -cp <path-to-tla2tools.jar> tlc2.TLC -workers 1 -config CandidateQuota_gap.cfg CandidateQuota.tla
```

### 结果

- `CandidateQuota_safe.cfg`：通过，75 个状态生成、56 个不同状态。
- `CandidateQuota_safe_liveness.cfg`：通过，未发现 `PendingEventuallyAccounted` 违反。
- `CandidateQuota_gap.cfg`：发现 `NoOverReservation` 违反。路径为 `r1` 预留并进入 body → 关闭 body → 释放 held → `r2` 预留成功 → `r1` 再登记 pending，此时 `held + pending + accounted = 2 > Limit = 1`。

### 边界

该模型把候选和 Provider 细节合并为单个共享额度键，不证明真实 Provider 窗口语义，也不覆盖多副本。
