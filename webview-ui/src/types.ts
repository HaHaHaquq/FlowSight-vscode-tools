export type DomainProfile = "EMBEDDED_MCU" | "LINUX_KERNEL" | "GENERAL_CCPP";
export type ArchLayer = "APP" | "CORE" | "CALLBACK" | "HAL";
export type EdgeKind = "DIRECT" | "OPS_TABLE" | "ASYNC_CALLBACK" | "WEAK_OVERRIDE" | "VIRTUAL_DISPATCH";
export type EdgeRelationType = "CALL" | "BIND" | "INVOKE_CB" | "WEAK_HOOK" | "VIRTUAL_CALL";

export interface LocalVarDto {
  name: string;
  typeStr: string;
  bytes: number;
  isArray: boolean;
  isVla: boolean;
  isLarge: boolean;
}

export interface SymbolNodeDto {
  id: string;
  name: string;
  qualifiedName: string;
  signature: string;
  file: string;
  absPath: string;
  lineStart: number;
  lineEnd: number;
  nameLine: number;
  nameCol: number;
  layer: ArchLayer;
  isExternal: boolean;
  isStatic: boolean;
  isWeak: boolean;
  isCallback: boolean;
  isIsr: boolean;
  hasStateMachine: boolean;
  stackBytes: number;
  frameOverheadBytes: number;
  localVars: LocalVarDto[];
  stackWarnings: string[];
  readsGlobals: string[];
  writesGlobals: string[];
  callsHeap: boolean;
  heapApis: string[];
  snippet: string;
  brief: string;
  candidates: string[];
  unexpandedIncomingCount: number;
  unexpandedOutgoingCount: number;
}

export interface RelationEdgeDto {
  id: string;
  source: string;
  target: string;
  kind: EdgeKind;
  relationType: EdgeRelationType;
  label?: string | null;
  registeredAt?: string | null;
  callSiteLine?: number | null;
  callSiteFile?: string | null;
  callSiteExpr?: string | null;
  conditions: string[];
}

export interface ButterflySliceResponse {
  center: SymbolNodeDto;
  upstreamNodes: SymbolNodeDto[];
  downstreamNodes: SymbolNodeDto[];
  edges: RelationEdgeDto[];
  totalIncoming: number;
  totalOutgoing: number;
}

export interface StackMetricsDto {
  maxStackBytes: number;
  maxDepth: number;
  criticalPathNodeIds: string[];
  criticalPathEdgeIds: string[];
  largeStackNodeIds: string[];
  recursionNodeIds: string[];
  recursionEdgeIds: string[];
  hasRecursion: boolean;
  runtimeReq: string;
  osApisUsed: string[];
  stackKind: string;
  budgetStackBytes: number;
  budgetSourceLabel: string;
  budgetUsagePercent: number;
  overflowRisk: string;
  suCalibratedCount: number;
}

export interface CoreFileItemDto {
  file: string;
  absPath: string;
  role: string;
  functionCount: number;
}

export interface HalInterfaceItemDto {
  node: SymbolNodeDto;
  calledBy: string[];
  viaKind: EdgeKind;
}

export interface ConfigMacroDto {
  name: string;
  defaultVal: string;
  file: string;
  purpose: string;
}

export interface GlobalVarDto {
  name: string;
  typeStr: string;
  bytes: number;
  file: string;
  line: number;
  isStatic: boolean;
  section: string;
  readers: string[];
  writers: string[];
  isCrossContext: boolean;
}

export interface PortingBoundaryDto {
  coreFilesToCopy: CoreFileItemDto[];
  halInterfacesToReplace: HalInterfaceItemDto[];
  globalsUsed: GlobalVarDto[];
  totalStaticRamBytes: number;
  heapCallNodeIds: string[];
  configMacros: ConfigMacroDto[];
}

export interface FlowStepDto {
  id: string;
  stage: string;
  title: string;
  nodeId: string;
  detail: string;
  tag: string;
}

export interface StateMachineTimelineDto {
  ownerFnId: string;
  ownerFnName: string;
  switchExpr: string;
  steps: { stateName: string; line: number; triggeredNodeIds: string[] }[];
}

export interface FeatureChainResponse {
  domainProfile: DomainProfile;
  rootSymbolId: string;
  entryName: string;
  summary: string;
  nodes: SymbolNodeDto[];
  edges: RelationEdgeDto[];
  stackMetrics: StackMetricsDto;
  portingBoundary: PortingBoundaryDto;
  staticFlowOutline: FlowStepDto[];
  stateMachines: StateMachineTimelineDto[];
  dataRelays: GlobalVarDto[];
}

export interface IndexReadyPayload {
  domainProfile: DomainProfile;
  sourceKind: string;
  totalFiles: number;
  totalSymbols: number;
  totalEdges: number;
  cacheHitCount: number;
  elapsedMs: number;
  activeTarget: string;
  availableTargets: string[];
  suCalibratedCount: number;
}

export interface HostStatePayload {
  uiMode: "LIVE_BUTTERFLY" | "STUDIO";
  locked: boolean;
  canGoBack: boolean;
  canGoForward: boolean;
  includeBindEdges: boolean;
  enclosingSymbolId: string | null;
  matchedBy: string;
  butterfly: ButterflySliceResponse | null;
  studio: FeatureChainResponse | null;
  readyInfo: IndexReadyPayload | null;
  isBottomDocked: boolean;
}

export interface LspHintItem {
  name: string;
  filePath: string;
  line1Based: number;
}

export interface XRayGuardDto {
  cond: string;
  exit: string;
  line: number;
}

export interface XRayStepDto {
  id: string;
  kind: "step" | "loop" | "loop_item" | "branch" | "exit" | "label_group" | string;
  title: string;
  lineStart: number;
  lineEnd: number;
  loopCond?: string | null;
  brief: string;
  varsRead: string[];
  varsWrite: string[];
  calls: string[];
  guards: XRayGuardDto[];
  comments: string[];
  okExit?: string | null;
}

export interface XRayFsmTransitionDto {
  from: string;
  to: string;
  cond: string;
  viaLabel?: string | null;
  kind: "normal" | "warn" | "err" | "ok" | string;
}

export interface XRayFsmStateDto {
  name: string;
  lineStart: number;
  lineEnd: number;
  summary: string;
  varsRead: string[];
  varsWrite: string[];
  calls: string[];
  comments: string[];
  transitions: XRayFsmTransitionDto[];
}

export interface XRayFsmDto {
  stateVar: string;
  states: XRayFsmStateDto[];
  transitions: XRayFsmTransitionDto[];
}

export interface XRayVarDto {
  name: string;
  role: string;
  reads: number;
  writes: number;
  summary: string;
}

export interface XRayExitDto {
  kind: "ok" | "err" | "warn" | "goto_label" | string;
  label: string;
  expr: string;
  line: number;
  cond: string;
}

export interface FunctionXRayResponse {
  symbolId: string;
  name: string;
  signature: string;
  file: string;
  absPath: string;
  lineStart: number;
  lineEnd: number;
  lineCount: number;
  pattern: "FSM" | "LOOP_DISPATCH" | "GUARD_PIPELINE" | "STEP_FLOW" | string;
  patternLabel: string;
  summary: string;
  badges: string[];
  preGates: XRayStepDto[];
  fsm: XRayFsmDto | null;
  steps: XRayStepDto[];
  coreVars: XRayVarDto[];
  exits: XRayExitDto[];
}
