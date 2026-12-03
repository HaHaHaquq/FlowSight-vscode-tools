import React, { useEffect, useMemo, useState } from "react";
import {
  ArrowRight,
  ExternalLink,
  GitBranch,
  ListTree,
  Maximize2,
  Minimize2,
  ScanSearch,
  Variable,
  X,
} from "lucide-react";
import { useChainStore } from "../../chain/store/useChainStore";
import { postToHost } from "../../vscodeApi";
import {
  XRayFsmDto,
  XRayFsmStateDto,
  XRayStepDto,
} from "../../types";

type XRayTab = "flow" | "skeleton" | "vars";

function jumpToLine(absPath: string, line: number) {
  if (!absPath) return;
  postToHost({ type: "JUMP_TO_SOURCE", absPath, line: Math.max(1, line) });
}

interface FsmNodePos {
  name: string;
  x: number;
  y: number;
  w: number;
  h: number;
  isError: boolean;
  isSuccess: boolean;
}

function layoutFsmStates(fsm: XRayFsmDto): {
  positions: Record<string, FsmNodePos>;
  orderIndex: Record<string, number>;
  errorBusX: number | null;
  width: number;
  height: number;
} {
  const w = 196;
  const h = 56;
  const gapX = 96;
  const gapY = 52;
  const padX = 16;
  const padY = 18;

  const errorStates = fsm.states.filter((s) => {
    const up = s.name.toUpperCase();
    return up.includes("ERR") || up.includes("FAIL");
  });
  const normalStates = fsm.states.filter((s) => !errorStates.includes(s));

  const cols = normalStates.length <= 2 ? Math.max(1, normalStates.length) : 2;
  const positions: Record<string, FsmNodePos> = {};
  const orderIndex: Record<string, number> = {};

  normalStates.forEach((st, idx) => {
    orderIndex[st.name] = idx;
    const row = Math.floor(idx / cols);
    const colInRow = idx % cols;
    // Snake order so sequential transitions flow left->right->down->left!
    const col = row % 2 === 0 ? colInRow : cols - 1 - colInRow;
    const up = st.name.toUpperCase();
    positions[st.name] = {
      name: st.name,
      x: padX + col * (w + gapX),
      y: padY + row * (h + gapY),
      w,
      h,
      isError: false,
      isSuccess: up.includes("FINISH") || up.includes("DONE") || up.includes("VERIFY"),
    };
  });

  const normalRows = Math.max(1, Math.ceil(normalStates.length / Math.max(1, cols)));
  const mainRight = padX + Math.max(1, cols) * w + Math.max(0, cols - 1) * gapX;
  const mainHeight = padY * 2 + normalRows * h + Math.max(0, normalRows - 1) * gapY;

  let errorBusX: number | null = null;
  let totalWidth = mainRight + padX;
  const errW = 148;

  if (errorStates.length > 0) {
    errorBusX = mainRight + 32;
    const errColX = errorBusX + 34;
    const totalErrH = errorStates.length * h + (errorStates.length - 1) * 24;
    const startErrY = Math.max(padY, (mainHeight - totalErrH) / 2);
    errorStates.forEach((st, idx) => {
      orderIndex[st.name] = normalStates.length + idx;
      positions[st.name] = {
        name: st.name,
        x: errColX,
        y: startErrY + idx * (h + 24),
        w: errW,
        h,
        isError: true,
        isSuccess: false,
      };
    });
    totalWidth = errColX + errW + padX;
  }

  return {
    positions,
    orderIndex,
    errorBusX,
    width: Math.max(520, totalWidth),
    height: Math.max(200, mainHeight),
  };
}

function shortStateName(name: string): string {
  return name.replace(/^(IAP_STATE_|STATE_|FSM_|ST_)/i, "");
}

function formatTransitionLabel(cond: string, viaLabel?: string | null): string {
  if (viaLabel) return viaLabel;
  let s = cond.trim();
  if (s.startsWith("(") && s.endsWith(")")) {
    s = s.slice(1, -1).trim();
  }
  s = s
    .replace(/\bIAP_CMD_/g, "CMD_")
    .replace(/\bfirm_info->/g, "")
    .replace(/\bctx->/g, "")
    .replace(/\s+/g, " ");
  return s.length > 18 ? `${s.slice(0, 17)}…` : s;
}

function truncateText(s: string, maxChars: number): string {
  const clean = s.replace(/\s+/g, " ").trim();
  return clean.length > maxChars ? `${clean.slice(0, maxChars - 1)}…` : clean;
}

export const FunctionXRayDrawer: React.FC = () => {
  const xraySymbolId = useChainStore((s) => s.xraySymbolId);
  const xrayData = useChainStore((s) => s.xrayData);
  const xrayLoading = useChainStore((s) => s.xrayLoading);
  const xrayError = useChainStore((s) => s.xrayError);
  const closeFunctionXRay = useChainStore((s) => s.closeFunctionXRay);

  const [activeTab, setActiveTab] = useState<XRayTab>("flow");
  const [wideMode, setWideMode] = useState(false);
  const [selectedStateName, setSelectedStateName] = useState<string>("");
  const [selectedStepIdx, setSelectedStepIdx] = useState<number>(0);
  const [showVars, setShowVars] = useState(true);
  const [showComments, setShowComments] = useState(true);

  useEffect(() => {
    if (!xrayData) return;
    setActiveTab("flow");
    setSelectedStepIdx(0);
    if (xrayData.fsm && xrayData.fsm.states.length > 0) {
      setSelectedStateName(xrayData.fsm.states[0].name);
    } else {
      setSelectedStateName("");
    }
  }, [xrayData?.symbolId]);

  const fsmLayout = useMemo(() => {
    if (!xrayData?.fsm) return null;
    return layoutFsmStates(xrayData.fsm);
  }, [xrayData?.fsm]);

  if (!xraySymbolId) return null;

  const activeFsmState: XRayFsmStateDto | null =
    xrayData?.fsm?.states.find((s) => s.name === selectedStateName) ??
    xrayData?.fsm?.states[0] ??
    null;

  const activeStep: XRayStepDto | null =
    xrayData?.steps[selectedStepIdx] ?? xrayData?.steps[0] ?? null;

  return (
    <div
      className={`${
        wideMode ? "w-[640px]" : "w-[460px]"
      } shrink-0 flex flex-col h-full border-l border-slate-300/15 bg-[#121822] text-xs text-slate-200 transition-all duration-150`}
    >
      {/* Top Drawer Header */}
      <div className="shrink-0 border-b border-slate-300/12 bg-[#161e2b] px-3.5 py-2.5 space-y-2">
        <div className="flex items-start justify-between gap-2">
          <div className="min-w-0">
            <div className="flex items-center gap-1.5">
              <ScanSearch className="h-3.5 w-3.5 shrink-0 text-[#7cc4fa]" />
              <span className="text-[11px] font-semibold uppercase tracking-wider text-[#7cc4fa]">
                函数逻辑透视 (X-Ray)
              </span>
              {xrayData && (
                <button
                  type="button"
                  onClick={() => jumpToLine(xrayData.absPath, xrayData.lineStart)}
                  className="ml-1 inline-flex items-center gap-0.5 rounded border border-slate-300/15 bg-[#0e131a] px-1.5 py-0.5 font-mono text-[10px] text-slate-300 hover:border-[#7cc4fa]/60 hover:text-[#b8e1ff] cursor-pointer"
                  title="跳转到函数定义"
                >
                  L{xrayData.lineStart}-L{xrayData.lineEnd} ({xrayData.lineCount}行)
                  <ExternalLink className="h-2.5 w-2.5" />
                </button>
              )}
            </div>
            <div
              className="mt-1 truncate font-mono text-[13px] font-bold text-slate-100"
              title={xrayData?.signature || xraySymbolId}
            >
              {xrayData ? `${xrayData.name}()` : "正在解析函数结构..."}
            </div>
          </div>

          <div className="flex items-center gap-1 shrink-0">
            <button
              type="button"
              onClick={() => setWideMode((v) => !v)}
              className="rounded p-1 text-slate-400 hover:bg-slate-800 hover:text-slate-100 cursor-pointer"
              title={wideMode ? "收窄透视面板" : "加宽透视面板"}
            >
              {wideMode ? <Minimize2 className="h-3.5 w-3.5" /> : <Maximize2 className="h-3.5 w-3.5" />}
            </button>
            <button
              type="button"
              onClick={closeFunctionXRay}
              className="rounded p-1 text-slate-400 hover:bg-slate-800 hover:text-white cursor-pointer"
              title="关闭函数逻辑透视"
            >
              <X className="h-3.5 w-3.5" />
            </button>
          </div>
        </div>

        {xrayData && (
          <>
            <p className="text-[11px] leading-relaxed text-slate-300/90">{xrayData.summary}</p>
            <div className="flex flex-wrap items-center gap-1.5">
              {xrayData.badges.map((b, i) => (
                <span
                  key={i}
                  className="rounded-full border border-slate-300/12 bg-[#0e131a] px-2 py-0.5 text-[10px] text-slate-200"
                >
                  {b}
                </span>
              ))}
            </div>

            {/* 3 Unified Tabs */}
            <div className="flex items-center gap-1 pt-1">
              {(
                [
                  ["flow", xrayData.fsm ? "状态流转图 (FSM)" : "执行流程图 (Flow)", GitBranch],
                  ["skeleton", `逻辑骨架 (${xrayData.steps.length})`, ListTree],
                  ["vars", `核心变量与出口 (${xrayData.coreVars.length})`, Variable],
                ] as Array<[XRayTab, string, React.FC<{ className?: string }>]>
              ).map(([id, label, Icon]) => (
                <button
                  key={id}
                  type="button"
                  onClick={() => setActiveTab(id)}
                  className={`flex items-center gap-1 rounded-md border px-2.5 py-1 text-[11px] transition-colors cursor-pointer ${
                    activeTab === id
                      ? "border-[#7cc4fa]/65 bg-[#7cc4fa]/18 text-[#d4ecff] font-semibold"
                      : "border-slate-300/12 bg-[#0e131a] text-slate-400 hover:text-slate-100"
                  }`}
                >
                  <Icon className="h-3 w-3" /> {label}
                </button>
              ))}
            </div>
          </>
        )}
      </div>

      {/* Body Area */}
      <div className="flex-1 min-h-0 overflow-y-auto p-3 space-y-3">
        {xrayLoading && (
          <div className="flex h-40 items-center justify-center text-slate-400">
            正在通过 AST 提取函数逻辑骨架与状态流转...
          </div>
        )}

        {!xrayLoading && xrayError && (
          <div className="rounded-lg border border-[#c9858d]/40 bg-[#c9858d]/12 p-3 text-[#f0b4bc]">
            透视失败：{xrayError}
          </div>
        )}

        {!xrayLoading && !xrayError && xrayData && activeTab === "flow" && (
          <div className="space-y-3">
            <div className="text-[11px] font-semibold text-slate-300">{xrayData.patternLabel}</div>

            {/* CASE A: FSM VISUAL FLOW */}
            {xrayData.fsm && fsmLayout ? (
              <>
                {/* Pre-switch gate strip */}
                {xrayData.preGates.length > 0 && (
                  <div className="rounded-lg border border-slate-300/12 bg-[#0e131a] p-2.5 space-y-1.5">
                    <div className="text-[10px] font-semibold text-[#9fd4ff]">
                      ① 进入主状态机前的前置门控 / 收包分发 ({xrayData.preGates.length})
                    </div>
                    <div className="space-y-1">
                      {xrayData.preGates.slice(0, 4).map((g) => (
                        <button
                          key={g.id}
                          type="button"
                          onClick={() => jumpToLine(xrayData.absPath, g.lineStart)}
                          className="w-full text-left rounded border border-slate-300/10 bg-[#141b26] px-2 py-1.5 hover:border-[#7cc4fa]/50 cursor-pointer space-y-0.5"
                        >
                          <div className="flex items-center justify-between gap-2">
                            <span className="font-mono text-[11px] font-semibold text-slate-100 truncate">
                              {g.title}
                            </span>
                            <span className="shrink-0 font-mono text-[10px] text-slate-400">
                              L{g.lineStart}
                            </span>
                          </div>
                          <div className="text-[10px] text-slate-400 line-clamp-2">{g.brief}</div>
                        </button>
                      ))}
                    </div>
                  </div>
                )}

                {/* Interactive SVG FSM Graph */}
                <div className="rounded-lg border border-slate-300/12 bg-[#0e131a] p-2.5 space-y-2">
                  <div className="flex items-center justify-between text-[10px]">
                    <span className="font-mono font-semibold text-[#9fd4ff]">
                      ② switch ({xrayData.fsm.stateVar})
                    </span>
                    <span className="text-slate-400">点击状态节点查看读写变量与注释</span>
                  </div>
                  <div className="overflow-x-auto">
                    <svg
                      viewBox={`0 0 ${fsmLayout.width} ${fsmLayout.height}`}
                      className="w-full h-auto select-none"
                    >
                      <defs>
                        <marker id="xrArrMain" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                          <path d="M 0 1 L 10 5 L 0 9 z" fill="#7cc4fa" />
                        </marker>
                        <marker id="xrArrOk" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                          <path d="M 0 1 L 10 5 L 0 9 z" fill="#69ad99" />
                        </marker>
                        <marker id="xrArrWarn" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                          <path d="M 0 1 L 10 5 L 0 9 z" fill="#d2a266" />
                        </marker>
                        <marker id="xrArrErr" viewBox="0 0 10 10" refX="8" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                          <path d="M 0 1 L 10 5 L 0 9 z" fill="#c9858d" />
                        </marker>
                      </defs>

                      {/* Transitions: Normal/Warn/Ok edges with condition labels + Unified Error Bus */}
                      {(() => {
                        const allTr = xrayData.fsm!.transitions;
                        const errTr = allTr.filter((t) => {
                          const toPos = fsmLayout.positions[t.to];
                          return t.kind === "err" && toPos?.isError && fsmLayout.errorBusX !== null;
                        });
                        const regularTr = allTr.filter((t) => !errTr.includes(t));

                        const hasReverse = (from: string, to: string) =>
                          regularTr.some((t) => t.from === to && t.to === from);

                        // Compute unified error bus geometry if error transitions exist
                        const busElements: React.ReactNode[] = [];
                        if (errTr.length > 0 && fsmLayout.errorBusX !== null) {
                          const busX = fsmLayout.errorBusX;
                          const targetName = errTr[0].to;
                          const errNode = fsmLayout.positions[targetName];
                          if (errNode) {
                            const tapYs: number[] = [];
                            errTr.forEach((tr, idx) => {
                              const a = fsmLayout.positions[tr.from];
                              if (!a) return;
                              const tapY = a.y + a.h * 0.5;
                              tapYs.push(tapY);
                              const isRel =
                                activeFsmState &&
                                (tr.from === activeFsmState.name || tr.to === activeFsmState.name);
                              busElements.push(
                                <line
                                  key={`err-tap-${idx}`}
                                  x1={a.x + a.w}
                                  y1={tapY}
                                  x2={busX}
                                  y2={tapY}
                                  stroke="#c9858d"
                                  strokeWidth={isRel ? 1.9 : 1.1}
                                  strokeOpacity={isRel ? 0.95 : 0.42}
                                  strokeDasharray="4 3"
                                />
                              );
                            });
                            const errMidY = errNode.y + errNode.h / 2;
                            const minY = Math.min(...tapYs, errMidY);
                            const maxY = Math.max(...tapYs, errMidY);
                            const errVia = errTr.find((t) => t.viaLabel)?.viaLabel;
                            const busLabel = errVia ? `异常 (${errVia})` : "status != OK";
                            busElements.push(
                              <g key="err-bus-trunk">
                                <line
                                  x1={busX}
                                  y1={minY}
                                  x2={busX}
                                  y2={maxY}
                                  stroke="#c9858d"
                                  strokeWidth={1.4}
                                  strokeOpacity={0.68}
                                  strokeDasharray="4 3"
                                />
                                <line
                                  x1={busX}
                                  y1={errMidY}
                                  x2={errNode.x - 2}
                                  y2={errMidY}
                                  stroke="#c9858d"
                                  strokeWidth={1.6}
                                  strokeOpacity={0.85}
                                  strokeDasharray="4 3"
                                  markerEnd="url(#xrArrErr)"
                                />
                                <rect
                                  x={busX - 28}
                                  y={errMidY - 22}
                                  width={64}
                                  height={15}
                                  rx={3}
                                  fill="#0e131a"
                                  fillOpacity={0.92}
                                />
                                <text
                                  x={busX + 4}
                                  y={errMidY - 11}
                                  textAnchor="middle"
                                  fontSize={9.5}
                                  fill="#f0b4bc"
                                >
                                  {busLabel}
                                </text>
                              </g>
                            );
                          }
                        }

                        const regularElements = regularTr.map((tr, i) => {
                          const a = fsmLayout.positions[tr.from];
                          const b = fsmLayout.positions[tr.to];
                          if (!a || !b || tr.from === tr.to) return null;

                          const idxA = fsmLayout.orderIndex[tr.from] ?? 0;
                          const idxB = fsmLayout.orderIndex[tr.to] ?? 0;
                          const isBidir = hasReverse(tr.from, tr.to);
                          const isBackEdge = idxA > idxB;

                          const ax = a.x + a.w / 2;
                          const ay = a.y + a.h / 2;
                          const bx = b.x + b.w / 2;
                          const by = b.y + b.h / 2;
                          const dx = bx - ax;
                          const dy = by - ay;
                          const horizontal = Math.abs(dx) > Math.abs(dy);

                          let sx = ax;
                          let sy = ay;
                          let tx = bx;
                          let ty = by;
                          if (horizontal) {
                            sx = dx > 0 ? a.x + a.w : a.x;
                            tx = dx > 0 ? b.x : b.x + b.w;
                            if (isBidir) {
                              sy = isBackEdge ? a.y + a.h * 0.72 : a.y + a.h * 0.34;
                              ty = isBackEdge ? b.y + b.h * 0.72 : b.y + b.h * 0.34;
                            }
                          } else {
                            sy = dy > 0 ? a.y + a.h : a.y;
                            ty = dy > 0 ? b.y : b.y + b.h;
                            if (isBidir) {
                              sx = isBackEdge ? a.x + a.w * 0.7 : a.x + a.w * 0.35;
                              tx = isBackEdge ? b.x + b.w * 0.7 : b.x + b.w * 0.35;
                            }
                          }

                          let d = `M ${sx} ${sy} L ${tx} ${ty}`;
                          let lx = (sx + tx) / 2;
                          let ly = (sy + ty) / 2;

                          if (isBidir && isBackEdge) {
                            if (horizontal) {
                              const cy = Math.max(sy, ty) + 28;
                              d = `M ${sx} ${sy} Q ${lx} ${cy}, ${tx} ${ty}`;
                              ly = (sy + cy) / 2 + 8;
                            } else {
                              const cx = Math.max(sx, tx) + 36;
                              d = `M ${sx} ${sy} Q ${cx} ${ly}, ${tx} ${ty}`;
                              lx = (sx + cx) / 2 + 12;
                            }
                          } else if (horizontal) {
                            ly -= 10;
                          } else {
                            lx += 48;
                          }

                          const stroke =
                            tr.kind === "err"
                              ? "#c9858d"
                              : tr.kind === "warn" || isBackEdge
                              ? "#d2a266"
                              : tr.kind === "ok"
                              ? "#69ad99"
                              : "#7cc4fa";
                          const marker =
                            tr.kind === "err"
                              ? "url(#xrArrErr)"
                              : tr.kind === "warn" || isBackEdge
                              ? "url(#xrArrWarn)"
                              : tr.kind === "ok"
                              ? "url(#xrArrOk)"
                              : "url(#xrArrMain)";
                          const isDashed = tr.kind === "err" || tr.kind === "warn" || isBackEdge;
                          const isRelated =
                            activeFsmState &&
                            (tr.from === activeFsmState.name || tr.to === activeFsmState.name);

                          const labelText = formatTransitionLabel(tr.cond, tr.viaLabel);
                          const pillW = Math.min(116, Math.max(46, labelText.length * 6.4 + 10));

                          return (
                            <g key={`${tr.from}-${tr.to}-${i}`}>
                              <path
                                d={d}
                                fill="none"
                                stroke={stroke}
                                strokeWidth={isRelated ? 2.1 : 1.5}
                                strokeOpacity={isRelated ? 0.98 : 0.75}
                                strokeDasharray={isDashed ? "4 3" : undefined}
                                markerEnd={marker}
                              />
                              {labelText && (
                                <g>
                                  <rect
                                    x={lx - pillW / 2}
                                    y={ly - 9}
                                    width={pillW}
                                    height={15}
                                    rx={3}
                                    fill="#0e131a"
                                    fillOpacity={0.92}
                                  />
                                  <text
                                    x={lx}
                                    y={ly + 2}
                                    textAnchor="middle"
                                    fontSize={9.5}
                                    fontFamily="ui-monospace, SFMono-Regular, Menlo, monospace"
                                    fill={
                                      tr.kind === "warn" || isBackEdge
                                        ? "#ecc89a"
                                        : tr.kind === "ok"
                                        ? "#9cd4c4"
                                        : "#cbd5e1"
                                    }
                                  >
                                    {labelText}
                                  </text>
                                </g>
                              )}
                            </g>
                          );
                        });

                        return (
                          <>
                            {busElements}
                            {regularElements}
                          </>
                        );
                      })()}

                      {/* State Nodes */}
                      {xrayData.fsm.states.map((st) => {
                        const pos = fsmLayout.positions[st.name];
                        if (!pos) return null;
                        const isSel = activeFsmState?.name === st.name;
                        const stroke = isSel
                          ? "#7cc4fa"
                          : pos.isError
                          ? "#c9858d"
                          : pos.isSuccess
                          ? "#69ad99"
                          : "#334155";
                        const maxTitle = pos.isError ? 14 : 18;
                        const maxSub = pos.isError ? 13 : 20;
                        return (
                          <g
                            key={st.name}
                            transform={`translate(${pos.x}, ${pos.y})`}
                            onClick={() => setSelectedStateName(st.name)}
                            className="cursor-pointer"
                          >
                            <rect
                              width={pos.w}
                              height={pos.h}
                              rx={8}
                              fill={isSel ? "#1b283b" : "#141b26"}
                              stroke={stroke}
                              strokeWidth={isSel ? 2.2 : 1.4}
                            />
                            <text
                              x={10}
                              y={20}
                              fontSize={11}
                              fontWeight={700}
                              fontFamily="ui-monospace, SFMono-Regular, Menlo, monospace"
                              fill={pos.isError ? "#f0b4bc" : "#e2e8f0"}
                            >
                              {shortStateName(st.name).slice(0, maxTitle)}
                            </text>
                            <text
                              x={pos.w - 8}
                              y={19}
                              textAnchor="end"
                              fontSize={9}
                              fontFamily="ui-monospace, SFMono-Regular, Menlo, monospace"
                              fill="#64748b"
                            >
                              L{st.lineStart}
                            </text>
                            <text x={10} y={40} fontSize={10} fill="#94a3b8">
                              {truncateText(st.summary, maxSub)}
                            </text>
                          </g>
                        );
                      })}
                    </svg>
                  </div>
                </div>

                {/* Selected FSM State Coarse Inspector */}
                {activeFsmState && (
                  <div className="rounded-lg border border-[#7cc4fa]/40 bg-[#0e131a] p-3 space-y-2.5">
                    <div className="flex items-start justify-between gap-2 border-b border-slate-300/10 pb-2">
                      <div className="min-w-0">
                        <div className="font-mono text-xs font-bold text-[#b8e1ff]">
                          {activeFsmState.name}
                        </div>
                        <div className="mt-0.5 text-[11px] leading-relaxed text-slate-300">
                          {activeFsmState.summary}
                        </div>
                      </div>
                      <button
                        type="button"
                        onClick={() => jumpToLine(xrayData.absPath, activeFsmState.lineStart)}
                        className="shrink-0 inline-flex items-center gap-0.5 rounded border border-[#7cc4fa]/40 bg-[#7cc4fa]/12 px-2 py-0.5 font-mono text-[10px] text-[#b8e1ff] hover:bg-[#7cc4fa]/22 cursor-pointer"
                      >
                        L{activeFsmState.lineStart} <ExternalLink className="h-2.5 w-2.5" />
                      </button>
                    </div>

                    {(activeFsmState.varsRead.length > 0 || activeFsmState.varsWrite.length > 0) && (
                      <div className="space-y-1">
                        <div className="text-[10px] font-semibold text-slate-400">涉及变量（粗粒度）</div>
                        <div className="flex flex-wrap gap-1">
                          {activeFsmState.varsRead.map((v) => (
                            <span
                              key={`r-${v}`}
                              className="rounded border border-[#7cc4fa]/30 bg-[#7cc4fa]/10 px-1.5 py-0.5 font-mono text-[10px] text-[#b8e1ff]"
                            >
                              R: {v}
                            </span>
                          ))}
                          {activeFsmState.varsWrite.map((v) => (
                            <span
                              key={`w-${v}`}
                              className="rounded border border-[#d2a266]/35 bg-[#d2a266]/12 px-1.5 py-0.5 font-mono text-[10px] text-[#ecc89a]"
                            >
                              W: {v}
                            </span>
                          ))}
                        </div>
                      </div>
                    )}

                    {activeFsmState.calls.length > 0 && (
                      <div className="space-y-1">
                        <div className="text-[10px] font-semibold text-slate-400">关键调用</div>
                        <div className="flex flex-wrap gap-1">
                          {activeFsmState.calls.map((c) => (
                            <span
                              key={c}
                              className="rounded border border-[#69ad99]/35 bg-[#69ad99]/12 px-1.5 py-0.5 font-mono text-[10px] text-[#9cd4c4]"
                            >
                              {c}
                            </span>
                          ))}
                        </div>
                      </div>
                    )}

                    {activeFsmState.comments.length > 0 && (
                      <div className="rounded border border-slate-300/10 bg-[#141b26] p-2 text-[11px] text-sky-200/90">
                        💬 {activeFsmState.comments.join(" · ")}
                      </div>
                    )}

                    {activeFsmState.transitions.length > 0 && (
                      <div className="space-y-1">
                        <div className="text-[10px] font-semibold text-slate-400">状态流向</div>
                        {activeFsmState.transitions.map((t, idx) => (
                          <div
                            key={idx}
                            onClick={() => setSelectedStateName(t.to)}
                            className="flex items-center justify-between gap-2 rounded border border-slate-300/10 bg-[#141b26] px-2 py-1 hover:border-[#7cc4fa]/45 cursor-pointer"
                          >
                            <span className="truncate text-[10px] text-slate-300">
                              {t.viaLabel ? `[${t.viaLabel}] ` : ""}
                              {t.cond}
                            </span>
                            <span
                              className={`shrink-0 inline-flex items-center gap-0.5 font-mono text-[10px] font-semibold ${
                                t.kind === "err"
                                  ? "text-[#f0b4bc]"
                                  : t.kind === "warn"
                                  ? "text-[#ecc89a]"
                                  : t.kind === "ok"
                                  ? "text-[#9cd4c4]"
                                  : "text-[#9fd4ff]"
                              }`}
                            >
                              <ArrowRight className="h-3 w-3" />
                              {shortStateName(t.to)}
                            </span>
                          </div>
                        ))}
                      </div>
                    )}
                  </div>
                )}
              </>
            ) : (
              /* CASE B: NON-FSM ADAPTIVE STEP / LOOP / GUARD FLOW */
              <>
                <div className="space-y-2">
                  {xrayData.steps.map((st, idx) => {
                    const isSel = idx === selectedStepIdx;
                    const isLoopStart = st.kind === "loop";
                    const isLoopItem = st.kind === "loop_item";
                    return (
                      <React.Fragment key={st.id}>
                        <div
                          onClick={() => setSelectedStepIdx(idx)}
                          className={`rounded-lg border p-2.5 cursor-pointer transition-colors space-y-1.5 ${
                            isLoopStart
                              ? "border-dashed border-[#69ad99]/65 bg-[#69ad99]/8"
                              : isLoopItem
                              ? "ml-3 border-l-2 border-l-[#69ad99] border-slate-300/12 bg-[#141b26]"
                              : isSel
                              ? "border-[#7cc4fa]/70 bg-[#192436]"
                              : "border-slate-300/12 bg-[#0e131a] hover:border-slate-300/30"
                          }`}
                        >
                          {st.loopCond && (
                            <div className="font-mono text-[10px] font-semibold text-[#9cd4c4]">
                              🔁 {st.loopCond}
                            </div>
                          )}
                          <div className="flex items-center justify-between gap-2">
                            <span className="font-semibold text-[11px] text-slate-100">
                              {st.title}
                            </span>
                            <button
                              type="button"
                              onClick={(e) => {
                                e.stopPropagation();
                                jumpToLine(xrayData.absPath, st.lineStart);
                              }}
                              className="shrink-0 font-mono text-[10px] text-[#7cc4fa] hover:underline cursor-pointer"
                            >
                              L{st.lineStart}-L{st.lineEnd}
                            </button>
                          </div>
                          <div className="text-[11px] leading-relaxed text-slate-300/90">
                            {st.brief}
                          </div>

                          {(st.varsWrite.length > 0 || st.varsRead.length > 0 || st.calls.length > 0) && (
                            <div className="flex flex-wrap gap-1 pt-0.5">
                              {st.varsWrite.slice(0, 3).map((v) => (
                                <span
                                  key={`w-${v}`}
                                  className="rounded border border-[#d2a266]/35 bg-[#d2a266]/12 px-1.5 py-0.5 font-mono text-[10px] text-[#ecc89a]"
                                >
                                  W: {v}
                                </span>
                              ))}
                              {st.varsRead.slice(0, 2).map((v) => (
                                <span
                                  key={`r-${v}`}
                                  className="rounded border border-[#7cc4fa]/30 bg-[#7cc4fa]/10 px-1.5 py-0.5 font-mono text-[10px] text-[#b8e1ff]"
                                >
                                  R: {v}
                                </span>
                              ))}
                              {st.calls.slice(0, 2).map((c) => (
                                <span
                                  key={c}
                                  className="rounded border border-[#69ad99]/35 bg-[#69ad99]/12 px-1.5 py-0.5 font-mono text-[10px] text-[#9cd4c4]"
                                >
                                  {c}
                                </span>
                              ))}
                            </div>
                          )}

                          {st.guards.map((g, gi) => (
                            <div
                              key={gi}
                              onClick={(e) => {
                                e.stopPropagation();
                                jumpToLine(xrayData.absPath, g.line);
                              }}
                              className="rounded border border-[#c9858d]/40 bg-[#c9858d]/12 px-2 py-1 font-mono text-[10px] text-[#f0b4bc] hover:bg-[#c9858d]/20"
                            >
                              ⚠ {g.cond} → {g.exit} (L{g.line})
                            </div>
                          ))}

                          {st.okExit && (
                            <div className="rounded border border-[#69ad99]/40 bg-[#69ad99]/12 px-2 py-1 font-mono text-[10px] text-[#9cd4c4]">
                              ✓ {st.okExit}
                            </div>
                          )}

                          {st.comments.length > 0 && (
                            <div className="text-[10px] text-sky-300/85">
                              💬 {st.comments[0]}
                            </div>
                          )}
                        </div>
                        {idx < xrayData.steps.length - 1 && (
                          <div className="text-center text-[10px] text-slate-500 leading-none">↓</div>
                        )}
                      </React.Fragment>
                    );
                  })}
                </div>

                {/* Selected Step Full Detail Card */}
                {activeStep && (
                  <div className="rounded-lg border border-[#7cc4fa]/35 bg-[#141b26] p-2.5 space-y-1.5">
                    <div className="flex items-center justify-between">
                      <span className="font-semibold text-[11px] text-[#b8e1ff]">
                        当前选中：{activeStep.title}
                      </span>
                      <button
                        type="button"
                        onClick={() => jumpToLine(xrayData.absPath, activeStep.lineStart)}
                        className="font-mono text-[10px] text-[#7cc4fa] hover:underline cursor-pointer"
                      >
                        跳转 L{activeStep.lineStart} ↗
                      </button>
                    </div>
                    {activeStep.comments.length > 0 && (
                      <div className="text-[11px] text-sky-200/90">
                        💬 {activeStep.comments.join(" · ")}
                      </div>
                    )}
                    {activeStep.calls.length > 0 && (
                      <div className="text-[10px] text-slate-300">
                        全部调用：<span className="font-mono text-[#9cd4c4]">{activeStep.calls.join("、")}</span>
                      </div>
                    )}
                  </div>
                )}
              </>
            )}
          </div>
        )}

        {/* TAB 2: LOGIC SKELETON */}
        {!xrayLoading && !xrayError && xrayData && activeTab === "skeleton" && (
          <div className="space-y-2.5">
            <div className="flex items-center justify-between gap-2 rounded-lg border border-slate-300/10 bg-[#0e131a] px-2.5 py-1.5 text-[11px]">
              <span className="text-slate-400">粗粒度执行骨架</span>
              <div className="flex items-center gap-3">
                <label className="inline-flex items-center gap-1 cursor-pointer text-slate-300">
                  <input
                    type="checkbox"
                    checked={showVars}
                    onChange={(e) => setShowVars(e.target.checked)}
                    className="accent-[#7cc4fa]"
                  />
                  变量名
                </label>
                <label className="inline-flex items-center gap-1 cursor-pointer text-slate-300">
                  <input
                    type="checkbox"
                    checked={showComments}
                    onChange={(e) => setShowComments(e.target.checked)}
                    className="accent-[#7cc4fa]"
                  />
                  源码注释
                </label>
              </div>
            </div>

            {xrayData.steps.map((st) => (
              <div
                key={st.id}
                onClick={() => jumpToLine(xrayData.absPath, st.lineStart)}
                className="rounded-lg border border-slate-300/12 bg-[#0e131a] p-2.5 hover:border-[#7cc4fa]/55 cursor-pointer space-y-1.5"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="font-semibold text-[11px] text-slate-100">{st.title}</span>
                  <span className="shrink-0 font-mono text-[10px] text-[#7cc4fa]">
                    L{st.lineStart}-L{st.lineEnd}
                  </span>
                </div>
                <div className="text-[11px] leading-relaxed text-slate-300/90">{st.brief}</div>
                {showVars && (st.varsRead.length > 0 || st.varsWrite.length > 0) && (
                  <div className="flex flex-wrap gap-1">
                    {st.varsWrite.map((v) => (
                      <span
                        key={`sw-${v}`}
                        className="rounded border border-[#d2a266]/35 bg-[#d2a266]/12 px-1.5 py-0.5 font-mono text-[10px] text-[#ecc89a]"
                      >
                        W: {v}
                      </span>
                    ))}
                    {st.varsRead.map((v) => (
                      <span
                        key={`sr-${v}`}
                        className="rounded border border-[#7cc4fa]/30 bg-[#7cc4fa]/10 px-1.5 py-0.5 font-mono text-[10px] text-[#b8e1ff]"
                      >
                        R: {v}
                      </span>
                    ))}
                  </div>
                )}
                {st.guards.map((g, i) => (
                  <div key={i} className="font-mono text-[10px] text-[#f0b4bc]">
                    ⚠ {g.cond} → {g.exit}
                  </div>
                ))}
                {showComments && st.comments.length > 0 && (
                  <div className="text-[10px] text-sky-300/90">💬 {st.comments.join(" · ")}</div>
                )}
              </div>
            ))}
          </div>
        )}

        {/* TAB 3: CORE VARS & EXITS */}
        {!xrayLoading && !xrayError && xrayData && activeTab === "vars" && (
          <div className="space-y-3">
            <div className="space-y-1.5">
              <div className="text-[11px] font-semibold text-[#9fd4ff]">
                核心变量画像 ({xrayData.coreVars.length})
              </div>
              {xrayData.coreVars.length === 0 ? (
                <div className="rounded border border-slate-300/10 bg-[#0e131a] p-2.5 text-slate-400">
                  未检测到核心变量
                </div>
              ) : (
                xrayData.coreVars.map((v) => (
                  <div
                    key={v.name}
                    className="rounded-lg border border-slate-300/12 bg-[#0e131a] p-2.5 space-y-1"
                  >
                    <div className="flex items-center justify-between gap-2">
                      <div className="flex items-center gap-1.5 min-w-0">
                        <span className="truncate rounded border border-[#7cc4fa]/35 bg-[#7cc4fa]/12 px-1.5 py-0.5 font-mono text-[11px] font-semibold text-[#b8e1ff]">
                          {v.name}
                        </span>
                        <span className="shrink-0 text-[10px] text-slate-300">{v.role}</span>
                      </div>
                      <span className="shrink-0 font-mono text-[10px] text-slate-400">
                        读 {v.reads} / 写 {v.writes}
                      </span>
                    </div>
                    <div className="text-[10px] text-slate-400">{v.summary}</div>
                  </div>
                ))
              )}
            </div>

            <div className="space-y-1.5">
              <div className="text-[11px] font-semibold text-[#ecc89a]">
                出口与异常汇聚标签 ({xrayData.exits.length})
              </div>
              {xrayData.exits.length === 0 ? (
                <div className="rounded border border-slate-300/10 bg-[#0e131a] p-2.5 text-slate-400">
                  函数自然执行至末尾返回
                </div>
              ) : (
                xrayData.exits.map((ex, idx) => (
                  <div
                    key={idx}
                    onClick={() => jumpToLine(xrayData.absPath, ex.line)}
                    className="rounded-lg border border-slate-300/12 bg-[#0e131a] p-2.5 hover:border-[#7cc4fa]/55 cursor-pointer space-y-1"
                  >
                    <div className="flex items-center justify-between gap-2">
                      <span
                        className={`rounded border px-1.5 py-0.5 font-mono text-[10px] font-semibold ${
                          ex.kind === "err"
                            ? "border-[#c9858d]/45 bg-[#c9858d]/12 text-[#f0b4bc]"
                            : ex.kind === "ok"
                            ? "border-[#69ad99]/45 bg-[#69ad99]/12 text-[#9cd4c4]"
                            : "border-[#d2a266]/45 bg-[#d2a266]/12 text-[#ecc89a]"
                        }`}
                      >
                        {ex.expr}
                      </span>
                      <span className="shrink-0 font-mono text-[10px] text-[#7cc4fa]">
                        L{ex.line} ↗
                      </span>
                    </div>
                    <div className="text-[10px] text-slate-400">{ex.cond}</div>
                  </div>
                ))
              )}
            </div>
          </div>
        )}
      </div>
    </div>
  );
};
