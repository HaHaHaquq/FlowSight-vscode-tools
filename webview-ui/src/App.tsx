import React, { useCallback, useEffect, useState } from "react";
import "@xyflow/react/dist/style.css";
import { FunctionXRayResponse, HostStatePayload, LspHintItem } from "./types";
import { postToHost } from "./vscodeApi";
import { LiveButterflyView } from "./components/relation/LiveButterflyView";
import { StudioView } from "./components/studio/StudioView";
import { FunctionXRayDrawer } from "./components/studio/FunctionXRayDrawer";

const INITIAL_STATE: HostStatePayload = {
  uiMode: "LIVE_BUTTERFLY",
  locked: false,
  canGoBack: false,
  canGoForward: false,
  includeBindEdges: true,
  enclosingSymbolId: null,
  matchedBy: "",
  butterfly: null,
  studio: null,
  readyInfo: null,
  isBottomDocked: false,
};

export function App() {
  const [state, setState] = useState<HostStatePayload>(INITIAL_STATE);
  const [lspHints, setLspHints] = useState<LspHintItem[]>([]);
  const [xraySymbolId, setXraySymbolId] = useState<string | null>(null);
  const [xrayData, setXrayData] = useState<FunctionXRayResponse | null>(null);
  const [xrayLoading, setXrayLoading] = useState(false);
  const [xrayError, setXrayError] = useState<string | null>(null);

  const openFunctionXRay = useCallback((symbolId: string) => {
    setXraySymbolId(symbolId);
    setXrayLoading(true);
    setXrayError(null);
    postToHost({ type: "LOAD_FUNCTION_XRAY", symbolId });
  }, []);

  const closeFunctionXRay = useCallback(() => {
    setXraySymbolId(null);
    setXrayData(null);
    setXrayLoading(false);
    setXrayError(null);
  }, []);

  useEffect(() => {
    const onMsg = (ev: MessageEvent) => {
      const msg = ev.data;
      if (!msg || typeof msg !== "object") return;
      if (msg.type === "STATE_SYNC" && msg.payload) {
        setState(msg.payload as HostStatePayload);
        setLspHints([]);
      } else if (msg.type === "LSP_HINTS") {
        if (Array.isArray(msg.lspOutgoingHints)) {
          setLspHints(msg.lspOutgoingHints as LspHintItem[]);
        }
      } else if (msg.type === "FUNCTION_XRAY_DATA") {
        setXrayData((msg.payload as FunctionXRayResponse | null) ?? null);
        setXrayError(typeof msg.error === "string" ? msg.error : null);
        setXrayLoading(false);
      }
    };
    window.addEventListener("message", onMsg);
    postToHost({ type: "WEBVIEW_READY" });
    return () => window.removeEventListener("message", onMsg);
  }, []);

  return (
    <div className="flex h-screen w-screen overflow-hidden">
      <div className="min-w-0 flex-1 h-full overflow-hidden">
        {state.uiMode === "STUDIO" ? (
          <StudioView state={state} onOpenXRay={openFunctionXRay} />
        ) : (
          <LiveButterflyView
            state={state}
            lspHints={lspHints}
            onOpenXRay={openFunctionXRay}
          />
        )}
      </div>
      {xraySymbolId && (
        <FunctionXRayDrawer
          symbolId={xraySymbolId}
          data={xrayData}
          loading={xrayLoading}
          error={xrayError}
          onClose={closeFunctionXRay}
        />
      )}
    </div>
  );
}

export default App;
