import React from "react";
import { Handle, Position } from "@xyflow/react";
import { Code2, Cpu, Layers, Plus, ScanSearch, Zap, AlertTriangle } from "lucide-react";
import { ArchLayer, SymbolNodeDto } from "../../types";

export interface ButterflyNodeData extends Record<string, unknown> {
  symbol: SymbolNodeDto;
  role: "UPSTREAM" | "CENTER" | "DOWNSTREAM" | "STUDIO";
  showStack: boolean;
  isCriticalPath?: boolean;
  isRecursion?: boolean;
  snippetExpanded?: boolean;
  onToggleSnippet?: (id: string) => void;
  onOpenXRay?: (id: string) => void;
  onExpandDirection?: (dir: "UPSTREAM" | "DOWNSTREAM") => void;
  onSwitchCandidate?: (id: string) => void;
  onChangeLayer?: (id: string, layer: ArchLayer) => void;
}

const LAYER_BADGE: Record<ArchLayer, { label: string; cls: string }> = {
  APP: { label: "APP", cls: "bg-sky-500/20 text-sky-300 border-sky-400/40" },
  CORE: { label: "CORE", cls: "bg-emerald-500/20 text-emerald-300 border-emerald-400/40" },
  CALLBACK: { label: "CB", cls: "bg-amber-500/20 text-amber-300 border-amber-400/40" },
  HAL: { label: "HAL", cls: "bg-rose-500/20 text-rose-300 border-rose-400/40" },
};

export const ButterflyNode: React.FC<{ data: ButterflyNodeData; selected?: boolean }> = ({
  data,
  selected,
}) => {
  const { symbol, role, showStack, isCriticalPath, isRecursion, snippetExpanded } = data;
  const badge = LAYER_BADGE[symbol.layer] ?? LAYER_BADGE.CORE;
  const isCenter = role === "CENTER";
  const hasStackWarn = symbol.stackWarnings.length > 0 || symbol.stackBytes >= 256;

  const borderCls = isCriticalPath
    ? "border-red-500 shadow-[0_0_16px_rgba(239,68,68,0.45)]"
    : isRecursion
    ? "border-fuchsia-500 shadow-[0_0_14px_rgba(217,70,239,0.45)]"
    : isCenter
    ? "border-cyan-400 shadow-[0_0_18px_rgba(56,189,248,0.35)]"
    : selected
    ? "border-sky-400"
    : "border-[var(--fs-border)]";

  return (
    <div
      className={`group relative rounded-lg border bg-[var(--fs-panel)] px-3 py-2 text-left transition-all ${borderCls} ${
        isCenter ? "min-w-[260px] max-w-[300px]" : "min-w-[220px] max-w-[265px]"
      }`}
    >
      <Handle type="target" position={Position.Left} className="!h-2 !w-2 !bg-cyan-400" />
      <Handle type="source" position={Position.Right} className="!h-2 !w-2 !bg-amber-400" />

      <div className="flex items-center justify-between gap-1.5">
        <div className="flex items-center gap-1.5 min-w-0">
          {symbol.isIsr && <Zap className="h-3.5 w-3.5 shrink-0 text-amber-400" />}
          {symbol.isExternal && <Cpu className="h-3.5 w-3.5 shrink-0 text-rose-400" />}
          <span
            className={`truncate font-mono text-xs font-semibold ${
              isCenter ? "text-cyan-300" : "text-[var(--fs-fg)]"
            }`}
            title={symbol.qualifiedName || symbol.name}
          >
            {symbol.name}()
          </span>
        </div>

        <div className="flex items-center gap-1 shrink-0">
          <span className={`rounded border px-1 py-0.5 text-[9px] font-bold ${badge.cls}`}>
            {badge.label}
          </span>
          {showStack && !symbol.isExternal && (
            <span
              className={`rounded px-1 py-0.5 font-mono text-[9px] font-semibold ${
                hasStackWarn
                  ? "bg-red-500/20 text-red-300 border border-red-400/40"
                  : "bg-white/10 text-[var(--fs-muted)]"
              }`}
              title={symbol.stackWarnings.join("; ") || `栈帧 ${symbol.stackBytes} Bytes`}
            >
              {hasStackWarn && <AlertTriangle className="inline h-2.5 w-2.5 mr-0.5" />}
              {symbol.stackBytes}B
            </span>
          )}
        </div>
      </div>

      <div className="mt-1 flex items-center justify-between gap-2 text-[10px] text-[var(--fs-muted)]">
        <span className="truncate font-mono" title={`${symbol.file}:${symbol.lineStart}`}>
          {symbol.file || "external"}:{symbol.lineStart}
        </span>

        <div className="flex items-center gap-1 shrink-0">
          {!symbol.isExternal && data.onOpenXRay && (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                data.onOpenXRay?.(symbol.id);
              }}
              className="nodrag inline-flex items-center gap-0.5 rounded border border-sky-400/35 bg-sky-500/12 px-1 py-0.5 text-[9px] font-medium text-sky-200 hover:bg-sky-500/25 cursor-pointer"
              title="函数逻辑透视（状态流转图 / 逻辑骨架 / 核心变量）"
            >
              <ScanSearch className="h-2.5 w-2.5" /> 透视
            </button>
          )}
          {symbol.snippet && data.onToggleSnippet && (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                data.onToggleSnippet?.(symbol.id);
              }}
              className="rounded border border-[var(--fs-border)] px-1 py-0.5 text-[9px] hover:border-cyan-400 hover:text-cyan-300"
              title="展开/收起核心代码切片"
            >
              <Code2 className="inline h-2.5 w-2.5" />
            </button>
          )}
          {role === "UPSTREAM" && symbol.unexpandedIncomingCount > 0 && data.onExpandDirection && (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                data.onExpandDirection?.("UPSTREAM");
              }}
              className="flex items-center rounded bg-sky-500/20 px-1 py-0.5 text-[9px] font-semibold text-sky-300 hover:bg-sky-500/35"
              title="展开更多上游调用"
            >
              <Plus className="h-2.5 w-2.5" />
              {symbol.unexpandedIncomingCount}
            </button>
          )}
          {role === "DOWNSTREAM" && symbol.unexpandedOutgoingCount > 0 && data.onExpandDirection && (
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                data.onExpandDirection?.("DOWNSTREAM");
              }}
              className="flex items-center rounded bg-amber-500/20 px-1 py-0.5 text-[9px] font-semibold text-amber-300 hover:bg-amber-500/35"
              title="展开更多下游调用"
            >
              <Plus className="h-2.5 w-2.5" />
              {symbol.unexpandedOutgoingCount}
            </button>
          )}
        </div>
      </div>

      {symbol.candidates && symbol.candidates.length > 1 && data.onSwitchCandidate && (
        <div className="mt-1.5" onClick={(e) => e.stopPropagation()}>
          <select
            value={symbol.id}
            onChange={(e) => data.onSwitchCandidate?.(e.target.value)}
            className="w-full rounded border border-[var(--fs-border)] bg-[var(--fs-input-bg)] px-1.5 py-0.5 text-[9px] text-[var(--fs-fg)]"
            title="检测到多个平台/模块同名实现，可切换查看"
          >
            {symbol.candidates.map((cid) => (
              <option key={cid} value={cid}>
                实现: {cid.split("#")[1] ?? cid}
              </option>
            ))}
          </select>
        </div>
      )}

      {role === "STUDIO" && data.onChangeLayer && !symbol.isExternal && (
        <div className="mt-1.5 flex items-center gap-1 text-[9px]" onClick={(e) => e.stopPropagation()}>
          <Layers className="h-2.5 w-2.5 text-[var(--fs-muted)]" />
          {(["APP", "CORE", "CALLBACK", "HAL"] as ArchLayer[]).map((ly) => (
            <button
              key={ly}
              type="button"
              onClick={() => data.onChangeLayer?.(symbol.id, ly)}
              className={`rounded px-1 py-0.2 border ${
                symbol.layer === ly
                  ? "border-cyan-400 bg-cyan-500/20 text-cyan-200 font-bold"
                  : "border-transparent text-[var(--fs-muted)] hover:border-[var(--fs-border)]"
              }`}
            >
              {ly === "CALLBACK" ? "CB" : ly}
            </button>
          ))}
        </div>
      )}

      {snippetExpanded && symbol.snippet && (
        <pre className="mt-2 max-h-40 overflow-auto rounded border border-[var(--fs-border)] bg-black/40 p-1.5 font-mono text-[9px] leading-tight text-slate-200">
          {symbol.snippet}
        </pre>
      )}
    </div>
  );
};
