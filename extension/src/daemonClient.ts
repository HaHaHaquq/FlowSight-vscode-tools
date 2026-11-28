import { ChildProcessWithoutNullStreams, spawn } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import * as vscode from "vscode";
import { IndexProgressPayload, IndexReadyPayload } from "./types";

interface PendingRequest {
  resolve: (value: unknown) => void;
  reject: (reason?: unknown) => void;
  timer: NodeJS.Timeout;
}

export class DaemonClient implements vscode.Disposable {
  private proc: ChildProcessWithoutNullStreams | null = null;
  private buffer = Buffer.alloc(0);
  private nextId = 1;
  private pending = new Map<number, PendingRequest>();
  private disposed = false;

  private readonly _onProgress = new vscode.EventEmitter<IndexProgressPayload>();
  public readonly onProgress = this._onProgress.event;

  private readonly _onReady = new vscode.EventEmitter<IndexReadyPayload>();
  public readonly onReady = this._onReady.event;

  constructor(private readonly extensionPath: string) {}

  public resolveBinaryPath(): string {
    const exe = process.platform === "win32" ? "flowsightd.exe" : "flowsightd";
    const platKey = `${process.platform}-${process.arch}`;
    const candidates = [
      path.join(this.extensionPath, "bin", platKey, exe),
      path.join(this.extensionPath, "bin", exe),
      path.join(this.extensionPath, "..", "target", "release", exe),
      path.join(this.extensionPath, "..", "target", "debug", exe),
    ];
    for (const cand of candidates) {
      if (fs.existsSync(cand)) {
        if (process.platform !== "win32") {
          try {
            fs.chmodSync(cand, 0o755);
          } catch {
            // ignore
          }
        }
        return cand;
      }
    }
    throw new Error(
      `FlowSight daemon binary (${exe}) not found in extension/bin/${platKey}/ or target/release/.`
    );
  }

  public ensureStarted(): void {
    if (this.proc && !this.proc.killed) {
      return;
    }
    const binPath = this.resolveBinaryPath();
    this.proc = spawn(binPath, [], {
      stdio: ["pipe", "pipe", "pipe"],
    });

    this.buffer = Buffer.alloc(0);

    this.proc.stdout.on("data", (chunk: Buffer) => {
      this.buffer = Buffer.concat([this.buffer, chunk]);
      this.drainMessages();
    });

    this.proc.stderr.on("data", () => {
      // Keep stderr drained to avoid blocking child process
    });

    this.proc.on("exit", () => {
      this.proc = null;
      for (const [id, req] of this.pending.entries()) {
        clearTimeout(req.timer);
        req.reject(new Error("flowsightd exited unexpectedly"));
        this.pending.delete(id);
      }
    });
  }

  private drainMessages(): void {
    while (true) {
      const sepIdx = this.buffer.indexOf("\r\n\r\n");
      if (sepIdx < 0) {
        return;
      }
      const headerStr = this.buffer.subarray(0, sepIdx).toString("utf8");
      const match = /Content-Length:\s*(\d+)/i.exec(headerStr);
      if (!match) {
        this.buffer = this.buffer.subarray(sepIdx + 4);
        continue;
      }
      const bodyLen = parseInt(match[1], 10);
      const totalLen = sepIdx + 4 + bodyLen;
      if (this.buffer.length < totalLen) {
        return;
      }
      const bodyBytes = this.buffer.subarray(sepIdx + 4, totalLen);
      this.buffer = this.buffer.subarray(totalLen);

      try {
        const msg = JSON.parse(bodyBytes.toString("utf8"));
        this.handleMessage(msg);
      } catch {
        // ignore malformed frame
      }
    }
  }

  private handleMessage(msg: Record<string, unknown>): void {
    if (typeof msg.method === "string" && msg.id === undefined) {
      if (msg.method === "flowsight/indexProgress") {
        this._onProgress.fire(msg.params as IndexProgressPayload);
      } else if (msg.method === "flowsight/indexReady") {
        this._onReady.fire(msg.params as IndexReadyPayload);
      }
      return;
    }

    if (typeof msg.id === "number") {
      const pending = this.pending.get(msg.id);
      if (!pending) {
        return;
      }
      this.pending.delete(msg.id);
      clearTimeout(pending.timer);
      if (msg.error) {
        const errObj = msg.error as { message?: string };
        pending.reject(new Error(errObj.message || "RPC Error"));
      } else {
        pending.resolve(msg.result);
      }
    }
  }

  public request<T>(method: string, params: Record<string, unknown>, timeoutMs = 10000): Promise<T> {
    if (this.disposed) {
      return Promise.reject(new Error("DaemonClient disposed"));
    }
    this.ensureStarted();
    const id = this.nextId++;
    const payload = JSON.stringify({
      jsonrpc: "2.0",
      id,
      method,
      params,
    });
    const frame = `Content-Length: ${Buffer.byteLength(payload, "utf8")}\r\n\r\n${payload}`;

    return new Promise<T>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`RPC timeout (${timeoutMs}ms): ${method}`));
      }, timeoutMs);

      this.pending.set(id, {
        resolve: resolve as (v: unknown) => void,
        reject,
        timer,
      });

      this.proc?.stdin.write(frame, (err) => {
        if (err) {
          clearTimeout(timer);
          this.pending.delete(id);
          reject(err);
        }
      });
    });
  }

  public dispose(): void {
    this.disposed = true;
    this._onProgress.dispose();
    this._onReady.dispose();
    for (const req of this.pending.values()) {
      clearTimeout(req.timer);
      req.reject(new Error("Disposed"));
    }
    this.pending.clear();
    if (this.proc) {
      try {
        this.proc.kill();
      } catch {
        // ignore
      }
      this.proc = null;
    }
  }
}
