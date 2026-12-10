// Windows / WSL Worktree 隔离封装入口（详见 docs/vela-v0.1-detailed-design.md 第 4 章）
// 职责：短路径 Worktree、Directory Junction、Windows Job Object 进程树回收、三态 Diff、隐藏 Checkpoint
export const WORKTREE_WIN_VERSION = '0.1.1001';
