import * as vscode from "vscode";
import { SymbolNodeDto } from "./types";

export interface LspCallCandidate {
  name: string;
  filePath: string;
  line1Based: number;
}

/**
 * Optional non-blocking enrichment using VS Code's active C/C++ LSP (clangd or ms-vscode.cpptools).
 * Strictly bounded by a 400ms wall-clock budget and silently no-ops if no LSP provider is active.
 */
export async function queryActiveLspCalls(
  symbol: SymbolNodeDto,
  direction: "outgoing" | "incoming"
): Promise<LspCallCandidate[]> {
  const enabled = vscode.workspace
    .getConfiguration("flowsight")
    .get<boolean>("enableLspEnrichment", true);
  if (!enabled || !symbol.absPath || symbol.isExternal) {
    return [];
  }

  const uri = vscode.Uri.file(symbol.absPath);
  const pos = new vscode.Position(
    Math.max(0, (symbol.nameLine || symbol.lineStart) - 1),
    Math.max(0, symbol.nameCol || 0)
  );

  try {
    const items = await withTimeout(
      vscode.commands.executeCommand<vscode.CallHierarchyItem[]>(
        "vscode.prepareCallHierarchy",
        uri,
        pos
      ),
      400
    );
    if (!items || items.length === 0) {
      return [];
    }

    const command =
      direction === "outgoing"
        ? "vscode.provideOutgoingCalls"
        : "vscode.provideIncomingCalls";

    const calls = await withTimeout(
      vscode.commands.executeCommand<
        Array<vscode.CallHierarchyOutgoingCall | vscode.CallHierarchyIncomingCall>
      >(command, items[0]),
      400
    );
    if (!calls || calls.length === 0) {
      return [];
    }

    const out: LspCallCandidate[] = [];
    for (const c of calls) {
      const targetItem =
        "to" in c ? c.to : (c as vscode.CallHierarchyIncomingCall).from;
      if (!targetItem) continue;
      const cleanName = targetItem.name.split("(")[0].trim();
      out.push({
        name: cleanName,
        filePath: targetItem.uri.fsPath,
        line1Based: targetItem.selectionRange.start.line + 1,
      });
    }
    return out;
  } catch {
    return [];
  }
}

function withTimeout<T>(thenable: Thenable<T>, ms: number): Promise<T | undefined> {
  return new Promise((resolve) => {
    let settled = false;
    const timer = setTimeout(() => {
      if (!settled) {
        settled = true;
        resolve(undefined);
      }
    }, ms);

    Promise.resolve(thenable).then(
      (val) => {
        if (!settled) {
          settled = true;
          clearTimeout(timer);
          resolve(val);
        }
      },
      () => {
        if (!settled) {
          settled = true;
          clearTimeout(timer);
          resolve(undefined);
        }
      }
    );
  });
}
