import { realpathSync } from 'node:fs';
import { dirname, isAbsolute, relative, resolve, sep } from 'node:path';
import type { PolicyDecision, RiskLevel, SandboxTier } from '@vela/protocol';
import type { StoredPolicy, VelaDatabase } from './db.js';

export interface PolicyAction {
  kind: 'fs.read' | 'fs.write' | 'shell' | 'http' | 'git';
  target: string;
  worktreePath?: string;
}

export interface PolicyEvaluation {
  decision: PolicyDecision;
  riskLevel: RiskLevel;
  ruleName: string;
  reason: string;
  actionPattern: string;
  autoAllowed: boolean;
}

function globToRegExp(pattern: string): RegExp {
  const escaped = pattern
    .replaceAll('\\', '/')
    .replace(/[.+^${}()|[\]\\]/g, '\\$&')
    .replaceAll('**', '\u0000')
    .replaceAll('*', '[^/]*')
    .replaceAll('\u0000', '.*')
    .replaceAll('?', '.');
  return new RegExp(`^${escaped}$`, 'i');
}

function matches(pattern: string, value: string): boolean {
  return globToRegExp(pattern).test(value.replaceAll('\\', '/'));
}

export function containedPath(root: string, target: string): string {
  const path = resolve(root, target);
  const actualRoot = realpathSync(root);
  const inside = (parent: string, candidate: string) => {
    const rel = relative(parent, candidate);
    return rel !== '..' && !rel.startsWith(`..${sep}`) && !isAbsolute(rel);
  };
  const protectedPath = (relativePath: string) => /(^|[\\/])(?:\.git|\.ssh)([\\/]|$)/i.test(relativePath)
    || (process.platform === 'win32' && (relativePath.includes(':') || relativePath.split(/[\\/]/).some((part) => /[. ]$/.test(part))));
  if (!inside(root, path) || protectedPath(relative(root, path))) {
    throw new Error('Path is outside the permitted workspace files');
  }
  let candidate = path;
  for (;;) {
    let actual: string;
    try {
      actual = realpathSync(candidate);
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== 'ENOENT' || candidate === root) throw error;
      candidate = dirname(candidate);
      continue;
    }
    if (!inside(actualRoot, actual) || protectedPath(relative(actualRoot, actual))) {
      throw new Error('Path resolves outside the permitted workspace files');
    }
    return resolve(actual, relative(candidate, path));
  }
}

function builtInDeny(action: PolicyAction): Omit<PolicyEvaluation, 'actionPattern' | 'autoAllowed'> | null {
  const target = action.target.replaceAll('\\', '/');
  if (
    (action.kind === 'shell' || action.kind === 'git') &&
    /\bgit\s+push\b[^\n]*(--force(?:-with-lease)?|-f)\b/i.test(target)
  ) {
    return {
      decision: 'Deny',
      riskLevel: 'L3',
      ruleName: 'L3_FORCE_PUSH',
      reason: '强制推送会改写远程历史，属于不可放行的 L3 红线。',
    };
  }
  if (action.kind === 'shell' && /(?:^|[;&|])\s*rm\s+-(?:rf|fr)\s+(?:[a-z]:)?\/(?:\*|\s|$)/i.test(target)) {
    return { decision: 'Deny', riskLevel: 'L3', ruleName: 'L3_ROOT_REMOVAL', reason: '禁止递归删除根目录。' };
  }
  if (
    action.kind === 'fs.write' &&
    /(^|\/)\.git\/config$/i.test(target)
  ) {
    return {
      decision: 'Deny',
      riskLevel: 'L3',
      ruleName: 'L3_GIT_CONFIG_WRITE',
      reason: '禁止修改 .git/config，避免绕过仓库级安全配置。',
    };
  }
  if (
    action.kind === 'fs.read' &&
    /(^|\/)\.ssh(\/|$)/i.test(target)
  ) {
    return {
      decision: 'Deny',
      riskLevel: 'L3',
      ruleName: 'L3_SSH_READ',
      reason: '禁止读取用户 SSH 私钥与配置。',
    };
  }
  if (action.worktreePath && (action.kind === 'fs.read' || action.kind === 'fs.write')) {
    try {
      containedPath(action.worktreePath, action.target);
    } catch {
      return {
        decision: 'Deny',
        riskLevel: 'L3',
        ruleName: 'L3_PATH_ESCAPE',
        reason: '目标路径越界、受保护或无法验证。',
      };
    }
  }
  return null;
}

function matchOperatorPolicy(
  policies: StoredPolicy[],
  action: PolicyAction,
): StoredPolicy | null {
  const value = `${action.kind}:${action.target}`;
  return (
    policies.find((policy) => policy.decision === 'Deny' && matches(policy.actionPattern, value)) ??
    policies.find((policy) => matches(policy.actionPattern, value)) ?? null
  );
}

export function evaluatePolicy(options: {
  action: PolicyAction;
  policies: StoredPolicy[];
  grants: (pattern: string) => boolean;
  sandboxTier: SandboxTier;
}): PolicyEvaluation {
  const actionPattern = `${options.action.kind}:${options.action.target}`;
  const builtIn = builtInDeny(options.action);
  if (builtIn) {
    return {
      ...builtIn,
      actionPattern,
      autoAllowed: false,
    };
  }

  const operator = matchOperatorPolicy(options.policies, options.action);
  if (operator?.decision === 'Deny') {
    return {
      decision: 'Deny',
      riskLevel: operator.riskLevel,
      ruleName: operator.id,
      reason: operator.reason,
      actionPattern,
      autoAllowed: false,
    };
  }

  const command = options.action.target.trim();
  const readOnlyGit = (options.action.kind === 'git' || (options.action.kind === 'shell' && command.startsWith('git ')))
    && /^(?:git )?(?:status|diff|log|branch --show-current)(?: --(?:short|stat|oneline))?$/.test(command);
  const readOnly = options.action.kind === 'fs.read' || readOnlyGit;
  if (options.sandboxTier === 'readOnly' && !readOnly) {
    return {
      decision: 'Deny',
      riskLevel: 'L2',
      ruleName: 'SANDBOX_READ_ONLY',
      reason: '任务处于 readOnly 档位，写文件与执行命令均被拦截。',
      actionPattern,
      autoAllowed: false,
    };
  }

  if (!operator && readOnly) {
    return {
      decision: 'Allow',
      riskLevel: 'L0',
      ruleName: 'L0_READ_ONLY',
      reason: '只读操作自动放行。',
      actionPattern,
      autoAllowed: true,
    };
  }

  const localCommand = options.action.kind === 'shell' && /^(?:pnpm|npm run) (?:test|build|typecheck|lint)$|^mvn (?:test|test-compile|compile)$/.test(command);
  if (!operator && (options.action.kind === 'fs.write' || localCommand) && options.grants(actionPattern)) {
    return {
      decision: 'Allow',
      riskLevel: 'L1',
      ruleName: 'SESSION_GRANT',
      reason: '命中当前会话的临时授权。',
      actionPattern,
      autoAllowed: true,
    };
  }

  if (operator?.decision === 'Allow') {
    return {
      decision: 'Allow',
      riskLevel: operator.riskLevel,
      ruleName: operator.id,
      reason: operator.reason,
      actionPattern,
      autoAllowed: true,
    };
  }

  if (operator?.decision === 'Ask') {
    return {
      decision: 'Ask',
      riskLevel: operator.riskLevel,
      ruleName: operator.id,
      reason: operator.reason,
      actionPattern,
      autoAllowed: false,
    };
  }

  if (options.action.kind === 'http' || options.action.kind === 'git' || (options.action.kind === 'shell' && !localCommand)) {
    return {
      decision: 'Ask',
      riskLevel: 'L2',
      ruleName: options.action.kind === 'http' ? 'L2_EXTERNAL_HTTP' : 'L2_EXECUTE_COMMAND',
      reason: '外部请求或命令执行需要逐次审批。',
      actionPattern,
      autoAllowed: false,
    };
  }

  return {
    decision: 'Ask',
    riskLevel: 'L1',
    ruleName: 'L1_LOCAL_REVERSIBLE',
    reason: '本地可逆操作默认需要用户审批。',
    actionPattern,
    autoAllowed: false,
  };
}

export function policyForDatabase(db: VelaDatabase): StoredPolicy[] {
  return db.listPolicies();
}
