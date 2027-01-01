-- 合并队列最近一次运行的仓库级报告：即使队列为空或没有可归属的任务，也要响亮呈现结果。
CREATE TABLE IF NOT EXISTS merge_queue_report (
  repo_id     TEXT PRIMARY KEY,
  ok          INTEGER NOT NULL DEFAULT 1,
  report      TEXT NOT NULL,
  updated_at  INTEGER NOT NULL
);
