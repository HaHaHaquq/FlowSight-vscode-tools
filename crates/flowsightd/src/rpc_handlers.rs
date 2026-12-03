use flowsight_core::types::{ArchLayer, IndexProgressPayload};
use flowsight_core::WorkspaceEngine;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;

pub struct DaemonState {
    pub engine: Option<WorkspaceEngine>,
    pub indexing: bool,
}

#[derive(Clone)]
pub struct RpcTransport {
    writer: Arc<Mutex<io::BufWriter<io::Stdout>>>,
}

impl RpcTransport {
    pub fn new() -> Self {
        Self {
            writer: Arc::new(Mutex::new(io::BufWriter::new(io::stdout()))),
        }
    }

    pub fn send_message(&self, msg: &Value) {
        let body = msg.to_string();
        let header = format!("Content-Length: {}\r\n\r\n", body.len());
        if let Ok(mut w) = self.writer.lock() {
            let _ = w.write_all(header.as_bytes());
            let _ = w.write_all(body.as_bytes());
            let _ = w.flush();
        }
    }

    pub fn send_notification(&self, method: &str, params: Value) {
        self.send_message(&json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        }));
    }

    pub fn send_response(&self, id: Value, result: Value) {
        self.send_message(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": result,
        }));
    }

    pub fn send_error(&self, id: Value, code: i32, message: &str) {
        self.send_message(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {
                "code": code,
                "message": message,
            }
        }));
    }
}

pub fn handle_request(
    state: Arc<Mutex<DaemonState>>,
    transport: RpcTransport,
    id: Value,
    method: &str,
    params: Value,
) {
    match method {
        "workspace/initialize" => {
            let Some(ws_root) = params.get("workspaceRoot").and_then(|v| v.as_str()) else {
                transport.send_error(id, -32602, "Missing workspaceRoot");
                return;
            };
            let storage_dir = params
                .get("storageDir")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let preferred_target = params
                .get("preferredTarget")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let arch_bits = params
                .get("archBitsOverride")
                .and_then(|v| v.as_u64())
                .map(|v| v as u8);
            let sync_mode = params
                .get("sync")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let (model, cache_dir, summary) = WorkspaceEngine::prepare_model(
                Path::new(ws_root),
                storage_dir.as_deref(),
                preferred_target.as_deref(),
                arch_bits,
            );

            if sync_mode {
                let tr = transport.clone();
                let (engine, ready) = WorkspaceEngine::build_from_model(model, cache_dir, |prog: IndexProgressPayload| {
                    tr.send_notification("flowsight/indexProgress", serde_json::to_value(prog).unwrap_or(Value::Null));
                });
                if let Ok(mut st) = state.lock() {
                    st.engine = Some(engine);
                    st.indexing = false;
                }
                transport.send_notification(
                    "flowsight/indexReady",
                    serde_json::to_value(&ready).unwrap_or(Value::Null),
                );
                transport.send_response(
                    id,
                    json!({
                        "summary": summary,
                        "ready": ready,
                    }),
                );
            } else {
                if let Ok(mut st) = state.lock() {
                    st.indexing = true;
                }
                transport.send_response(
                    id,
                    json!({
                        "summary": summary,
                    }),
                );
                let st_bg = state.clone();
                let tr_bg = transport.clone();
                thread::spawn(move || {
                    let tr_prog = tr_bg.clone();
                    let (engine, ready) =
                        WorkspaceEngine::build_from_model(model, cache_dir, |prog| {
                            tr_prog.send_notification(
                                "flowsight/indexProgress",
                                serde_json::to_value(prog).unwrap_or(Value::Null),
                            );
                        });
                    if let Ok(mut st) = st_bg.lock() {
                        st.engine = Some(engine);
                        st.indexing = false;
                    }
                    tr_bg.send_notification(
                        "flowsight/indexReady",
                        serde_json::to_value(ready).unwrap_or(Value::Null),
                    );
                });
            }
        }
        "workspace/didChangeFile" => {
            let Some(file_path) = params.get("filePath").and_then(|v| v.as_str()) else {
                transport.send_error(id, -32602, "Missing filePath");
                return;
            };
            let content = params.get("content").and_then(|v| v.as_str());
            let mut guard = state.lock().unwrap();
            let Some(engine) = guard.engine.as_mut() else {
                transport.send_error(id, -32000, "Workspace not initialized");
                return;
            };
            match engine.did_change_file(file_path, content) {
                Ok((updated, ms)) => {
                    transport.send_response(
                        id,
                        json!({
                            "updatedSymbols": updated,
                            "elapsedMs": ms,
                        }),
                    );
                }
                Err(e) => transport.send_error(id, -32001, &e),
            }
        }
        "workspace/switchTarget" => {
            let Some(target_name) = params.get("targetName").and_then(|v| v.as_str()) else {
                transport.send_error(id, -32602, "Missing targetName");
                return;
            };
            let mut guard = state.lock().unwrap();
            let Some(engine) = guard.engine.as_mut() else {
                transport.send_error(id, -32000, "Workspace not initialized");
                return;
            };
            match engine.switch_target(target_name) {
                Ok(ready) => {
                    transport.send_notification(
                        "flowsight/indexReady",
                        serde_json::to_value(&ready).unwrap_or(Value::Null),
                    );
                    transport.send_response(id, serde_json::to_value(ready).unwrap_or(Value::Null));
                }
                Err(e) => transport.send_error(id, -32001, &e),
            }
        }
        "workspace/synthesizeCompileCommands" => {
            let out_dir = params
                .get("outputDir")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
            let guard = state.lock().unwrap();
            let Some(engine) = guard.engine.as_ref() else {
                transport.send_error(id, -32000, "Workspace not initialized");
                return;
            };
            match engine.synthesize_cdb(out_dir.as_deref()) {
                Ok(p) => transport.send_response(
                    id,
                    json!({ "compileCommandsPath": p.to_string_lossy().replace('\\', "/") }),
                ),
                Err(e) => transport.send_error(id, -32001, &e),
            }
        }
        "graph/resolveAtCursor" => {
            let Some(file_path) = params.get("filePath").and_then(|v| v.as_str()) else {
                transport.send_error(id, -32602, "Missing filePath");
                return;
            };
            let line = params.get("line1Based").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            let col = params.get("column0Based").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let mut guard = state.lock().unwrap();
            let Some(engine) = guard.engine.as_mut() else {
                transport.send_response(id, json!({ "focusSymbol": null, "matchedBy": "INDEXING" }));
                return;
            };
            let mut res = engine.resolve_at_cursor(file_path, line, col);
            if res.matched_by == "NO_FILE_INDEX" && engine.ensure_file_indexed(file_path) {
                res = engine.resolve_at_cursor(file_path, line, col);
            }
            transport.send_response(id, serde_json::to_value(res).unwrap_or(Value::Null));
        }
        "graph/getButterflySlice" => {
            let Some(center_id) = params.get("centerSymbolId").and_then(|v| v.as_str()) else {
                transport.send_error(id, -32602, "Missing centerSymbolId");
                return;
            };
            let up = params.get("upstreamDepth").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
            let down = params.get("downstreamDepth").and_then(|v| v.as_u64()).unwrap_or(2) as usize;
            let max_side = params.get("maxNodesPerSide").and_then(|v| v.as_u64()).unwrap_or(24) as usize;
            let inc_bind = params
                .get("includeBindEdges")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);

            let guard = state.lock().unwrap();
            let Some(engine) = guard.engine.as_ref() else {
                transport.send_error(id, -32000, "Workspace not initialized");
                return;
            };
            match engine.get_butterfly_slice(center_id, up, down, max_side, inc_bind) {
                Some(slice) => transport.send_response(id, serde_json::to_value(slice).unwrap_or(Value::Null)),
                None => transport.send_error(id, -32004, "Symbol not found"),
            }
        }
        "entries/list" => {
            let guard = state.lock().unwrap();
            let Some(engine) = guard.engine.as_ref() else {
                transport.send_response(id, json!({ "entries": [] }));
                return;
            };
            transport.send_response(
                id,
                json!({
                    "domainProfile": engine.model.domain_profile,
                    "sourceKind": engine.model.source_kind,
                    "entries": engine.list_entries(),
                }),
            );
        }
        "studio/getFeatureChain" => {
            let Some(root_id) = params.get("rootSymbolId").and_then(|v| v.as_str()) else {
                transport.send_error(id, -32602, "Missing rootSymbolId");
                return;
            };
            let max_depth = params.get("maxDepth").and_then(|v| v.as_u64()).unwrap_or(6) as usize;
            let overrides = parse_layer_overrides(params.get("layerOverrides"));
            let su_text = params.get("suText").and_then(|v| v.as_str());

            let guard = state.lock().unwrap();
            let Some(engine) = guard.engine.as_ref() else {
                transport.send_error(id, -32000, "Workspace not initialized");
                return;
            };
            match engine.get_feature_chain(root_id, max_depth, &overrides, su_text) {
                Ok(chain) => transport.send_response(id, serde_json::to_value(chain).unwrap_or(Value::Null)),
                Err(e) => transport.send_error(id, -32001, &e),
            }
        }
        "porting/generateBundle" => {
            let Some(root_id) = params.get("rootSymbolId").and_then(|v| v.as_str()) else {
                transport.send_error(id, -32602, "Missing rootSymbolId");
                return;
            };
            let overrides = parse_layer_overrides(params.get("layerOverrides"));
            let export_dir = params
                .get("exportDir")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);

            let guard = state.lock().unwrap();
            let Some(engine) = guard.engine.as_ref() else {
                transport.send_error(id, -32000, "Workspace not initialized");
                return;
            };
            match engine.export_porting_bundle(root_id, &overrides, export_dir.as_deref()) {
                Ok(bundle) => transport.send_response(id, serde_json::to_value(bundle).unwrap_or(Value::Null)),
                Err(e) => transport.send_error(id, -32001, &e),
            }
        }
        "studio/getFunctionXRay" => {
            let Some(symbol_id) = params.get("symbolId").and_then(|v| v.as_str()) else {
                transport.send_error(id, -32602, "Missing symbolId");
                return;
            };
            let guard = state.lock().unwrap();
            let Some(engine) = guard.engine.as_ref() else {
                transport.send_error(id, -32000, "Workspace not initialized");
                return;
            };
            match engine.get_function_xray(symbol_id) {
                Ok(xray) => transport.send_response(id, serde_json::to_value(xray).unwrap_or(Value::Null)),
                Err(e) => transport.send_error(id, -32001, &e),
            }
        }
        "codelens/getFileSummary" => {
            let Some(file_path) = params.get("filePath").and_then(|v| v.as_str()) else {
                transport.send_error(id, -32602, "Missing filePath");
                return;
            };
            let guard = state.lock().unwrap();
            let Some(engine) = guard.engine.as_ref() else {
                transport.send_response(id, json!({ "items": [] }));
                return;
            };
            let items = engine.codelens_for_file(file_path);
            transport.send_response(id, json!({ "items": items }));
        }
        "workspace/searchSymbols" => {
            let query = params.get("query").and_then(|v| v.as_str()).unwrap_or("");
            let limit = params.get("limit").and_then(|v| v.as_u64()).unwrap_or(50) as usize;
            let guard = state.lock().unwrap();
            let Some(engine) = guard.engine.as_ref() else {
                transport.send_response(id, json!({ "symbols": [] }));
                return;
            };
            let symbols = engine.search_symbols(query, limit);
            transport.send_response(id, json!({ "symbols": symbols }));
        }
        "shutdown" => {
            let engine_to_drop = state.lock().ok().and_then(|mut guard| guard.engine.take());
            if let Some(engine) = engine_to_drop {
                engine.flush_cache();
                drop(engine);
            }
            transport.send_response(id, Value::Null);
            std::process::exit(0);
        }
        _ => {
            transport.send_error(id, -32601, &format!("Method not found: {}", method));
        }
    }
}

fn parse_layer_overrides(val: Option<&Value>) -> HashMap<String, ArchLayer> {
    let mut map = HashMap::new();
    let Some(obj) = val.and_then(|v| v.as_object()) else {
        return map;
    };
    for (k, v) in obj {
        if let Some(s) = v.as_str() {
            let layer = match s {
                "APP" => Some(ArchLayer::App),
                "CORE" => Some(ArchLayer::Core),
                "CALLBACK" => Some(ArchLayer::Callback),
                "HAL" => Some(ArchLayer::Hal),
                _ => None,
            };
            if let Some(l) = layer {
                map.insert(k.clone(), l);
            }
        }
    }
    map
}
