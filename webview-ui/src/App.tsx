import React, { useEffect, useState } from "react";
import "@xyflow/react/dist/style.css";
import { FunctionXRayResponse, HostStatePayload, LspHintItem } from "./types";
import { postToHost } from "./vscodeApi";
import { useChainStore } from "./chain/store/useChainStore";
import { LiveButterflyView } from "./components/relation/LiveButterflyView";
import { StudioView } from "./components/studio/StudioView";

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
        useChainStore
          .getState()
          .setFunctionXRayResult(
            (msg.payload as FunctionXRayResponse | null) ?? null,
            typeof msg.error === "string" ? msg.error : null,
            typeof msg.symbolId === "string" ? msg.symbolId : undefined
          );
      }
    };
    window.addEventListener("message", onMsg);
    postToHost({ type: "WEBVIEW_READY" });
    return () => window.removeEventListener("message", onMsg);
  }, []);

  if (state.uiMode === "STUDIO") {
    return <StudioView state={state} />;
  }

  return <LiveButterflyView state={state} lspHints={lspHints} />;
}

export default App;
