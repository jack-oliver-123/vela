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
