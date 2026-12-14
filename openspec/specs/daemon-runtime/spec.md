# daemon-runtime Specification

## Purpose
本地守护进程的运行边界：仅监听 loopback、单实例、本地鉴权与 CLI 启停诊断。该能力只服务 v0.1.1001–1002 的 Web 形态，v0.1.1003 起由原生核心接管。
## Requirements
### Requirement: 守护进程仅监听 loopback 且单实例

`velad` SHALL 只监听 `127.0.0.1`，并用锁文件阻止同一数据目录上出现第二个实例。

#### Scenario: 重复启动被拒绝

- **WHEN** 同一 `%USERPROFILE%\.vela` 已有运行中的 `velad` 时再次启动
- **THEN** 新进程退出并报告已存在实例，原实例继续服务

#### Scenario: 不对外暴露端口

- **WHEN** 检查 `velad` 的监听地址
- **THEN** 只有 loopback 地址，不存在 `0.0.0.0` 监听

### Requirement: 本地请求鉴权

守护进程 SHALL 对 REST 请求校验 `X-Vela-Token`、对 WebSocket 握手校验 Token，并校验 `Origin`；缺失或非法时拒绝请求。

#### Scenario: 缺少 Token 的 REST 请求

- **WHEN** 客户端不带 `X-Vela-Token` 调用 `/api/v1` 接口
- **THEN** 返回 401，且不产生任何副作用

#### Scenario: 非法 Origin 被拒

- **WHEN** WebSocket 握手携带不在允许列表的 `Origin`
- **THEN** 握手失败，连接不建立

### Requirement: CLI 启停与诊断入口

系统 SHALL 提供 `start` / `stop` / `status` 命令用于启停守护进程并读取运行状态。

#### Scenario: 查询运行状态

- **WHEN** 执行 `status` 且守护进程在运行
- **THEN** 输出端口、PID 与运行状态

#### Scenario: 停止后台进程

- **WHEN** 执行 `stop`
- **THEN** 守护进程退出，锁文件被清理

