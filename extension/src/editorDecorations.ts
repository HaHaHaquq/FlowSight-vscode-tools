import * as vscode from "vscode";
import { DaemonClient } from "./daemonClient";
import { CodeLensItemDto } from "./types";

export class EditorSyncManager implements vscode.CodeLensProvider, vscode.Disposable {
  private readonly highlightDecoration: vscode.TextEditorDecorationType;
  private clearTimer: NodeJS.Timeout | null = null;
  private readonly _onDidChangeCodeLenses = new vscode.EventEmitter<void>();
  public readonly onDidChangeCodeLenses = this._onDidChangeCodeLenses.event;

  constructor(private readonly daemon: DaemonClient) {
    this.highlightDecoration = vscode.window.createTextEditorDecorationType({
      isWholeLine: true,
      backgroundColor: new vscode.ThemeColor("editor.findMatchHighlightBackground"),
      borderWidth: "0 0 0 3px",
      borderStyle: "solid",
      borderColor: new vscode.ThemeColor("charts.orange"),
    });
  }

  public refreshCodeLenses(): void {
    this._onDidChangeCodeLenses.fire();
  }

  public async jumpAndFlash(
    absPath: string,
    line1Based: number,
    conditionHint?: string
  ): Promise<void> {
    if (!absPath) return;
    try {
      const uri = vscode.Uri.file(absPath);
      const doc = await vscode.workspace.openTextDocument(uri);
      const editor = await vscode.window.showTextDocument(doc, {
        viewColumn: vscode.ViewColumn.One,
        preserveFocus: false,
      });

      const lineIdx = Math.max(0, Math.min(doc.lineCount - 1, line1Based - 1));
      const range = new vscode.Range(lineIdx, 0, lineIdx, doc.lineAt(lineIdx).text.length);
      editor.selection = new vscode.Selection(range.start, range.start);
      editor.revealRange(range, vscode.TextEditorRevealType.InCenterIfOutsideViewport);

      const decoOpts: vscode.DecorationOptions = conditionHint
        ? {
            range,
            renderOptions: {
              after: {
                contentText: `  // ⚡ FlowSight: ${conditionHint}`,
                color: new vscode.ThemeColor("editorCodeLens.foreground"),
              },
            },
          }
        : { range };

      editor.setDecorations(this.highlightDecoration, [decoOpts]);
      if (this.clearTimer) clearTimeout(this.clearTimer);
      this.clearTimer = setTimeout(() => {
        editor.setDecorations(this.highlightDecoration, []);
      }, 2200);
    } catch {
      // ignore invalid file path (e.g. virtual external boundary)
    }
  }

  public async provideCodeLenses(
    document: vscode.TextDocument
  ): Promise<vscode.CodeLens[]> {
    const enabled = vscode.workspace
      .getConfiguration("flowsight")
      .get<boolean>("enableCodeLens", true);
    if (!enabled) {
      return [];
    }
    if (!["c", "cpp"].includes(document.languageId)) {
      return [];
    }

    try {
      const res = await this.daemon.request<{ items: CodeLensItemDto[] }>(
        "codelens/getFileSummary",
        { filePath: document.uri.fsPath },
        1500
      );
      if (!res?.items?.length) {
        return [];
      }

      const lenses: vscode.CodeLens[] = [];
      for (const item of res.items) {
        const lineIdx = Math.max(0, Math.min(document.lineCount - 1, item.line1Based - 1));
        const range = new vscode.Range(lineIdx, 0, lineIdx, 0);
        const parts: string[] = [
          `⚡ ${item.incomingCallCount} 上游 / ${item.outgoingCallCount} 下游`,
        ];
        if (item.callbackTriggerSources.length > 0) {
          parts.push(`回调触发: ${item.callbackTriggerSources[0]}`);
        }
        parts.push(`栈帧 ~${item.selfStackBytes}B`);
        if (item.stackWarning) {
          parts.push(`⚠ 大栈预警`);
        }

        lenses.push(
          new vscode.CodeLens(range, {
            title: `FlowSight: ${parts.join(" · ")}`,
            command: "flowsight.openSymbolInGraph",
            arguments: [item.symbolId],
          })
        );
      }
      return lenses;
    } catch {
      return [];
    }
  }

  public dispose(): void {
    if (this.clearTimer) clearTimeout(this.clearTimer);
    this.highlightDecoration.dispose();
    this._onDidChangeCodeLenses.dispose();
  }
}
