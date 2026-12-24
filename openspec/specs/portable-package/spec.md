# portable-package Specification

## Purpose
Windows 便携包的构建与发布约束：产物内容必须与当前源码一致，不得静默嵌入陈旧前端。

## Requirements
### Requirement: 打包前构建并校验前端

`build-portable` SHALL 在 cargo 构建桌面端之前运行 `pnpm --dir apps/web build` 重新构建前端，并校验 `apps/web/dist/index.html` 存在；pnpm 缺失、前端构建失败或产物缺失时 MUST 报错中止，不得继续打包。Tauri 的 `beforeBuildCommand` 只在 Tauri CLI 下触发，不能替代此步骤。

#### Scenario: 本地 dist 为旧版

- **WHEN** 本地 `apps/web/dist` 早于当前前端源码且用户运行 `build-portable`
- **THEN** 前端先被重新构建，产物嵌入的是当前源码对应的界面

#### Scenario: pnpm 不可用

- **WHEN** 本机未安装 pnpm 或前端依赖未安装导致构建失败
- **THEN** `build-portable` 报错说明原因并中止，不生成带新 label 的陈旧产物

### Requirement: 打包前校验 vela-wsl 的 ELF 架构与版本

`build-portable` 打包 `vela-wsl` 前 SHALL 解析其 ELF 头与程序头并校验：64 位小端、x86_64（`e_machine=62`）、可执行类型（EXEC 或 DYN，MUST NOT 为可重定位对象）、程序头表与所有文件段不超出文件大小（截断 MUST 拒绝）、存在可执行 PT_LOAD、PT_INTERP（若存在）为 NUL 结尾的绝对解释器路径；且二进制 MUST 携带与当前 workspace 版本完全一致的 `vela-wsl <version>` 版本戳（即 `vela-wsl --version` 的输出行）。任一校验失败 MUST 报错中止打包，不得只验 ELF 魔数，也不得把陈旧的 `target/wsl/vela-wsl` 打进新版本便携包。

#### Scenario: 本地 vela-wsl 为旧版本产物

- **WHEN** `target/wsl/vela-wsl` 是上一版本构建的 x86_64 ELF 且用户运行 `build-portable`
- **THEN** 版本戳校验失败并中止打包，提示在 WSL2 重新构建后复制

#### Scenario: 错架构或截断文件

- **WHEN** 候选文件是 arm64/32 位 ELF、可重定位 `.o` 或被截断的 ELF
- **THEN** 打包在复制进便携包之前报错中止

### Requirement: 打包探针不得改写锁文件

`build-portable` 为定位 target 目录执行的 `cargo metadata` SHALL 携带 `--locked`，与随后的 `--locked` release 构建一致；`Cargo.toml` 与 `Cargo.lock` 不一致时 MUST 在探针阶段报错中止，MUST NOT 静默重解析改写 `Cargo.lock` 后让后续 `--locked` 构建以未评审的依赖通过。`--frozen` 额外禁止网络与缓存更新，打包与既有构建均未作此要求，不作为本约束的替代。

#### Scenario: Cargo.toml 与锁文件不一致

- **WHEN** `Cargo.toml` 已改动而 `Cargo.lock` 未同步更新且用户运行 `build-portable`
- **THEN** `cargo metadata --locked` 报错并中止打包，`Cargo.lock` 不被改写，出货依赖与已评审锁文件保持一致

#### Scenario: 锁文件一致

- **WHEN** `Cargo.toml` 与 `Cargo.lock` 一致且用户运行 `build-portable`
- **THEN** `cargo metadata --locked` 正常返回 target 目录，打包继续
