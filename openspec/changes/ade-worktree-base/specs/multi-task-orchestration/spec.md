## ADDED Requirements

### Requirement: 从指定本地基准创建隔离任务
用户必须能够从可信项目的现有本地分支打开隔离工作树任务，不影响项目当前检出。未指定时继续使用当前 HEAD。

#### Scenario: 使用非当前本地分支
- **GIVEN** 当前检出为 main，release 指向不同提交
- **WHEN** 从 release 启动隔离任务
- **THEN** 工作树和任务基准均是 release 的提交，main 和其中未提交的内容不变

#### Scenario: 无效或过期的基准
- **GIVEN** 选择不再存在、不是普通本地分支或当前为项目目录模式
- **WHEN** 提交显式基准分支
- **THEN** 返回错误，不创建任务，也不偷偷使用默认基准
