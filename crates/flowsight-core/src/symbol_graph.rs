use crate::ast_parser::sizeof_c_type;
use crate::callback_solver::{
    is_async_trigger_primitive, is_known_async_primitive, solve_all_callbacks,
};
use crate::preprocessor::eval_const_expr;
use crate::project_db::normalize_slash;
use crate::types::{
    make_symbol_id, ArchLayer, AstDirectCall, ButterflySliceResponse, CodeLensItemDto,
    CursorResolveResponse, DomainProfile, EdgeKind, EdgeRelationType, EntryCategory,
    FeatureEntryDto, FileSymbolSummary, FuncSummary, GlobalVarSummary, LocalVarDto,
    RelationEdgeDto, ResolvedEdge, SymbolNodeDto, TypeDefSummary, WorkspaceProjectModel,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct SymbolGraph {
    pub domain_profile: DomainProfile,
    pub arch_bits: u8,
    pub root_dir: PathBuf,
    pub nodes: HashMap<String, SymbolNodeDto>,
    pub func_meta: HashMap<String, FuncSummary>,
    pub edges: HashMap<String, ResolvedEdge>,
    pub outgoing: HashMap<String, Vec<String>>,
    pub incoming: HashMap<String, Vec<String>>,
    pub file_to_symbols: HashMap<String, Vec<String>>,
    pub file_includes_resolved: HashMap<String, Vec<String>>,
    pub type_map: HashMap<String, TypeDefSummary>,
    pub const_map: HashMap<String, i64>,
    pub globals_by_name: HashMap<String, GlobalVarSummary>,
    pub var_types: HashMap<String, String>,
    pub rtos_task_stacks: HashMap<String, u32>,
    pub su_calibrated_count: usize,
    pub entries: Vec<FeatureEntryDto>,
    // Cached resolver indices enabling O(single-file) incremental graph patching
    name_to_ids: HashMap<String, Vec<String>>,
    tu_name_lookup: HashMap<(String, String), String>,
    weak_ids: HashSet<String>,
    active_sources: HashSet<String>,
    header_decls: HashMap<String, HashSet<String>>,
    next_edge_seq: usize,
}

impl SymbolGraph {
    pub fn build(
        model: &WorkspaceProjectModel,
        summaries: &HashMap<String, FileSymbolSummary>,
        su_stacks: &HashMap<String, u32>,
    ) -> Self {
        let arch_bits = model.active_target().map(|t| t.arch_bits).unwrap_or(64);
        let domain_profile = model.domain_profile;

        // 1. Merge global type definitions, constants & global variables
        let mut type_map: HashMap<String, TypeDefSummary> = HashMap::new();
        let mut const_map: HashMap<String, i64> = HashMap::new();
        let mut globals_by_name: HashMap<String, GlobalVarSummary> = HashMap::new();
        let mut var_types: HashMap<String, String> = HashMap::new();

        for s in summaries.values() {
            for (k, v) in &s.const_macros {
                const_map.entry(k.clone()).or_insert(*v);
            }
            for td in &s.type_defs {
                type_map
                    .entry(td.name.clone())
                    .and_modify(|existing| {
                        if existing.fields.is_empty() && !td.fields.is_empty() {
                            *existing = td.clone();
                        }
                    })
                    .or_insert_with(|| td.clone());
            }
            for g in &s.globals {
                if !g.base_type.is_empty() {
                    var_types
                        .entry(g.name.clone())
                        .or_insert_with(|| g.base_type.clone());
                }
                globals_by_name.entry(g.name.clone()).or_insert_with(|| g.clone());
            }
        }

        // 2. Build resolved #include graph for Header-Contract disambiguation & porting closure
        let file_includes_resolved = resolve_include_graph(model, summaries);

        // Build header declarations index: header_rel -> set of declared function names
        let mut header_decls: HashMap<String, HashSet<String>> = HashMap::new();
        for (rel, sum) in summaries {
            if sum.is_header {
                let set: HashSet<String> = sum.declarations.iter().map(|d| d.name.clone()).collect();
                header_decls.insert(rel.clone(), set);
            }
        }

        // 3. Index all functions with unique SymbolId
        let mut func_meta: HashMap<String, FuncSummary> = HashMap::new();
        let mut file_to_symbols: HashMap<String, Vec<String>> = HashMap::new();
        let mut name_to_ids: HashMap<String, Vec<String>> = HashMap::new();
        let mut tu_name_lookup: HashMap<(String, String), String> = HashMap::new();
        let mut weak_ids: HashSet<String> = HashSet::new();

        for (rel_file, sum) in summaries {
            for f in &sum.functions {
                let sid = make_symbol_id(
                    rel_file,
                    &f.name,
                    &f.qualified_name,
                    f.is_static,
                    f.class_name.as_deref(),
                    f.params.len(),
                );
                if f.is_weak {
                    weak_ids.insert(sid.clone());
                }
                tu_name_lookup.insert((rel_file.clone(), f.name.clone()), sid.clone());
                file_to_symbols
                    .entry(rel_file.clone())
                    .or_default()
                    .push(sid.clone());
                name_to_ids
                    .entry(f.name.clone())
                    .or_default()
                    .push(sid.clone());
                func_meta.insert(sid, f.clone());
            }
        }

        // Compute multi-implementation candidates for non-static functions with >1 definition
        let mut candidates_map: HashMap<String, Vec<String>> = HashMap::new();
        for ids in name_to_ids.values() {
            let ext_ids: Vec<String> = ids
                .iter()
                .filter(|id| func_meta.get(*id).map(|f| !f.is_static).unwrap_or(false))
                .cloned()
                .collect();
            if ext_ids.len() > 1 {
                for id in &ext_ids {
                    candidates_map.insert(id.clone(), ext_ids.clone());
                }
            }
        }

        // 4. Four-level scope-aware callee resolver closure
        let active_sources: HashSet<String> = model
            .active_target()
            .map(|t| {
                t.sources
                    .iter()
                    .filter_map(|p| p.strip_prefix(&model.root_dir).ok())
                    .map(normalize_slash)
                    .collect()
            })
            .unwrap_or_default();

        let func_meta_ref: HashMap<String, &FuncSummary> =
            func_meta.iter().map(|(k, v)| (k.clone(), v)).collect();

        let transitive_cache: std::cell::RefCell<HashMap<String, HashSet<String>>> =
            std::cell::RefCell::new(HashMap::new());
        let resolve_cache: std::cell::RefCell<HashMap<(String, String, Option<String>), Option<String>>> =
            std::cell::RefCell::new(HashMap::new());

        let resolve_callee = |caller_file: &str, callee_name: &str, qualifier: Option<&str>| -> Option<String> {
            // Level 1: TU-local static or same-file function (fast O(1) lookup, no allocation if absent)
            if qualifier.is_none() {
                if let Some(local_sid) = tu_name_lookup.get(&(caller_file.to_string(), callee_name.to_string())) {
                    return Some(local_sid.clone());
                }
            }

            let cache_key = (
                caller_file.to_string(),
                callee_name.to_string(),
                qualifier.map(|s| s.to_string()),
            );
            if let Some(cached) = resolve_cache.borrow().get(&cache_key) {
                return cached.clone();
            }

            let computed = (|| -> Option<String> {
                let candidates = name_to_ids.get(callee_name)?;
                let visible: Vec<&String> = candidates
                    .iter()
                    .filter(|id| {
                        let Some(fm) = func_meta_ref.get(*id) else {
                            return false;
                        };
                        if fm.is_static && fm.rel_file != caller_file {
                            return false;
                        }
                        if let Some(q) = qualifier {
                            if let Some(ref cls) = fm.class_name {
                                if cls != q && !fm.qualified_name.starts_with(q) {
                                    return false;
                                }
                            }
                        }
                        true
                    })
                    .collect();

                if visible.is_empty() {
                    return None;
                }
                if visible.len() == 1 {
                    return Some(visible[0].clone());
                }

                // Collect transitive #include headers of caller_file once per file (Level 2)
                let mut tcache = transitive_cache.borrow_mut();
                let included_headers = tcache
                    .entry(caller_file.to_string())
                    .or_insert_with(|| collect_transitive_headers(caller_file, &file_includes_resolved));

                let mut scored: Vec<(&String, i32)> = visible
                    .into_iter()
                    .map(|sid| {
                        let fm = func_meta_ref.get(sid).unwrap();
                        let mut score = 0i32;

                        if active_sources.contains(&fm.rel_file) {
                            score += 50;
                        }
                        if !fm.is_weak {
                            score += 40;
                        }
                        let cand_stem = Path::new(&fm.rel_file)
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .unwrap_or("");
                        for inc_h in included_headers.iter() {
                            if let Some(decls) = header_decls.get(inc_h) {
                                if decls.contains(callee_name) {
                                    score += 60;
                                    break;
                                }
                            }
                            let h_stem = Path::new(inc_h)
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("");
                            if !cand_stem.is_empty() && h_stem == cand_stem {
                                score += 45;
                            }
                        }
                        score += (dir_lcp_depth(caller_file, &fm.rel_file) as i32) * 15;
                        (sid, score)
                    })
                    .collect();

                scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
                scored.first().map(|(id, _)| (*id).clone())
            })();

            resolve_cache.borrow_mut().insert(cache_key, computed.clone());
            computed
        };

        // 5. Solve callbacks & async flows across MCU / Linux Kernel / C++
        let cb_res = solve_all_callbacks(summaries, &func_meta_ref, &type_map, &resolve_callee);

        // 6. Build nodes map (including real AST stack bytes & .su calibration)
        let mut nodes: HashMap<String, SymbolNodeDto> = HashMap::new();
        let mut su_calibrated_count = 0usize;

        for (sid, f) in &func_meta {
            let (local_vars, mut stack_bytes, stack_warnings) =
                compute_func_stack(f, arch_bits, domain_profile, &type_map, &const_map);

            if let Some(&exact_su) = su_stacks.get(&f.name) {
                stack_bytes = exact_su;
                su_calibrated_count += 1;
            }

            let is_isr = f.is_isr || cb_res.discovered_isr_ids.contains(sid);
            let layer = classify_layer(domain_profile, &f.rel_file, &f.name, f.is_weak, is_isr);
            let brief = synthesize_brief(f, layer, domain_profile);
            let abs_path = summaries
                .get(&f.rel_file)
                .map(|s| normalize_slash(&s.abs_path))
                .unwrap_or_else(|| normalize_slash(&model.root_dir.join(&f.rel_file)));

            let candidates = candidates_map.get(sid).cloned().unwrap_or_default();

            nodes.insert(
                sid.clone(),
                SymbolNodeDto {
                    id: sid.clone(),
                    name: f.name.clone(),
                    qualified_name: f.qualified_name.clone(),
                    signature: f.signature.clone(),
                    file: f.rel_file.clone(),
                    abs_path,
                    line_start: f.line_start,
                    line_end: f.line_end,
                    name_line: f.name_line,
                    name_col: f.name_col,
                    layer,
                    is_external: false,
                    is_static: f.is_static,
                    is_weak: f.is_weak,
                    is_callback: layer == ArchLayer::Callback,
                    is_isr,
                    has_state_machine: f.has_switch,
                    stack_bytes,
                    frame_overhead_bytes: frame_overhead(arch_bits, is_isr),
                    local_vars,
                    stack_warnings,
                    reads_globals: f.reads_globals.clone(),
                    writes_globals: f.writes_globals.clone(),
                    calls_heap: !f.heap_apis.is_empty(),
                    heap_apis: f.heap_apis.clone(),
                    snippet: f.snippet.clone(),
                    brief,
                    candidates,
                    unexpanded_incoming_count: 0,
                    unexpanded_outgoing_count: 0,
                },
            );
        }

        // Insert virtual framework/IRQ trigger nodes
        for vn in cb_res.virtual_nodes {
            let abs_path = normalize_slash(&model.root_dir.join(&vn.file));
            nodes.insert(
                vn.id.clone(),
                SymbolNodeDto {
                    id: vn.id,
                    name: vn.name,
                    qualified_name: String::new(),
                    signature: vn.signature,
                    file: vn.file,
                    abs_path,
                    line_start: 1,
                    line_end: 1,
                    name_line: 1,
                    name_col: 0,
                    layer: ArchLayer::Callback,
                    is_external: true,
                    is_static: false,
                    is_weak: false,
                    is_callback: vn.is_callback,
                    is_isr: vn.is_isr,
                    has_state_machine: false,
                    stack_bytes: 0,
                    frame_overhead_bytes: 0,
                    local_vars: Vec::new(),
                    stack_warnings: Vec::new(),
                    reads_globals: Vec::new(),
                    writes_globals: Vec::new(),
                    calls_heap: false,
                    heap_apis: Vec::new(),
                    snippet: String::new(),
                    brief: vn.brief,
                    candidates: Vec::new(),
                    unexpanded_incoming_count: 0,
                    unexpanded_outgoing_count: 0,
                },
            );
        }

        // 7. Build edges (Direct calls + external HAL/Kernel boundary nodes + solved callbacks)
        let mut edges: HashMap<String, ResolvedEdge> = HashMap::new();
        let mut outgoing: HashMap<String, Vec<String>> = HashMap::new();
        let mut incoming: HashMap<String, Vec<String>> = HashMap::new();
        let mut seen_edge_keys: HashSet<(String, String, u8)> = HashSet::new();
        let mut edge_seq = 1usize;
        let mut pending_edges: Vec<(
            String,
            String,
            EdgeKind,
            EdgeRelationType,
            Option<String>,
            Option<String>,
            Option<usize>,
            Option<String>,
            Option<String>,
            Vec<String>,
        )> = Vec::new();

        // Direct calls sorted by call_site_line
        let mut sorted_funcs: Vec<(&String, &FuncSummary)> = func_meta.iter().collect();
        sorted_funcs.sort_by(|a, b| a.0.cmp(b.0));

        for (caller_id, f) in sorted_funcs {
            for call in &f.direct_calls {
                if let Some(callee_id) =
                    resolve_callee(&f.rel_file, &call.callee, call.qualifier.as_deref())
                {
                    let is_wk = weak_ids.contains(&callee_id)
                        || func_meta
                            .get(&callee_id)
                            .map(|cf| cf.is_weak)
                            .unwrap_or(false);
                    pending_edges.push((
                        caller_id.clone(),
                        callee_id,
                        if is_wk {
                            EdgeKind::WeakOverride
                        } else {
                            EdgeKind::Direct
                        },
                        if is_wk {
                            EdgeRelationType::WeakHook
                        } else {
                            EdgeRelationType::Call
                        },
                        if is_wk {
                            Some("__weak 回调".to_string())
                        } else {
                            None
                        },
                        None,
                        Some(call.line),
                        Some(f.rel_file.clone()),
                        Some(call.expr.clone()),
                        call.conditions.clone(),
                    ));
                } else if is_boundary_external_api(&call.callee, domain_profile) {
                    let ext_id = format!("ext_api:{}", call.callee);
                    if !nodes.contains_key(&ext_id) {
                        nodes.insert(
                            ext_id.clone(),
                            SymbolNodeDto {
                                id: ext_id.clone(),
                                name: call.callee.clone(),
                                qualified_name: call.callee.clone(),
                                signature: format!("/* External Boundary */ {}(...)", call.callee),
                                file: external_boundary_file(domain_profile, &call.callee),
                                abs_path: String::new(),
                                line_start: 1,
                                line_end: 1,
                                name_line: 1,
                                name_col: 0,
                                layer: ArchLayer::Hal,
                                is_external: true,
                                is_static: false,
                                is_weak: false,
                                is_callback: false,
                                is_isr: false,
                                has_state_machine: false,
                                stack_bytes: if arch_bits == 64 { 32 } else { 16 },
                                frame_overhead_bytes: 16,
                                local_vars: Vec::new(),
                                stack_warnings: Vec::new(),
                                reads_globals: Vec::new(),
                                writes_globals: Vec::new(),
                                calls_heap: crate::types::is_heap_api(&call.callee),
                                heap_apis: if crate::types::is_heap_api(&call.callee) {
                                    vec![call.callee.clone()]
                                } else {
                                    Vec::new()
                                },
                                snippet: format!("/* External Hardware/OS/Kernel API */\n{};", call.expr),
                                brief: format!("外部底层边界接口 {}()", call.callee),
                                candidates: Vec::new(),
                                unexpanded_incoming_count: 0,
                                unexpanded_outgoing_count: 0,
                            },
                        );
                    }
                    pending_edges.push((
                        caller_id.clone(),
                        ext_id,
                        EdgeKind::Direct,
                        EdgeRelationType::Call,
                        None,
                        None,
                        Some(call.line),
                        Some(f.rel_file.clone()),
                        Some(call.expr.clone()),
                        call.conditions.clone(),
                    ));
                }
            }
        }

        // Add solved callback / ops / workqueue / virtual edges
        for ce in cb_res.edges {
            pending_edges.push((
                ce.source_id,
                ce.target_id,
                ce.kind,
                ce.relation_type,
                Some(ce.label),
                ce.registered_at,
                ce.call_site_line,
                ce.call_site_file,
                ce.call_site_expr,
                ce.conditions,
            ));
        }

        for (src, tgt, kind, rel_type, label, registered_at, line, file, expr, conditions) in
            pending_edges
        {
            if src == tgt || !nodes.contains_key(&src) || !nodes.contains_key(&tgt) {
                continue;
            }
            let rt_code = match rel_type {
                EdgeRelationType::Call => 0,
                EdgeRelationType::Bind => 1,
                EdgeRelationType::InvokeCb => 2,
                EdgeRelationType::WeakHook => 3,
                EdgeRelationType::VirtualCall => 4,
            };
            if !seen_edge_keys.insert((src.clone(), tgt.clone(), rt_code)) {
                continue;
            }
            let eid = format!("e_fs_{}", edge_seq);
            edge_seq += 1;
            outgoing.entry(src.clone()).or_default().push(eid.clone());
            incoming.entry(tgt.clone()).or_default().push(eid.clone());
            edges.insert(
                eid.clone(),
                ResolvedEdge {
                    id: eid,
                    source: src,
                    target: tgt,
                    kind,
                    relation_type: rel_type,
                    label,
                    registered_at,
                    call_site_line: line,
                    call_site_file: file,
                    call_site_expr: expr,
                    conditions,
                },
            );
        }

        // Sort outgoing edges strictly by call_site_line so graph layout matches code reading order!
        for eids in outgoing.values_mut() {
            eids.sort_by_key(|eid| {
                edges
                    .get(eid)
                    .and_then(|e| e.call_site_line)
                    .unwrap_or(usize::MAX)
            });
        }

        // Populate unexpanded counts on nodes
        for (sid, node) in &mut nodes {
            node.unexpanded_incoming_count = incoming.get(sid).map(|v| v.len()).unwrap_or(0);
            node.unexpanded_outgoing_count = outgoing.get(sid).map(|v| v.len()).unwrap_or(0);
        }

        let mut graph = Self {
            domain_profile,
            arch_bits,
            root_dir: model.root_dir.clone(),
            nodes,
            func_meta,
            edges,
            outgoing,
            incoming,
            file_to_symbols,
            file_includes_resolved,
            type_map,
            const_map,
            globals_by_name,
            var_types,
            rtos_task_stacks: cb_res.rtos_task_stacks,
            su_calibrated_count,
            entries: Vec::new(),
            name_to_ids,
            tu_name_lookup,
            weak_ids,
            active_sources,
            header_decls,
            next_edge_seq: edge_seq,
        };

        graph.entries = graph.discover_entries(summaries);
        graph
    }

    /// Fast-path single-file incremental graph patch for `.c/.cpp` body edits whose global
    /// interface (exported symbols, types, macros, globals, includes, and callback bindings)
    /// did not change. Returns `true` when patched in-place (`O(functions in 1 file)`), or
    /// `false` if a full `SymbolGraph::build` is required.
    pub fn try_patch_single_file(
        &mut self,
        rel_file: &str,
        old_sum: &FileSymbolSummary,
        new_sum: &FileSymbolSummary,
        su_stacks: &HashMap<String, u32>,
        all_summaries: &HashMap<String, FileSymbolSummary>,
    ) -> bool {
        if old_sum.is_header || new_sum.is_header {
            return false;
        }
        if old_sum.includes != new_sum.includes
            || old_sum.const_macros != new_sum.const_macros
            || old_sum.type_defs != new_sum.type_defs
            || old_sum.globals != new_sum.globals
            || old_sum.declarations != new_sum.declarations
            || old_sum.top_level_macros != new_sum.top_level_macros
        {
            return false;
        }

        fn build_fn_map<'a>(
            rel_file: &str,
            funcs: &'a [FuncSummary],
        ) -> HashMap<String, &'a FuncSummary> {
            let mut map = HashMap::with_capacity(funcs.len());
            for f in funcs {
                let sid = make_symbol_id(
                    rel_file,
                    &f.name,
                    &f.qualified_name,
                    f.is_static,
                    f.class_name.as_deref(),
                    f.params.len(),
                );
                map.insert(sid, f);
            }
            map
        }

        let old_fns = build_fn_map(rel_file, &old_sum.functions);
        let new_fns = build_fn_map(rel_file, &new_sum.functions);
        if old_fns.len() != new_fns.len() {
            return false;
        }

        for (sid, old_f) in &old_fns {
            let Some(new_f) = new_fns.get(sid) else {
                return false;
            };
            if !self.nodes.contains_key(sid) {
                return false;
            }
            if old_f.name != new_f.name
                || old_f.qualified_name != new_f.qualified_name
                || old_f.class_name != new_f.class_name
                || old_f.is_static != new_f.is_static
                || old_f.is_weak != new_f.is_weak
                || old_f.is_isr != new_f.is_isr
                || old_f.is_virtual != new_f.is_virtual
                || old_f.is_override != new_f.is_override
                || old_f.initcall_kind != new_f.initcall_kind
                || old_f.params != new_f.params
                || old_f.indirect_calls != new_f.indirect_calls
                || old_f.slot_writes != new_f.slot_writes
                || old_f.slot_copies != new_f.slot_copies
                || old_f.param_forwards != new_f.param_forwards
            {
                return false;
            }
            if extract_callback_relevant_calls(&old_f.direct_calls, &self.name_to_ids)
                != extract_callback_relevant_calls(&new_f.direct_calls, &self.name_to_ids)
            {
                return false;
            }
        }

        // Snapshot old direct-call targets so we know whether `entries` reachability changed
        let mut old_direct_targets: HashSet<(String, String)> = HashSet::new();
        let mut new_direct_targets: HashSet<(String, String)> = HashSet::new();

        // Precompute transitive headers once for `rel_file`
        let included_headers = collect_transitive_headers(rel_file, &self.file_includes_resolved);
        let abs_path_str = normalize_slash(&new_sum.abs_path);

        // 1. Update `func_meta` and `nodes` for this file
        let mut sorted_sids: Vec<String> = new_fns.keys().cloned().collect();
        sorted_sids.sort();

        for sid in &sorted_sids {
            let f = new_fns[sid];
            self.func_meta.insert(sid.clone(), f.clone());

            let (local_vars, mut stack_bytes, stack_warnings) = compute_func_stack(
                f,
                self.arch_bits,
                self.domain_profile,
                &self.type_map,
                &self.const_map,
            );
            if let Some(&exact_su) = su_stacks.get(&f.name) {
                stack_bytes = exact_su;
            }

            if let Some(node) = self.nodes.get_mut(sid) {
                let is_isr = node.is_isr || f.is_isr;
                let layer =
                    classify_layer(self.domain_profile, &f.rel_file, &f.name, f.is_weak, is_isr);
                let brief = synthesize_brief(f, layer, self.domain_profile);
                node.signature = f.signature.clone();
                node.abs_path = abs_path_str.clone();
                node.line_start = f.line_start;
                node.line_end = f.line_end;
                node.name_line = f.name_line;
                node.name_col = f.name_col;
                node.layer = layer;
                node.is_callback = layer == ArchLayer::Callback;
                node.is_isr = is_isr;
                node.has_state_machine = f.has_switch;
                node.stack_bytes = stack_bytes;
                node.frame_overhead_bytes = frame_overhead(self.arch_bits, is_isr);
                node.local_vars = local_vars;
                node.stack_warnings = stack_warnings;
                node.reads_globals = f.reads_globals.clone();
                node.writes_globals = f.writes_globals.clone();
                node.calls_heap = !f.heap_apis.is_empty();
                node.heap_apis = f.heap_apis.clone();
                node.snippet = f.snippet.clone();
                node.brief = brief;
            }
        }

        // 2. Remove existing Direct/WeakHook outgoing edges for functions in this file
        let mut touched_targets: HashSet<String> = HashSet::new();
        for sid in &sorted_sids {
            let mut kept_eids: Vec<String> = Vec::new();
            let mut removed_eids: Vec<String> = Vec::new();
            if let Some(out_list) = self.outgoing.get(sid) {
                for eid in out_list {
                    if let Some(edge) = self.edges.get(eid) {
                        if matches!(
                            edge.relation_type,
                            EdgeRelationType::Call | EdgeRelationType::WeakHook
                        ) {
                            old_direct_targets.insert((sid.clone(), edge.target.clone()));
                            removed_eids.push(eid.clone());
                        } else {
                            kept_eids.push(eid.clone());
                        }
                    }
                }
            }
            for eid in removed_eids {
                if let Some(edge) = self.edges.remove(&eid) {
                    if let Some(inc_list) = self.incoming.get_mut(&edge.target) {
                        inc_list.retain(|x| x != &eid);
                    }
                    touched_targets.insert(edge.target);
                }
            }
            if kept_eids.is_empty() {
                self.outgoing.remove(sid);
            } else {
                self.outgoing.insert(sid.clone(), kept_eids);
            }
        }

        // 3. Re-resolve direct calls for functions in this file and insert updated edges
        for sid in &sorted_sids {
            let f = new_fns[sid];
            let mut seen_edge_keys: HashSet<(String, u8)> = HashSet::new();
            if let Some(existing) = self.outgoing.get(sid) {
                for eid in existing {
                    if let Some(e) = self.edges.get(eid) {
                        seen_edge_keys.insert((e.target.clone(), edge_relation_code(e.relation_type)));
                    }
                }
            }

            for call in &f.direct_calls {
                if let Some(callee_id) = self.resolve_callee_with_headers(
                    &f.rel_file,
                    &call.callee,
                    call.qualifier.as_deref(),
                    &included_headers,
                ) {
                    if callee_id == *sid || !self.nodes.contains_key(&callee_id) {
                        continue;
                    }
                    let is_wk = self.weak_ids.contains(&callee_id)
                        || self
                            .func_meta
                            .get(&callee_id)
                            .map(|cf| cf.is_weak)
                            .unwrap_or(false);
                    let rel_type = if is_wk {
                        EdgeRelationType::WeakHook
                    } else {
                        EdgeRelationType::Call
                    };
                    if !seen_edge_keys.insert((callee_id.clone(), edge_relation_code(rel_type))) {
                        continue;
                    }
                    let eid = format!("e_fs_{}", self.next_edge_seq);
                    self.next_edge_seq += 1;
                    self.outgoing.entry(sid.clone()).or_default().push(eid.clone());
                    self.incoming
                        .entry(callee_id.clone())
                        .or_default()
                        .push(eid.clone());
                    new_direct_targets.insert((sid.clone(), callee_id.clone()));
                    touched_targets.insert(callee_id.clone());
                    self.edges.insert(
                        eid.clone(),
                        ResolvedEdge {
                            id: eid,
                            source: sid.clone(),
                            target: callee_id,
                            kind: if is_wk {
                                EdgeKind::WeakOverride
                            } else {
                                EdgeKind::Direct
                            },
                            relation_type: rel_type,
                            label: if is_wk {
                                Some("__weak 回调".to_string())
                            } else {
                                None
                            },
                            registered_at: None,
                            call_site_line: Some(call.line),
                            call_site_file: Some(f.rel_file.clone()),
                            call_site_expr: Some(call.expr.clone()),
                            conditions: call.conditions.clone(),
                        },
                    );
                } else if is_boundary_external_api(&call.callee, self.domain_profile) {
                    let ext_id = format!("ext_api:{}", call.callee);
                    if !seen_edge_keys.insert((ext_id.clone(), edge_relation_code(EdgeRelationType::Call))) {
                        continue;
                    }
                    if !self.nodes.contains_key(&ext_id) {
                        self.nodes.insert(
                            ext_id.clone(),
                            SymbolNodeDto {
                                id: ext_id.clone(),
                                name: call.callee.clone(),
                                qualified_name: call.callee.clone(),
                                signature: format!("/* External Boundary */ {}(...)", call.callee),
                                file: external_boundary_file(self.domain_profile, &call.callee),
                                abs_path: String::new(),
                                line_start: 1,
                                line_end: 1,
                                name_line: 1,
                                name_col: 0,
                                layer: ArchLayer::Hal,
                                is_external: true,
                                is_static: false,
                                is_weak: false,
                                is_callback: false,
                                is_isr: false,
                                has_state_machine: false,
                                stack_bytes: if self.arch_bits == 64 { 32 } else { 16 },
                                frame_overhead_bytes: 16,
                                local_vars: Vec::new(),
                                stack_warnings: Vec::new(),
                                reads_globals: Vec::new(),
                                writes_globals: Vec::new(),
                                calls_heap: crate::types::is_heap_api(&call.callee),
                                heap_apis: if crate::types::is_heap_api(&call.callee) {
                                    vec![call.callee.clone()]
                                } else {
                                    Vec::new()
                                },
                                snippet: format!("/* External Hardware/OS/Kernel API */\n{};", call.expr),
                                brief: format!("外部底层边界接口 {}()", call.callee),
                                candidates: Vec::new(),
                                unexpanded_incoming_count: 0,
                                unexpanded_outgoing_count: 0,
                            },
                        );
                    }
                    let eid = format!("e_fs_{}", self.next_edge_seq);
                    self.next_edge_seq += 1;
                    self.outgoing.entry(sid.clone()).or_default().push(eid.clone());
                    self.incoming
                        .entry(ext_id.clone())
                        .or_default()
                        .push(eid.clone());
                    new_direct_targets.insert((sid.clone(), ext_id.clone()));
                    touched_targets.insert(ext_id.clone());
                    self.edges.insert(
                        eid.clone(),
                        ResolvedEdge {
                            id: eid,
                            source: sid.clone(),
                            target: ext_id,
                            kind: EdgeKind::Direct,
                            relation_type: EdgeRelationType::Call,
                            label: None,
                            registered_at: None,
                            call_site_line: Some(call.line),
                            call_site_file: Some(f.rel_file.clone()),
                            call_site_expr: Some(call.expr.clone()),
                            conditions: call.conditions.clone(),
                        },
                    );
                }
            }

            if let Some(eids) = self.outgoing.get_mut(sid) {
                eids.sort_by_key(|eid| {
                    self.edges
                        .get(eid)
                        .and_then(|e| e.call_site_line)
                        .unwrap_or(usize::MAX)
                });
            }
            if let Some(node) = self.nodes.get_mut(sid) {
                node.unexpanded_outgoing_count =
                    self.outgoing.get(sid).map(|v| v.len()).unwrap_or(0);
            }
        }

        // 4. Refresh unexpanded_incoming_count & prune now-orphan `ext_api:*` boundary nodes
        for tid in touched_targets {
            let inc_len = self.incoming.get(&tid).map(|v| v.len()).unwrap_or(0);
            if inc_len == 0 && tid.starts_with("ext_api:") {
                self.incoming.remove(&tid);
                self.nodes.remove(&tid);
            } else if let Some(node) = self.nodes.get_mut(&tid) {
                node.unexpanded_incoming_count = inc_len;
            }
        }

        // 5. Refresh feature entries if call-graph topology changed; otherwise keep line/summary fresh
        if old_direct_targets != new_direct_targets {
            self.entries = self.discover_entries(all_summaries);
        } else {
            for entry in &mut self.entries {
                if let Some(node) = self.nodes.get(&entry.entry_node_id) {
                    entry.line_start = node.line_start;
                    entry.summary = node.brief.clone();
                }
            }
        }

        true
    }

    fn resolve_callee_with_headers(
        &self,
        caller_file: &str,
        callee_name: &str,
        qualifier: Option<&str>,
        included_headers: &HashSet<String>,
    ) -> Option<String> {
        if qualifier.is_none() {
            if let Some(local_sid) = self
                .tu_name_lookup
                .get(&(caller_file.to_string(), callee_name.to_string()))
            {
                return Some(local_sid.clone());
            }
        }
        let candidates = self.name_to_ids.get(callee_name)?;
        let visible: Vec<&String> = candidates
            .iter()
            .filter(|id| {
                let Some(fm) = self.func_meta.get(*id) else {
                    return false;
                };
                if fm.is_static && fm.rel_file != caller_file {
                    return false;
                }
                if let Some(q) = qualifier {
                    if let Some(ref cls) = fm.class_name {
                        if cls != q && !fm.qualified_name.starts_with(q) {
                            return false;
                        }
                    }
                }
                true
            })
            .collect();

        if visible.is_empty() {
            return None;
        }
        if visible.len() == 1 {
            return Some(visible[0].clone());
        }

        let mut scored: Vec<(&String, i32)> = visible
            .into_iter()
            .map(|sid| {
                let fm = self.func_meta.get(sid).unwrap();
                let mut score = 0i32;

                if self.active_sources.contains(&fm.rel_file) {
                    score += 50;
                }
                if !fm.is_weak {
                    score += 40;
                }
                let cand_stem = Path::new(&fm.rel_file)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                for inc_h in included_headers.iter() {
                    if let Some(decls) = self.header_decls.get(inc_h) {
                        if decls.contains(callee_name) {
                            score += 60;
                            break;
                        }
                    }
                    let h_stem = Path::new(inc_h)
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("");
                    if !cand_stem.is_empty() && h_stem == cand_stem {
                        score += 45;
                    }
                }
                score += (dir_lcp_depth(caller_file, &fm.rel_file) as i32) * 15;
                (sid, score)
            })
            .collect();

        scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
        scored.first().map(|(id, _)| (*id).clone())
    }

    /// Resolve cursor position `(filePath, line1Based, col0Based)` into the most relevant focus symbol
    /// (call-site target if cursor is on a function call or callback reference, else enclosing function).
    pub fn resolve_at_cursor(
        &self,
        abs_or_rel_file: &str,
        line_1based: usize,
        col_0based: usize,
    ) -> CursorResolveResponse {
        let rel = self.to_rel_path(abs_or_rel_file);
        let Some(sym_ids) = self.file_to_symbols.get(&rel) else {
            return CursorResolveResponse {
                focus_symbol: None,
                enclosing_symbol: None,
                matched_by: "NO_FILE_INDEX".to_string(),
            };
        };

        // Find enclosing function
        let mut enclosing_id: Option<&String> = None;
        for sid in sym_ids {
            if let Some(fm) = self.func_meta.get(sid) {
                if line_1based >= fm.line_start && line_1based <= fm.line_end {
                    enclosing_id = Some(sid);
                    break;
                }
            }
        }

        let Some(enc_sid) = enclosing_id else {
            return CursorResolveResponse {
                focus_symbol: None,
                enclosing_symbol: None,
                matched_by: "OUTSIDE_FUNCTION".to_string(),
            };
        };

        let enclosing_dto = self.nodes.get(enc_sid).cloned();

        // Check outgoing edges from enclosing function whose call_site_line == line_1based
        if let Some(out_eids) = self.outgoing.get(enc_sid) {
            let line_edges: Vec<&ResolvedEdge> = out_eids
                .iter()
                .filter_map(|eid| self.edges.get(eid))
                .filter(|e| e.call_site_line == Some(line_1based))
                .collect();

            if !line_edges.is_empty() {
                // If cursor is on function definition header line itself, focus on enclosing function
                if let Some(fm) = self.func_meta.get(enc_sid) {
                    if line_1based == fm.line_start || line_1based == fm.name_line {
                        return CursorResolveResponse {
                            focus_symbol: enclosing_dto,
                            enclosing_symbol: None,
                            matched_by: "FUNCTION_HEADER".to_string(),
                        };
                    }
                }

                // Match closest call column if available from AST
                let mut best_edge = line_edges[0];
                if let Some(fm) = self.func_meta.get(enc_sid) {
                    let mut best_dist = usize::MAX;
                    for e in &line_edges {
                        let target_name = self
                            .nodes
                            .get(&e.target)
                            .map(|n| n.name.as_str())
                            .unwrap_or("");
                        for dc in &fm.direct_calls {
                            if dc.line == line_1based && dc.callee == target_name {
                                let end_col = dc.col + dc.callee.len();
                                let dist = if col_0based >= dc.col && col_0based <= end_col {
                                    0
                                } else {
                                    col_0based.abs_diff(dc.col)
                                };
                                if dist < best_dist {
                                    best_dist = dist;
                                    best_edge = e;
                                }
                            }
                        }
                    }
                }

                if let Some(target_dto) = self.nodes.get(&best_edge.target).cloned() {
                    return CursorResolveResponse {
                        focus_symbol: Some(target_dto),
                        enclosing_symbol: enclosing_dto,
                        matched_by: "CALL_SITE".to_string(),
                    };
                }
            }
        }

        CursorResolveResponse {
            focus_symbol: enclosing_dto,
            enclosing_symbol: None,
            matched_by: "ENCLOSING_FUNCTION".to_string(),
        }
    }

    /// Lazy bidirectional butterfly slice centered at `center_id` for Source Insight Live Relation Graph.
    pub fn get_butterfly_slice(
        &self,
        center_id: &str,
        upstream_depth: usize,
        downstream_depth: usize,
        max_nodes_per_side: usize,
        include_bind_edges: bool,
    ) -> Option<ButterflySliceResponse> {
        let center = self.nodes.get(center_id)?.clone();

        let mut upstream_ids: Vec<String> = Vec::new();
        let mut downstream_ids: Vec<String> = Vec::new();
        let mut collected_edges: Vec<RelationEdgeDto> = Vec::new();
        let mut seen_eids: HashSet<String> = HashSet::new();

        // BFS Upstream (incoming)
        let mut up_seen: HashSet<String> = HashSet::from([center_id.to_string()]);
        let mut up_q: VecDeque<(String, usize)> = VecDeque::from([(center_id.to_string(), 0)]);
        while let Some((curr, depth)) = up_q.pop_front() {
            if depth >= upstream_depth || upstream_ids.len() >= max_nodes_per_side {
                continue;
            }
            if let Some(in_eids) = self.incoming.get(&curr) {
                for eid in in_eids {
                    let Some(edge) = self.edges.get(eid) else {
                        continue;
                    };
                    if !include_bind_edges && edge.relation_type == EdgeRelationType::Bind {
                        continue;
                    }
                    if seen_eids.insert(eid.clone()) {
                        collected_edges.push(edge_to_dto(edge));
                    }
                    if up_seen.insert(edge.source.clone()) && upstream_ids.len() < max_nodes_per_side {
                        upstream_ids.push(edge.source.clone());
                        up_q.push_back((edge.source.clone(), depth + 1));
                    }
                }
            }
        }

        // BFS Downstream (outgoing, strictly preserving call_site_line order)
        let mut down_seen: HashSet<String> = HashSet::from([center_id.to_string()]);
        let mut down_q: VecDeque<(String, usize)> = VecDeque::from([(center_id.to_string(), 0)]);
        while let Some((curr, depth)) = down_q.pop_front() {
            if depth >= downstream_depth || downstream_ids.len() >= max_nodes_per_side {
                continue;
            }
            if let Some(out_eids) = self.outgoing.get(&curr) {
                for eid in out_eids {
                    let Some(edge) = self.edges.get(eid) else {
                        continue;
                    };
                    if !include_bind_edges && edge.relation_type == EdgeRelationType::Bind {
                        continue;
                    }
                    if seen_eids.insert(eid.clone()) {
                        collected_edges.push(edge_to_dto(edge));
                    }
                    if down_seen.insert(edge.target.clone())
                        && downstream_ids.len() < max_nodes_per_side
                    {
                        downstream_ids.push(edge.target.clone());
                        down_q.push_back((edge.target.clone(), depth + 1));
                    }
                }
            }
        }

        let upstream_nodes: Vec<SymbolNodeDto> = upstream_ids
            .iter()
            .filter_map(|id| self.nodes.get(id).cloned())
            .collect();
        let downstream_nodes: Vec<SymbolNodeDto> = downstream_ids
            .iter()
            .filter_map(|id| self.nodes.get(id).cloned())
            .collect();

        Some(ButterflySliceResponse {
            total_incoming: self.incoming.get(center_id).map(|v| v.len()).unwrap_or(0),
            total_outgoing: self.outgoing.get(center_id).map(|v| v.len()).unwrap_or(0),
            center,
            upstream_nodes,
            downstream_nodes,
            edges: collected_edges,
        })
    }

    pub fn codelens_for_file(&self, abs_or_rel_file: &str) -> Vec<CodeLensItemDto> {
        let rel = self.to_rel_path(abs_or_rel_file);
        let Some(sids) = self.file_to_symbols.get(&rel) else {
            return Vec::new();
        };
        let mut items = Vec::new();
        for sid in sids {
            let Some(node) = self.nodes.get(sid) else {
                continue;
            };
            let in_eids = self.incoming.get(sid);
            let out_eids = self.outgoing.get(sid);
            let mut cb_sources = Vec::new();
            if let Some(eids) = in_eids {
                for eid in eids {
                    if let Some(e) = self.edges.get(eid) {
                        if matches!(
                            e.relation_type,
                            EdgeRelationType::InvokeCb | EdgeRelationType::WeakHook
                        ) {
                            if let Some(reg) = &e.registered_at {
                                cb_sources.push(reg.clone());
                            } else if let Some(lbl) = &e.label {
                                cb_sources.push(lbl.clone());
                            }
                        }
                    }
                }
            }
            items.push(CodeLensItemDto {
                symbol_id: sid.clone(),
                name: node.name.clone(),
                line_1based: node.line_start,
                incoming_call_count: in_eids.map(|v| v.len()).unwrap_or(0),
                outgoing_call_count: out_eids.map(|v| v.len()).unwrap_or(0),
                callback_trigger_sources: cb_sources,
                self_stack_bytes: node.stack_bytes,
                stack_warning: node.stack_warnings.first().cloned(),
            });
        }
        items.sort_by_key(|i| i.line_1based);
        items
    }

    pub fn to_rel_path(&self, abs_or_rel: &str) -> String {
        let p = Path::new(abs_or_rel);
        if let Ok(canon) = std::fs::canonicalize(p) {
            if let Ok(sub) = canon.strip_prefix(&self.root_dir) {
                return normalize_slash(sub);
            }
            return normalize_slash(&canon);
        }
        if let Ok(sub) = p.strip_prefix(&self.root_dir) {
            return normalize_slash(sub);
        }
        normalize_slash(p)
    }

    fn discover_entries(&self, summaries: &HashMap<String, FileSymbolSummary>) -> Vec<FeatureEntryDto> {
        let mut out: Vec<FeatureEntryDto> = Vec::new();
        let mut seen_roots: HashSet<String> = HashSet::new();

        let count_reachable = |root_id: &str| -> usize {
            let mut seen = HashSet::from([root_id.to_string()]);
            let mut q = VecDeque::from([root_id.to_string()]);
            while let Some(c) = q.pop_front() {
                if seen.len() >= 64 {
                    break;
                }
                if let Some(eids) = self.outgoing.get(&c) {
                    for eid in eids {
                        if let Some(e) = self.edges.get(eid) {
                            if seen.insert(e.target.clone()) {
                                q.push_back(e.target.clone());
                            }
                        }
                    }
                }
            }
            seen.len()
        };

        let mut push_entry = |cat: EntryCategory,
                              sid: String,
                              display: String,
                              summary_txt: String,
                              rtos_stk: Option<u32>| {
            if !seen_roots.insert(sid.clone()) {
                return;
            }
            let Some(node) = self.nodes.get(&sid) else {
                return;
            };
            out.push(FeatureEntryDto {
                id: format!("entry_{}", sid),
                name: node.name.clone(),
                display_name: display,
                category: cat,
                entry_node_id: sid.clone(),
                summary: if summary_txt.is_empty() {
                    node.brief.clone()
                } else {
                    summary_txt
                },
                file: node.file.clone(),
                line_start: node.line_start,
                rtos_allocated_stack_bytes: rtos_stk,
                node_count: count_reachable(&sid),
            });
        };

        // 1. Main entry
        for (sid, node) in &self.nodes {
            if node.name == "main" {
                push_entry(
                    EntryCategory::MainLoop,
                    sid.clone(),
                    format!("main() — 主程序入口 ({})", node.file),
                    node.brief.clone(),
                    None,
                );
            }
        }

        // 2. Linux initcalls / EXPORT_SYMBOL / Driver Ops / File Ops
        for (sid, fm) in &self.func_meta {
            if let Some(ref ic) = fm.initcall_kind {
                push_entry(
                    EntryCategory::Initcall,
                    sid.clone(),
                    format!("{}() [{}]", fm.name, ic),
                    format!("Linux 内核/驱动初始化入口 ({})", ic),
                    None,
                );
            }
        }

        for sum in summaries.values() {
            for mc in &sum.top_level_macros {
                if mc.macro_name.starts_with("EXPORT_SYMBOL") {
                    if let Some(sym_name) = mc.args.first() {
                        if let Some(sid) = self.find_symbol_in_file(&sum.rel_file, sym_name) {
                            push_entry(
                                EntryCategory::ExportApi,
                                sid,
                                format!("{}() [EXPORT_SYMBOL]", sym_name),
                                format!("内核导出符号 ({}:{})", sum.rel_file, mc.line),
                                None,
                            );
                        }
                    }
                }
            }
            for g in &sum.globals {
                for b in &g.struct_init_bindings {
                    if let Some(sid) = self.find_symbol_by_name_near(&sum.rel_file, &b.target_fn) {
                        let low_t = g.base_type.to_ascii_lowercase();
                        let cat = if low_t.contains("file_operations") || low_t.contains("proc_ops") {
                            EntryCategory::FileOps
                        } else if low_t.contains("driver") || low_t.contains("ops") {
                            EntryCategory::DriverOps
                        } else {
                            EntryCategory::CmdTable
                        };
                        push_entry(
                            cat,
                            sid,
                            format!("{}() [{}.{}]", b.target_fn, g.name, b.field),
                            format!("挂载于 {} ({}:{})", g.type_str, sum.rel_file, b.line),
                            None,
                        );
                    }
                }
            }
        }

        // 3. RTOS Tasks & ISRs / IRQ / Workqueue
        for (sid, stk) in &self.rtos_task_stacks {
            if let Some(node) = self.nodes.get(sid) {
                push_entry(
                    EntryCategory::RtosTask,
                    sid.clone(),
                    format!("{}() [RTOS Task · {}B]", node.name, stk),
                    node.brief.clone(),
                    Some(*stk),
                );
            }
        }

        for (sid, node) in &self.nodes {
            if node.is_isr && !node.is_external {
                let cat = if self.domain_profile == DomainProfile::LinuxKernel {
                    EntryCategory::IrqWorkTimer
                } else {
                    EntryCategory::Isr
                };
                push_entry(
                    cat,
                    sid.clone(),
                    format!("{}() [中断 ISR]", node.name),
                    node.brief.clone(),
                    None,
                );
            }
        }

        // 4. High fan-out Public APIs (rank by direct out-degree first, then count reachable on top 80)
        let mut raw_cands: Vec<(String, usize)> = Vec::new();
        for (sid, n) in &self.nodes {
            if !n.is_external && !n.is_static {
                let out_deg = self.outgoing.get(sid).map(|v| v.len()).unwrap_or(0);
                if out_deg >= 2 {
                    raw_cands.push((sid.clone(), out_deg));
                }
            }
        }
        raw_cands.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let mut public_cands: Vec<(String, usize)> = raw_cands
            .into_iter()
            .take(80)
            .map(|(sid, _)| {
                let cnt = count_reachable(&sid);
                (sid, cnt)
            })
            .filter(|(_, cnt)| *cnt >= 3)
            .collect();
        public_cands.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        for (sid, _) in public_cands.into_iter().take(25) {
            if let Some(node) = self.nodes.get(&sid) {
                push_entry(
                    EntryCategory::PublicApi,
                    sid.clone(),
                    format!("{}() — {}", node.name, node.file),
                    node.brief.clone(),
                    None,
                );
            }
        }

        out
    }

    fn find_symbol_in_file(&self, rel_file: &str, name: &str) -> Option<String> {
        self.file_to_symbols
            .get(rel_file)?
            .iter()
            .find(|sid| self.nodes.get(*sid).map(|n| n.name == name).unwrap_or(false))
            .cloned()
    }

    fn find_symbol_by_name_near(&self, rel_file: &str, name: &str) -> Option<String> {
        if let Some(exact) = self.find_symbol_in_file(rel_file, name) {
            return Some(exact);
        }
        self.nodes
            .iter()
            .find(|(_, n)| !n.is_static && n.name == name)
            .map(|(id, _)| id.clone())
    }
}

pub fn edge_to_dto(e: &ResolvedEdge) -> RelationEdgeDto {
    RelationEdgeDto {
        id: e.id.clone(),
        source: e.source.clone(),
        target: e.target.clone(),
        kind: e.kind,
        relation_type: e.relation_type,
        label: e.label.clone(),
        registered_at: e.registered_at.clone(),
        call_site_line: e.call_site_line,
        call_site_file: e.call_site_file.clone(),
        call_site_expr: e.call_site_expr.clone(),
        conditions: e.conditions.clone(),
    }
}

fn edge_relation_code(rt: EdgeRelationType) -> u8 {
    match rt {
        EdgeRelationType::Call => 0,
        EdgeRelationType::Bind => 1,
        EdgeRelationType::InvokeCb => 2,
        EdgeRelationType::WeakHook => 3,
        EdgeRelationType::VirtualCall => 4,
    }
}

fn extract_callback_relevant_calls<'a>(
    calls: &'a [AstDirectCall],
    name_to_ids: &HashMap<String, Vec<String>>,
) -> Vec<&'a AstDirectCall> {
    calls
        .iter()
        .filter(|c| {
            is_known_async_primitive(&c.callee)
                || is_async_trigger_primitive(&c.callee)
                || c.args.iter().any(|arg| {
                    let cand = arg.ident.as_deref().or(arg.address_of_ident.as_deref());
                    cand.map(|ident| ident != c.callee && name_to_ids.contains_key(ident))
                        .unwrap_or(false)
                })
        })
        .collect()
}

fn lexical_join_norm(base: &Path, rel: &str) -> String {
    let mut stack: Vec<String> = Vec::new();
    let base_s = normalize_slash(base);
    let has_leading = base_s.starts_with('/');
    for seg in base_s.split('/').chain(rel.replace('\\', "/").split('/')) {
        match seg {
            "" | "." => {}
            ".." => {
                stack.pop();
            }
            other => stack.push(other.to_string()),
        }
    }
    if has_leading {
        format!("/{}", stack.join("/"))
    } else {
        stack.join("/")
    }
}

fn resolve_include_graph(
    model: &WorkspaceProjectModel,
    summaries: &HashMap<String, FileSymbolSummary>,
) -> HashMap<String, Vec<String>> {
    let mut header_by_base: HashMap<String, Vec<String>> = HashMap::new();
    let mut abs_str_to_rel: HashMap<String, String> = HashMap::with_capacity(summaries.len());
    for (rel, sum) in summaries {
        abs_str_to_rel.insert(normalize_slash(&sum.abs_path), rel.clone());
        if sum.is_header {
            if let Some(base) = Path::new(rel).file_name().and_then(|s| s.to_str()) {
                header_by_base
                    .entry(base.to_string())
                    .or_default()
                    .push(rel.clone());
            }
        }
    }

    let inc_dirs: Vec<PathBuf> = model
        .active_target()
        .map(|t| t.include_dirs.clone())
        .unwrap_or_default();

    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    for (rel, sum) in summaries {
        let mut resolved = Vec::new();
        let cur_dir = sum.abs_path.parent();
        for inc in &sum.includes {
            let mut found: Option<String> = None;
            if let Some(cd) = cur_dir {
                let key = lexical_join_norm(cd, inc);
                if let Some(r) = abs_str_to_rel.get(&key) {
                    found = Some(r.clone());
                }
            }
            if found.is_none() {
                for idir in &inc_dirs {
                    let key = lexical_join_norm(idir, inc);
                    if let Some(r) = abs_str_to_rel.get(&key) {
                        found = Some(r.clone());
                        break;
                    }
                }
            }
            if found.is_none() {
                if summaries.contains_key(inc) {
                    found = Some(inc.clone());
                } else if let Some(base) = Path::new(inc).file_name().and_then(|s| s.to_str()) {
                    if let Some(cands) = header_by_base.get(base) {
                        if let Some(best) = cands
                            .iter()
                            .max_by_key(|c| dir_lcp_depth(rel, c))
                        {
                            found = Some(best.clone());
                        }
                    }
                }
            }
            if let Some(r) = found {
                if !resolved.contains(&r) {
                    resolved.push(r);
                }
            }
        }
        out.insert(rel.clone(), resolved);
    }
    out
}

fn collect_transitive_headers(
    start_file: &str,
    inc_graph: &HashMap<String, Vec<String>>,
) -> HashSet<String> {
    let mut visited = HashSet::new();
    let mut q = VecDeque::from([start_file.to_string()]);
    while let Some(curr) = q.pop_front() {
        if visited.len() >= 64 {
            break;
        }
        if let Some(children) = inc_graph.get(&curr) {
            for ch in children {
                if visited.insert(ch.clone()) {
                    q.push_back(ch.clone());
                }
            }
        }
    }
    visited
}

fn dir_lcp_depth(a: &str, b: &str) -> usize {
    let pa: Vec<&str> = a.split('/').collect();
    let pb: Vec<&str> = b.split('/').collect();
    let mut depth = 0usize;
    for (x, y) in pa.iter().zip(pb.iter()) {
        if x == y {
            depth += 1;
        } else {
            break;
        }
    }
    depth
}

fn frame_overhead(arch_bits: u8, is_isr: bool) -> u32 {
    let base = if arch_bits >= 64 { 32 } else { 20 };
    if is_isr {
        base + 32
    } else {
        base
    }
}

fn compute_func_stack(
    f: &FuncSummary,
    arch_bits: u8,
    domain: DomainProfile,
    type_map: &HashMap<String, TypeDefSummary>,
    const_map: &HashMap<String, i64>,
) -> (Vec<LocalVarDto>, u32, Vec<String>) {
    let mut local_vars = Vec::new();
    let mut warnings = Vec::new();
    let ptr_align = if arch_bits >= 64 { 8 } else { 4 };
    let mut vars_total = 0u32;

    for decl in &f.local_decls {
        let mut visited = HashSet::new();
        let elem_bytes = sizeof_c_type(&decl.base_type, decl.is_ptr, arch_bits, type_map, &mut visited);

        let mut is_vla = false;
        let count: u32 = if decl.array_dims.is_empty() {
            1
        } else {
            let mut prod = 1u32;
            for dim_raw in &decl.array_dims {
                let d = dim_raw.trim();
                if d.is_empty() {
                    prod = prod.saturating_mul(8);
                } else if let Some(val) = eval_const_expr(d, const_map) {
                    prod = prod.saturating_mul((val.max(1)) as u32);
                } else {
                    is_vla = true;
                    prod = prod.saturating_mul(64);
                }
            }
            prod
        };

        let bytes = elem_bytes.saturating_mul(count).max(4);
        let aligned = ((bytes + ptr_align - 1) / ptr_align) * ptr_align;
        vars_total = vars_total.saturating_add(aligned);

        let is_large = bytes >= 256;
        if is_vla {
            warnings.push(format!("变长数组 (VLA) {} 存在动态爆栈风险", decl.name));
        } else if is_large {
            warnings.push(format!(
                "局部变量 {} ({}) 占用 {} Bytes 栈空间",
                decl.name, decl.type_str, bytes
            ));
        }

        local_vars.push(LocalVarDto {
            name: decl.name.clone(),
            type_str: decl.type_str.clone(),
            bytes,
            is_array: !decl.array_dims.is_empty(),
            is_vla,
            is_large,
        });
    }

    if f.has_vla_or_alloca {
        warnings.push("调用了 alloca() 动态分配栈帧".to_string());
    }

    let total = frame_overhead(arch_bits, f.is_isr).saturating_add(vars_total);
    let warn_limit = if domain == DomainProfile::LinuxKernel {
        1024
    } else {
        256
    };
    if total >= warn_limit && warnings.is_empty() {
        warnings.push(format!("单函数总栈帧达 {} Bytes (超过 {}B 警戒线)", total, warn_limit));
    }

    (local_vars, total, warnings)
}

fn classify_layer(
    domain: DomainProfile,
    rel_file: &str,
    fn_name: &str,
    is_weak: bool,
    is_isr: bool,
) -> ArchLayer {
    let low_f = rel_file.to_ascii_lowercase();
    let low_n = fn_name.to_ascii_lowercase();

    if is_weak
        || is_isr
        || low_n.contains("callback")
        || low_n.ends_with("_cb")
        || low_n.ends_with("mspinit")
        || low_n.ends_with("mspdeinit")
        || low_n.ends_with("_work")
        || low_n.ends_with("_timer")
        || low_n.ends_with("_isr")
    {
        return ArchLayer::Callback;
    }

    match domain {
        DomainProfile::LinuxKernel => {
            if low_n.ends_with("_open")
                || low_n.ends_with("_release")
                || low_n.ends_with("_read")
                || low_n.ends_with("_write")
                || low_n.ends_with("_ioctl")
                || low_n.contains("sysfs")
                || low_n.ends_with("_show")
                || low_n.ends_with("_store")
                || low_n.ends_with("_init")
                || low_n.ends_with("_exit")
            {
                return ArchLayer::App;
            }
            if low_f.starts_with("arch/")
                || low_n.starts_with("i2c_")
                || low_n.starts_with("spi_")
                || low_n.starts_with("regmap_")
                || low_n.starts_with("gpio_")
                || low_n.starts_with("devm_")
            {
                return ArchLayer::Hal;
            }
            ArchLayer::Core
        }
        DomainProfile::EmbeddedMcu => {
            if low_f.starts_with("port/")
                || low_f.starts_with("osal/")
                || low_f.starts_with("drivers/")
                || low_f.contains("/bsp/")
                || low_f.contains("hal_driver")
                || low_n.starts_with("hal_")
                || low_n.starts_with("ll_")
                || low_n.starts_with("bsp_")
                || low_n.starts_with("scb_")
                || low_n.starts_with("nvic_")
            {
                return ArchLayer::Hal;
            }
            if low_f.starts_with("app/")
                || low_f.starts_with("user/")
                || low_f.starts_with("demo/")
                || low_f.starts_with("samples/")
                || low_n == "main"
            {
                return ArchLayer::App;
            }
            ArchLayer::Core
        }
        DomainProfile::GeneralCcpp => {
            if low_f.starts_with("port/")
                || low_f.starts_with("platform/")
                || low_f.starts_with("os/")
                || low_n.starts_with("os_")
                || low_n.starts_with("sys_")
            {
                return ArchLayer::Hal;
            }
            if low_f.starts_with("examples/")
                || low_f.starts_with("demo/")
                || low_f.starts_with("tests/")
                || low_n == "main"
            {
                return ArchLayer::App;
            }
            ArchLayer::Core
        }
    }
}

fn synthesize_brief(f: &FuncSummary, layer: ArchLayer, domain: DomainProfile) -> String {
    let mut parts = Vec::new();
    if let Some(ref doc) = f.doc_brief {
        parts.push(doc.clone());
    }
    if !f.config_assignments.is_empty() {
        parts.push(format!(
            "配置: {}",
            f.config_assignments.iter().take(4).cloned().collect::<Vec<_>>().join(", ")
        ));
    }
    if parts.is_empty() {
        let calls: Vec<String> = f
            .direct_calls
            .iter()
            .map(|c| c.callee.clone())
            .take(4)
            .collect();
        if !calls.is_empty() {
            parts.push(format!("调用 {}", calls.join(" / ")));
        }
    }
    if parts.is_empty() {
        let dom_tag = match domain {
            DomainProfile::LinuxKernel => "Kernel",
            DomainProfile::EmbeddedMcu => "MCU",
            DomainProfile::GeneralCcpp => "Lib",
        };
        return format!("{} [{}·{}] ({}:{})", f.name, dom_tag, layer.as_str(), f.rel_file, f.line_start);
    }
    parts.join(" | ")
}

fn is_boundary_external_api(name: &str, domain: DomainProfile) -> bool {
    let low = name.to_ascii_lowercase();
    if crate::types::is_os_kernel_api(name) || crate::types::is_heap_api(name) {
        return true;
    }
    match domain {
        DomainProfile::EmbeddedMcu => {
            low.starts_with("hal_")
                || low.starts_with("__hal_")
                || low.starts_with("ll_")
                || low.starts_with("bsp_")
                || low.starts_with("scb_")
                || low.starts_with("nvic_")
                || low.starts_with("usb_dc_")
                || low.starts_with("usb_hc_")
        }
        DomainProfile::LinuxKernel => {
            low.starts_with("i2c_")
                || low.starts_with("spi_")
                || low.starts_with("regmap_")
                || low.starts_with("input_")
                || low.starts_with("devm_")
                || low.starts_with("gpiod_")
                || low.starts_with("gpio_")
                || low.starts_with("clk_")
                || low.starts_with("regulator_")
                || low.starts_with("dma_")
                || low.starts_with("netif_")
                || low.starts_with("copy_to_user")
                || low.starts_with("copy_from_user")
        }
        DomainProfile::GeneralCcpp => {
            low.starts_with("pthread_") || low.starts_with("dlopen") || low.starts_with("socket")
        }
    }
}

fn external_boundary_file(domain: DomainProfile, callee: &str) -> String {
    match domain {
        DomainProfile::LinuxKernel => {
            if callee.starts_with("i2c_") {
                "<linux/i2c.h>".to_string()
            } else if callee.starts_with("input_") {
                "<linux/input.h>".to_string()
            } else if callee.starts_with("regmap_") {
                "<linux/regmap.h>".to_string()
            } else {
                "<linux/kernel_api.h>".to_string()
            }
        }
        DomainProfile::EmbeddedMcu => "Drivers/HAL_or_OSAL_Boundary".to_string(),
        DomainProfile::GeneralCcpp => "<platform/system_api.h>".to_string(),
    }
}
