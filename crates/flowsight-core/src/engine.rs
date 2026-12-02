use crate::ast_parser::parse_file_summary;
use crate::cache_store::{
    blake3_bytes, default_cache_dir, file_mtime_and_size, hash_defines, load_cache, save_cache,
};
use crate::function_xray::analyze_function_xray;
use crate::project_db::{discover_project_model, normalize_slash, read_text_auto, synthesize_compile_commands};
use crate::stack_porting::{build_feature_chain, generate_porting_bundle, parse_su_text, scan_su_stack_usage_files};
use crate::symbol_graph::SymbolGraph;
use crate::types::{
    ArchLayer, ButterflySliceResponse, CodeLensItemDto, CursorResolveResponse, FeatureChainResponse,
    FeatureEntryDto, FileSymbolSummary, FunctionXRayResponse, IndexProgressPayload,
    IndexReadyPayload, PortingBundleResponse, SymbolNodeDto, WorkspaceInitSummary,
    WorkspaceProjectModel,
};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub struct WorkspaceEngine {
    pub model: WorkspaceProjectModel,
    pub cache_dir: PathBuf,
    pub summaries: HashMap<String, FileSymbolSummary>,
    pub su_stacks: HashMap<String, u32>,
    pub graph: SymbolGraph,
}

impl WorkspaceEngine {
    pub fn prepare_model(
        workspace_root: &Path,
        storage_dir: Option<&Path>,
        preferred_target: Option<&str>,
        arch_bits_override: Option<u8>,
    ) -> (WorkspaceProjectModel, PathBuf, WorkspaceInitSummary) {
        let mut model = discover_project_model(workspace_root);
        if let Some(pref) = preferred_target {
            if let Some(idx) = model.targets.iter().position(|t| t.name == pref) {
                model.active_target_index = idx;
            }
        }
        if let Some(bits) = arch_bits_override {
            for t in &mut model.targets {
                t.arch_bits = bits;
            }
        }

        let cache_dir = default_cache_dir(storage_dir, &model.root_dir);
        let t = model.active_target();
        let summary = WorkspaceInitSummary {
            workspace_root: normalize_slash(&model.root_dir),
            domain_profile: model.domain_profile,
            source_kind: model.source_kind,
            active_target: t.map(|x| x.name.clone()).unwrap_or_default(),
            available_targets: model.targets.iter().map(|x| x.name.clone()).collect(),
            total_sources: t.map(|x| x.sources.len()).unwrap_or(0),
            total_headers: model.all_header_files.len(),
            include_dirs_count: t.map(|x| x.include_dirs.len()).unwrap_or(0),
            defines_count: t.map(|x| x.defines.len()).unwrap_or(0),
            arch_bits: t.map(|x| x.arch_bits).unwrap_or(64),
        };

        (model, cache_dir, summary)
    }

    pub fn build_from_model<F>(
        model: WorkspaceProjectModel,
        cache_dir: PathBuf,
        mut on_progress: F,
    ) -> (Self, IndexReadyPayload)
    where
        F: FnMut(IndexProgressPayload),
    {
        let started = Instant::now();
        let active_defines: Vec<(String, Option<String>)> = model
            .active_target()
            .map(|t| t.defines.clone())
            .unwrap_or_default();
        let defines_map: HashMap<String, Option<String>> = active_defines.iter().cloned().collect();
        let strict_macros = !defines_map.is_empty();
        let def_hash = hash_defines(&active_defines);

        let cached_map = load_cache(&cache_dir, def_hash);

        // Gather unique candidate files (headers + target sources) without any artificial count limit
        let mut target_files: Vec<(String, PathBuf)> = Vec::new();
        let mut seen_rel: HashSet<String> = HashSet::new();

        let excluded: HashSet<PathBuf> = model
            .active_target()
            .map(|t| t.excluded_files.iter().cloned().collect())
            .unwrap_or_default();

        let target_src_iter = model
            .active_target()
            .map(|t| t.sources.as_slice())
            .unwrap_or(&[]);

        for p in model.all_header_files.iter().chain(target_src_iter.iter()) {
            if excluded.contains(p) {
                continue;
            }
            let rel = if let Ok(sub) = p.strip_prefix(&model.root_dir) {
                normalize_slash(sub)
            } else {
                normalize_slash(p)
            };
            if seen_rel.insert(rel.clone()) {
                target_files.push((rel, p.clone()));
            }
        }

        let total_files = target_files.len();
        on_progress(IndexProgressPayload {
            percent: 10,
            stage: "比对文件指纹与增量缓存...".to_string(),
            detail: format!("共发现 {} 个 C/C++ 文件", total_files),
            indexed_files: 0,
            total_files,
        });

        let mut summaries: HashMap<String, FileSymbolSummary> = HashMap::with_capacity(total_files);
        let mut to_parse_headers: Vec<(String, PathBuf, String, u128, u64, [u8; 32])> = Vec::new();
        let mut to_parse_sources: Vec<(String, PathBuf, String, u128, u64, [u8; 32])> = Vec::new();
        let mut cache_hit_count = 0usize;

        for (rel, abs) in &target_files {
            let (mtime_ns, file_size) = file_mtime_and_size(abs);
            if let Some(prev) = cached_map.get(rel) {
                if prev.mtime_ns == mtime_ns && prev.file_size == file_size && mtime_ns != 0 {
                    cache_hit_count += 1;
                    summaries.insert(rel.clone(), prev.clone());
                    continue;
                }
            }
            let Some(text) = read_text_auto(abs) else {
                continue;
            };
            let chash = blake3_bytes(text.as_bytes());
            if let Some(prev) = cached_map.get(rel) {
                if prev.content_hash == chash {
                    let mut updated = prev.clone();
                    updated.mtime_ns = mtime_ns;
                    updated.file_size = file_size;
                    cache_hit_count += 1;
                    summaries.insert(rel.clone(), updated);
                    continue;
                }
            }
            let low = rel.to_ascii_lowercase();
            if low.ends_with(".h") || low.ends_with(".hpp") || low.ends_with(".hh") || low.ends_with(".hxx") {
                to_parse_headers.push((rel.clone(), abs.clone(), text, mtime_ns, file_size, chash));
            } else {
                to_parse_sources.push((rel.clone(), abs.clone(), text, mtime_ns, file_size, chash));
            }
        }

        // Controlled rayon threadpool (max(1, cpus / 2), capped at 6) to avoid CPU spikes!
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2);
        let threads = (cpus / 2).clamp(1, 6);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .ok();

        let empty_consts = HashMap::new();
        let empty_vars = HashMap::new();

        if !to_parse_headers.is_empty() {
            on_progress(IndexProgressPayload {
                percent: 35,
                stage: format!("并行解析头文件类型与宏定义 ({} 个变更)...", to_parse_headers.len()),
                detail: String::new(),
                indexed_files: cache_hit_count,
                total_files,
            });
            let parsed_hdrs: Vec<FileSymbolSummary> = if let Some(ref p) = pool {
                p.install(|| {
                    to_parse_headers
                        .par_iter()
                        .map(|(rel, abs, text, mt, sz, ch)| {
                            parse_file_summary(
                                rel,
                                abs,
                                text,
                                *mt,
                                *sz,
                                *ch,
                                &defines_map,
                                strict_macros,
                                &empty_consts,
                                &empty_vars,
                            )
                        })
                        .collect()
                })
            } else {
                to_parse_headers
                    .iter()
                    .map(|(rel, abs, text, mt, sz, ch)| {
                        parse_file_summary(
                            rel,
                            abs,
                            text,
                            *mt,
                            *sz,
                            *ch,
                            &defines_map,
                            strict_macros,
                            &empty_consts,
                            &empty_vars,
                        )
                    })
                    .collect()
            };
            for s in parsed_hdrs {
                summaries.insert(s.rel_file.clone(), s);
            }
        }

        // Gather global constants & header var types for source parsing
        let mut ext_consts: HashMap<String, i64> = HashMap::new();
        let mut ext_var_types: HashMap<String, String> = HashMap::new();
        for s in summaries.values() {
            for (k, v) in &s.const_macros {
                ext_consts.entry(k.clone()).or_insert(*v);
            }
            for g in &s.globals {
                if !g.base_type.is_empty() {
                    ext_var_types.entry(g.name.clone()).or_insert_with(|| g.base_type.clone());
                }
            }
        }

        if !to_parse_sources.is_empty() {
            on_progress(IndexProgressPayload {
                percent: 65,
                stage: format!("并行解析 C/C++ 源码 AST ({} 个变更)...", to_parse_sources.len()),
                detail: String::new(),
                indexed_files: cache_hit_count + to_parse_headers.len(),
                total_files,
            });
            let parsed_srcs: Vec<FileSymbolSummary> = if let Some(ref p) = pool {
                p.install(|| {
                    to_parse_sources
                        .par_iter()
                        .map(|(rel, abs, text, mt, sz, ch)| {
                            parse_file_summary(
                                rel,
                                abs,
                                text,
                                *mt,
                                *sz,
                                *ch,
                                &defines_map,
                                strict_macros,
                                &ext_consts,
                                &ext_var_types,
                            )
                        })
                        .collect()
                })
            } else {
                to_parse_sources
                    .iter()
                    .map(|(rel, abs, text, mt, sz, ch)| {
                        parse_file_summary(
                            rel,
                            abs,
                            text,
                            *mt,
                            *sz,
                            *ch,
                            &defines_map,
                            strict_macros,
                            &ext_consts,
                            &ext_var_types,
                        )
                    })
                    .collect()
            };
            for s in parsed_srcs {
                summaries.insert(s.rel_file.clone(), s);
            }
        }

        if !to_parse_headers.is_empty() || !to_parse_sources.is_empty() {
            let _ = save_cache(&cache_dir, def_hash, &summaries);
        }

        on_progress(IndexProgressPayload {
            percent: 88,
            stage: "构建四级作用域调用图与隐式回调缝合...".to_string(),
            detail: String::new(),
            indexed_files: total_files,
            total_files,
        });

        let su_stacks = scan_su_stack_usage_files(&model.root_dir);
        let graph = SymbolGraph::build(&model, &summaries, &su_stacks);

        let payload = IndexReadyPayload {
            domain_profile: model.domain_profile,
            source_kind: model.source_kind,
            total_files: summaries.len(),
            total_symbols: graph.nodes.len(),
            total_edges: graph.edges.len(),
            cache_hit_count,
            elapsed_ms: started.elapsed().as_millis() as u64,
            active_target: model
                .active_target()
                .map(|t| t.name.clone())
                .unwrap_or_default(),
            available_targets: model.targets.iter().map(|t| t.name.clone()).collect(),
            su_calibrated_count: graph.su_calibrated_count,
        };

        on_progress(IndexProgressPayload {
            percent: 100,
            stage: "FlowSight 索引就绪".to_string(),
            detail: format!(
                "{} 个符号 · {} 条关系边 (缓存命中 {})",
                payload.total_symbols, payload.total_edges, cache_hit_count
            ),
            indexed_files: total_files,
            total_files,
        });

        let engine = Self {
            model,
            cache_dir,
            summaries,
            su_stacks,
            graph,
        };
        (engine, payload)
    }

    /// Incremental single-file reparse (< 5ms) when a file is edited or saved in VS Code.
    pub fn did_change_file(
        &mut self,
        file_path: &str,
        content_override: Option<&str>,
    ) -> Result<(usize, u64), String> {
        let started = Instant::now();
        let abs = {
            let p = Path::new(file_path);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                self.model.root_dir.join(p)
            }
        };
        let rel = self.graph.to_rel_path(file_path);
        let text = match content_override {
            Some(c) => c.to_string(),
            None => read_text_auto(&abs).ok_or_else(|| format!("Cannot read file: {}", file_path))?,
        };
        let (mtime_ns, file_size) = file_mtime_and_size(&abs);
        let chash = blake3_bytes(text.as_bytes());

        let active_defines: Vec<(String, Option<String>)> = self
            .model
            .active_target()
            .map(|t| t.defines.clone())
            .unwrap_or_default();
        let defines_map: HashMap<String, Option<String>> = active_defines.iter().cloned().collect();
        let strict_macros = !defines_map.is_empty();

        let sum = parse_file_summary(
            &rel,
            &abs,
            &text,
            mtime_ns,
            file_size,
            chash,
            &defines_map,
            strict_macros,
            &self.graph.const_map,
            &HashMap::new(),
        );
        let updated_symbols = sum.functions.len();
        self.summaries.insert(rel, sum);
        self.graph = SymbolGraph::build(&self.model, &self.summaries, &self.su_stacks);

        if content_override.is_none() {
            let def_hash = hash_defines(&active_defines);
            let _ = save_cache(&self.cache_dir, def_hash, &self.summaries);
        }

        Ok((updated_symbols, started.elapsed().as_millis() as u64))
    }

    pub fn switch_target(&mut self, target_name: &str) -> Result<IndexReadyPayload, String> {
        let started = Instant::now();
        let idx = self
            .model
            .targets
            .iter()
            .position(|t| t.name == target_name)
            .ok_or_else(|| format!("Target not found: {}", target_name))?;
        self.model.active_target_index = idx;

        let cache_dir = self.cache_dir.clone();
        let model = self.model.clone();
        let (new_engine, mut payload) = Self::build_from_model(model, cache_dir, |_| {});
        *self = new_engine;
        payload.elapsed_ms = started.elapsed().as_millis() as u64;
        Ok(payload)
    }

    pub fn synthesize_cdb(&self, out_dir: Option<&Path>) -> Result<PathBuf, String> {
        let target_dir = out_dir
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| self.cache_dir.join("cdb"));
        synthesize_compile_commands(&self.model, None, &target_dir)
    }

    pub fn resolve_at_cursor(
        &self,
        file_path: &str,
        line_1based: usize,
        col_0based: usize,
    ) -> CursorResolveResponse {
        self.graph.resolve_at_cursor(file_path, line_1based, col_0based)
    }

    pub fn get_butterfly_slice(
        &self,
        center_symbol_id: &str,
        upstream_depth: usize,
        downstream_depth: usize,
        max_nodes_per_side: usize,
        include_bind_edges: bool,
    ) -> Option<ButterflySliceResponse> {
        self.graph.get_butterfly_slice(
            center_symbol_id,
            upstream_depth,
            downstream_depth,
            max_nodes_per_side,
            include_bind_edges,
        )
    }

    pub fn list_entries(&self) -> &[FeatureEntryDto] {
        &self.graph.entries
    }

    pub fn get_feature_chain(
        &self,
        root_symbol_id: &str,
        max_depth: usize,
        layer_overrides: &HashMap<String, ArchLayer>,
        su_text: Option<&str>,
    ) -> Result<FeatureChainResponse, String> {
        let extra_su = su_text.map(parse_su_text).unwrap_or_default();
        build_feature_chain(
            &self.graph,
            &self.model,
            root_symbol_id,
            max_depth,
            80,
            layer_overrides,
            &extra_su,
        )
    }

    pub fn export_porting_bundle(
        &self,
        root_symbol_id: &str,
        layer_overrides: &HashMap<String, ArchLayer>,
        export_dir: Option<&Path>,
    ) -> Result<PortingBundleResponse, String> {
        generate_porting_bundle(
            &self.graph,
            &self.model,
            root_symbol_id,
            layer_overrides,
            export_dir,
        )
    }

    pub fn codelens_for_file(&self, file_path: &str) -> Vec<CodeLensItemDto> {
        self.graph.codelens_for_file(file_path)
    }

    pub fn search_symbols(&self, query: &str, limit: usize) -> Vec<SymbolNodeDto> {
        let q = query.trim().to_ascii_lowercase();
        let mut hits: Vec<(&SymbolNodeDto, i32)> = self
            .graph
            .nodes
            .values()
            .filter(|n| !n.is_external)
            .filter_map(|n| {
                let low_name = n.name.to_ascii_lowercase();
                if q.is_empty() {
                    Some((n, 0))
                } else if low_name == q {
                    Some((n, 100))
                } else if low_name.starts_with(&q) {
                    Some((n, 80))
                } else if low_name.contains(&q) || n.file.to_ascii_lowercase().contains(&q) {
                    Some((n, 40))
                } else {
                    None
                }
            })
            .collect();
        hits.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.name.cmp(&b.0.name)));
        hits.into_iter().take(limit).map(|(n, _)| n.clone()).collect()
    }

    pub fn get_function_xray(&self, symbol_id: &str) -> Result<FunctionXRayResponse, String> {
        let node = self
            .graph
            .nodes
            .get(symbol_id)
            .ok_or_else(|| format!("未找到符号: {}", symbol_id))?;
        if node.is_external || node.abs_path.is_empty() {
            return Err(format!("符号 {}() 为外部声明或无本地源码，无法进行逻辑透视", node.name));
        }
        let active_defines: Vec<(String, Option<String>)> = self
            .model
            .active_target()
            .map(|t| t.defines.clone())
            .unwrap_or_default();
        let defines_map: HashMap<String, Option<String>> = active_defines.into_iter().collect();
        let strict_macros = !defines_map.is_empty();

        analyze_function_xray(
            &node.id,
            &node.name,
            &node.signature,
            &node.file,
            Path::new(&node.abs_path),
            node.line_start,
            node.line_end,
            &defines_map,
            strict_macros,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{DomainProfile, EdgeRelationType};
    use std::fs;

    #[test]
    fn test_phase2_multi_domain_static_isolation_callbacks_linux_and_cpp() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::create_dir_all(root.join("drivers")).unwrap();
        fs::create_dir_all(root.join("cpp")).unwrap();

        // Kbuild so LinuxKernel rules trigger as well
        fs::write(
            root.join("Kbuild"),
            "obj-y += drivers/drv_a.o drivers/drv_b.o cpp/transport.o\n",
        )
        .unwrap();

        // Two files both defining `static void helper_hw(void)` - MUST NOT collide!
        fs::write(
            root.join("drivers/drv_a.c"),
            r#"
typedef void (*cb_t)(int);
static cb_t g_cb_a;

static void helper_hw(void) {}

void drv_a_on_rx(int st) {
    helper_hw();
}

static void ll_bind_a(cb_t fn) {
    g_cb_a = fn;
}

void drv_a_reg(cb_t fn) {
    ll_bind_a(fn);
}

void drv_a_irq(void) {
    if (g_cb_a) {
        g_cb_a(0);
    }
}

void drv_a_init(void) {
    drv_a_reg(drv_a_on_rx);
}
"#,
        )
        .unwrap();

        fs::write(
            root.join("drivers/drv_b.c"),
            r#"
struct work_struct { int dummy; };
struct i2c_client { int addr; };
struct i2c_driver {
    int (*probe)(struct i2c_client *);
};

static void helper_hw(void) {}

static void touch_work_fn(struct work_struct *w) {
    helper_hw();
}

static struct work_struct g_touch_work;

static irqreturn_t touch_irq_handler(int irq, void *dev_id) {
    schedule_work(&g_touch_work);
    return 0;
}

static int touch_probe(struct i2c_client *cli) {
    INIT_WORK(&g_touch_work, touch_work_fn);
    devm_request_irq(cli, 10, touch_irq_handler, 0, "touch", cli);
    return 0;
}

static struct i2c_driver touch_driver = {
    .probe = touch_probe,
};
"#,
        )
        .unwrap();

        fs::write(
            root.join("cpp/transport.cpp"),
            r#"
class BusBase {
public:
    virtual void write_byte(int b) {}
};
class SpiBus : public BusBase {
public:
    void write_byte(int b) override {}
};
"#,
        )
        .unwrap();

        let storage = dir.path().join("storage");
        let (model, cache_dir, _) =
            WorkspaceEngine::prepare_model(root, Some(&storage), None, None);
        assert_eq!(model.domain_profile, DomainProfile::LinuxKernel);

        let (engine, ready) = WorkspaceEngine::build_from_model(model, cache_dir, |_| {});
        assert!(ready.total_symbols >= 9);

        // 1. Static isolation check: drv_a_on_rx -> tu:drivers/drv_a.c#helper_hw (NOT drv_b.c!)
        let on_rx_id = engine
            .graph
            .nodes
            .keys()
            .find(|id| id.contains("drv_a_on_rx"))
            .unwrap()
            .clone();
        let on_rx_slice = engine.get_butterfly_slice(&on_rx_id, 1, 2, 20, true).unwrap();
        assert!(
            on_rx_slice
                .downstream_nodes
                .iter()
                .all(|n| n.file == "drivers/drv_a.c"),
            "static helper_hw must strictly stay in drivers/drv_a.c!"
        );

        // 2. Multi-hop callback: drv_a_irq -> drv_a_on_rx
        assert!(on_rx_slice
            .upstream_nodes
            .iter()
            .any(|n| n.name == "drv_a_irq"));

        // 3. Linux Kernel ops + request_irq + INIT_WORK/schedule_work
        let probe_id = engine
            .graph
            .nodes
            .keys()
            .find(|id| id.contains("touch_probe"))
            .unwrap()
            .clone();
        let probe_slice = engine.get_butterfly_slice(&probe_id, 1, 2, 20, true).unwrap();
        assert!(
            probe_slice
                .upstream_nodes
                .iter()
                .any(|n| n.id.starts_with("virt:ops:i2c_driver.probe")),
            "Linux i2c_driver.probe virtual trigger must be in touch_probe upstream!"
        );

        let irq_id = engine
            .graph
            .nodes
            .keys()
            .find(|id| id.contains("touch_irq_handler"))
            .unwrap()
            .clone();
        let irq_slice = engine.get_butterfly_slice(&irq_id, 1, 2, 20, true).unwrap();
        assert!(
            irq_slice
                .downstream_nodes
                .iter()
                .any(|n| n.name == "touch_work_fn"),
            "schedule_work(&g_touch_work) must stitch to touch_work_fn!"
        );

        // 4. C++ virtual dispatch: BusBase::write_byte -> SpiBus::write_byte
        let base_write = engine
            .graph
            .nodes
            .keys()
            .find(|id| id.contains("BusBase::write_byte"))
            .unwrap()
            .clone();
        let cpp_slice = engine.get_butterfly_slice(&base_write, 1, 1, 20, true).unwrap();
        assert!(cpp_slice
            .edges
            .iter()
            .any(|e| e.relation_type == EdgeRelationType::VirtualCall));

        // 5. Cursor resolution latency < 5ms
        let t0 = Instant::now();
        let cur = engine.resolve_at_cursor("drivers/drv_a.c", 27, 4);
        assert!(cur.focus_symbol.is_some());
        assert!(t0.elapsed().as_millis() < 5);

        // 6. Second open hits 100% cache!
        let (model2, cache_dir2, _) =
            WorkspaceEngine::prepare_model(root, Some(&storage), None, None);
        let (_, ready2) = WorkspaceEngine::build_from_model(model2, cache_dir2, |_| {});
        assert_eq!(ready2.cache_hit_count, ready2.total_files);
    }
}
