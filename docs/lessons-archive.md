# Lessons Archive（历史冷归档）

> 存放从根目录 `LESSONS.md` 退役的深坑复盘与历史背景，**不默认注入 Coding Agent 上下文**。

## L-06 打包成单文件后 CLI 入口被重复执行（已随 TypeScript/Web 产品线退役）

* **问题**：`esbuild` 输出 CJS 后 `import.meta.url` 为空，CLI 的「当前文件即入口」判断退化成恒真，`--serve` 被 `runCli` 再解析一次，守护进程与命令分发同时跑；同类问题还出现在 `new URL('../sql/…', import.meta.url)`。
* **信号**：一次 `vela start` 打印两遍「velad stopped」或「Unknown command: --serve」，后台出现多个 `--serve` 进程。
* **规则**：打包入口只保留一个参数分发点，不要在 CJS bundle 里复用依赖 `import.meta.url` 的入口判断；资源路径改用显式环境变量。该条目仅保留历史背景。
