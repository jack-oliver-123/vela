import { Worker } from 'node:worker_threads';

export class WalCheckpoint {
  private worker: Worker | undefined;
  private busy = false;
  private stopped = false;
  private writes = 0;

  constructor(private readonly path: string, private readonly fallback: (error: Error) => void) {}

  wrote(): void {
    if (this.stopped || ++this.writes < 512 || this.busy) return;
    this.writes = 0;
    this.busy = true;
    try {
      if (!this.worker) {
        this.worker = new Worker(`
          const { parentPort, workerData } = require('node:worker_threads');
          const { DatabaseSync } = require('node:sqlite');
          const db = new DatabaseSync(workerData);
          db.exec('PRAGMA synchronous = NORMAL; PRAGMA busy_timeout = 0;');
          const checkpoint = db.prepare('PRAGMA wal_checkpoint(PASSIVE)');
          parentPort.on('message', () => {
            checkpoint.get();
            parentPort.postMessage('complete');
          });`, { eval: true, workerData: this.path });
        this.worker.on('message', () => { this.busy = false; });
        this.worker.on('error', (error) => this.fail(error instanceof Error ? error : new Error(String(error))));
        this.worker.on('exit', (code) => this.fail(new Error(`WAL worker exited (${code})`)));
        this.worker.unref();
      }
      this.worker.postMessage('checkpoint');
    } catch (error) {
      this.fail(error as Error);
    }
  }

  private fail(error: Error): void {
    if (this.stopped) return;
    this.stopped = true;
    this.fallback(error);
  }

  async close(): Promise<void> {
    this.stopped = true;
    await this.worker?.terminate();
  }
}
