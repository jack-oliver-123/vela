import type { JsonValue, PermissionChoice } from '@vela/protocol';

export interface PendingDecision {
  resolve: (choice: PermissionChoice, note?: string) => void;
  reject: (error: Error) => void;
  timer: NodeJS.Timeout;
}

export interface PendingElicitation {
  resolve: (answers: JsonValue) => void;
  reject: (error: Error) => void;
  timer: NodeJS.Timeout;
}

export class ApprovalBroker {
  private readonly permissions = new Map<string, PendingDecision>();
  private readonly elicitations = new Map<string, PendingElicitation>();

  waitForPermission(
    reqId: string,
    timeoutMs: number,
    onTimeout: () => void,
  ): Promise<{ choice: PermissionChoice; note?: string }> {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.permissions.delete(reqId);
        onTimeout();
        resolve({ choice: 'deny', note: '审批超时，已自动拒绝' });
      }, timeoutMs);
      timer.unref?.();
      this.permissions.set(reqId, {
        resolve: (choice, note) => resolve({ choice, note }),
        reject,
        timer,
      });
    });
  }

  decidePermission(
    reqId: string,
    choice: PermissionChoice,
    note?: string,
  ): boolean {
    const pending = this.permissions.get(reqId);
    if (!pending) return false;
    clearTimeout(pending.timer);
    this.permissions.delete(reqId);
    pending.resolve(choice, note);
    return true;
  }

  waitForElicitation(
    reqId: string,
    timeoutMs: number,
    onTimeout: () => void,
  ): Promise<JsonValue> {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.elicitations.delete(reqId);
        onTimeout();
        reject(new Error('Elicitation timed out'));
      }, timeoutMs);
      timer.unref?.();
      this.elicitations.set(reqId, { resolve, reject, timer });
    });
  }

  respondElicitation(reqId: string, answers: JsonValue): boolean {
    const pending = this.elicitations.get(reqId);
    if (!pending) return false;
    clearTimeout(pending.timer);
    this.elicitations.delete(reqId);
    pending.resolve(answers);
    return true;
  }

  rejectAll(error: Error): void {
    for (const pending of this.permissions.values()) {
      clearTimeout(pending.timer);
      pending.reject(error);
    }
    for (const pending of this.elicitations.values()) {
      clearTimeout(pending.timer);
      pending.reject(error);
    }
    this.permissions.clear();
    this.elicitations.clear();
  }
}
