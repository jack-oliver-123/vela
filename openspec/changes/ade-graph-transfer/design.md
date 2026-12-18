# 团队依赖草稿 JSON 迁移

参考 [Linear 的导出流程](https://linear.app/docs/exporting-data)。GitHub 复用检索关键词：`issue project export import schema JSON`、`JSON schema validation ajv`；候选 [Ajv](https://github.com/ajv-validator/ajv) 可处理通用模式但这里已有严格草稿节点读取器，且不应引入另一个校验执行层。版本 1 使用明确的 `{version,nodes}` 和现有节点四字段白名单。只复制可读 JSON，不含本地路径、环境标识或其他会话数据。

导入先作结构验证和 512 KiB UTF-8 上限检查，展示待导入的标题与角色，只有显式确认才替换内存草稿；输入错误、取消、或预览后修改旧草稿都不会覆盖。替换清除旧校验，必须重新经过现有 Rust 校验确认依赖分层。允许未完成草稿和待 Rust 发现的循环，不声称导入即有效计划。不自动保存、不联网、不执行任务。
