import {
  FeatureChainResponse,
  IndexReadyPayload,
} from "../types";
import {
  CallEdgeData,
  EdgeKind,
  EdgeRelationType,
  EntryCategory,
  FeatureEntry,
  FlowStep,
  FunctionNodeData,
  GlobalVarInfo,
  ProjectAnalysis,
} from "./types/analysis";

export interface AdaptedChainWorkspace {
  project: ProjectAnalysis;
  nodeAbsPaths: Record<string, string>;
  fileAbsPaths: Record<string, string>;
}

function inferCategory(chain: FeatureChainResponse): EntryCategory {
  const root = chain.nodes.find((n) => n.id === chain.rootSymbolId);
  if (root?.isIsr) return "ISR";
  if (/main/i.test(chain.entryName)) return "MAIN_LOOP";
  if (/task|thread/i.test(chain.entryName)) return "RTOS_TASK";
  return "PUBLIC_API";
}

function mapEdgeKind(kind: string): EdgeKind {
  if (kind === "OPS_TABLE" || kind === "VIRTUAL_DISPATCH") return "OPS_TABLE";
  if (kind === "ASYNC_CALLBACK") return "ASYNC_CALLBACK";
  if (kind === "WEAK_OVERRIDE") return "WEAK_OVERRIDE";
  return "DIRECT";
}

function mapRelationType(rel: string): EdgeRelationType {
  if (rel === "BIND" || rel === "INVOKE_CB" || rel === "WEAK_HOOK") return rel;
  return "CALL";
}

function mapFlowTag(tag: string): FlowStep["tag"] {
  if (tag === "INIT" || tag === "FSM" || tag === "CALLBACK" || tag === "HAL" || tag === "WARN") {
    return tag;
  }
  return undefined;
}

/**
 * Convert flowsightd's `FeatureChainResponse` into the Studio workbench's `ProjectAnalysis`
 * so all visualizers (SmartFunctionNode, SwimlaneBandNode, InteractiveCallEdge,
 * StoryGuideView, SequenceTimelineView, WCS graphMetrics) work seamlessly inside VS Code.
 */
export function adaptFlowSightToChainProject(
  chain: FeatureChainResponse,
  readyInfo: IndexReadyPayload | null
): AdaptedChainWorkspace {
  const nodes: Record<string, FunctionNodeData> = {};
  const nodeAbsPaths: Record<string, string> = {};
  const fileAbsPaths: Record<string, string> = {};

  for (const n of chain.nodes) {
    if (n.absPath) {
      nodeAbsPaths[n.id] = n.absPath;
      if (n.file) fileAbsPaths[n.file] = n.absPath;
    }
    nodes[n.id] = {
      id: n.id,
      name: n.name,
      signature: n.signature || `${n.name}()`,
      file: n.file || "external",
      lineStart: n.lineStart || 1,
      lineEnd: n.lineEnd || n.lineStart || 1,
      layer: n.layer,
      isCallback: n.isCallback,
      isIsr: n.isIsr,
      isExternal: n.isExternal,
      hasStateMachine: n.hasStateMachine,
      stackBytes: n.stackBytes,
      localVars: (n.localVars ?? []).map((lv) => ({
        name: lv.name,
        typeStr: lv.typeStr,
        bytes: lv.bytes,
        isArray: lv.isArray,
        isVla: lv.isVla,
        isLarge: lv.isLarge,
      })),
      stackWarnings: n.stackWarnings?.length ? n.stackWarnings : undefined,
      readsGlobals: n.readsGlobals ?? [],
      writesGlobals: n.writesGlobals ?? [],
      callsHeap: n.callsHeap,
      heapApis: n.heapApis?.length ? n.heapApis : undefined,
      snippet: n.snippet || `// ${n.signature || n.name}`,
      brief: n.brief || `${n.name}() (${n.file}:${n.lineStart})`,
    };
  }

  const edges: CallEdgeData[] = chain.edges.map((e) => ({
    id: e.id,
    source: e.source,
    target: e.target,
    kind: mapEdgeKind(e.kind),
    relationType: mapRelationType(e.relationType),
    label: e.label ?? undefined,
    registeredAt: e.registeredAt ?? undefined,
    callSiteLine: e.callSiteLine ?? undefined,
    callSiteExpr: e.callSiteExpr ?? undefined,
    conditions: e.conditions?.length ? e.conditions : undefined,
  }));

  const globals: GlobalVarInfo[] = (chain.dataRelays ?? []).map((g) => ({
    name: g.name,
    typeStr: g.typeStr,
    bytes: g.bytes,
    file: g.file,
    line: g.line || 1,
    isStatic: g.isStatic,
    section: g.section === ".data" ? ".data" : ".bss",
    description: g.isCrossContext
      ? `跨上下文共享状态 (W:${g.writers.join(",")} → R:${g.readers.join(",")})`
      : `全局/静态状态 (${g.bytes}B)`,
  }));

  const entry: FeatureEntry = {
    id: chain.rootSymbolId,
    name: chain.entryName,
    displayName: `${chain.entryName}()`,
    category: inferCategory(chain),
    entryNodeId: chain.rootSymbolId,
    summary: chain.summary || `${chain.entryName}() 调用链路与移植边界分析`,
    nodeIds: chain.nodes.map((n) => n.id),
    edgeIds: edges.map((e) => e.id),
    configMacros: (chain.portingBoundary?.configMacros ?? []).map((m) => ({
      name: m.name,
      defaultVal: m.defaultVal || "1",
      file: m.file || readyInfo?.activeTarget || "Project Config",
      purpose: m.purpose || "工程构建配置宏",
    })),
    staticFlowOutline: (chain.staticFlowOutline ?? []).map((st) => ({
      id: st.id,
      stage: st.stage,
      title: st.title,
      nodeId: st.nodeId,
      detail: st.detail,
      tag: mapFlowTag(st.tag),
    })),
  };

  const project: ProjectAnalysis = {
    projectName: readyInfo?.activeTarget || chain.entryName || "FlowSight",
    archBits: 32,
    targetMcuHint: readyInfo
      ? `${readyInfo.domainProfile} · ${readyInfo.sourceKind} (${readyInfo.totalSymbols} 符号)`
      : "VS Code Workspace",
    sourceKind: "LOCAL_WORKSPACE",
    runtimeParadigm:
      chain.stackMetrics.runtimeReq === "BARE_METAL_READY"
        ? "BARE_METAL"
        : "RTOS",
    detectedMspStackBytes: chain.stackMetrics.budgetStackBytes || 1024,
    mspStackSource: chain.stackMetrics.budgetSourceLabel,
    files: {},
    fileIncludes: {},
    nodes,
    edges,
    globals,
    entries: [entry],
  };

  return { project, nodeAbsPaths, fileAbsPaths };
}
