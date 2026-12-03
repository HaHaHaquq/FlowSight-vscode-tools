use crate::preprocessor::prune_inactive_branches;
use crate::project_db::read_text_auto;
use crate::types::{
    FunctionXRayResponse, XRayExitDto, XRayFsmDto, XRayFsmStateDto, XRayFsmTransitionDto,
    XRayGuardDto, XRayStepDto, XRayVarDto,
};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use tree_sitter::{Node, Parser};

const NOISE_CALLS: &[&str] = &[
    "memset", "memcpy", "memmove", "memcmp", "sizeof", "offsetof", "strlen", "strncpy", "strcpy",
];

const C_KEYWORDS: &[&str] = &[
    "if", "else", "for", "while", "do", "switch", "case", "default", "break", "continue", "return",
    "goto", "sizeof", "offsetof", "void", "char", "short", "int", "long", "float", "double",
    "signed", "unsigned", "const", "volatile", "static", "extern", "inline", "struct", "union",
    "enum", "typedef", "uint8_t", "uint16_t", "uint32_t", "uint64_t", "int8_t", "int16_t",
    "int32_t", "int64_t", "size_t", "uintptr_t", "bool", "true", "false", "NULL", "__IO",
    "__attribute__", "typeof",
];

#[derive(Debug, Clone, Default)]
struct VarStats {
    reads: usize,
    writes: usize,
    in_cond: bool,
    in_switch: bool,
    const_cmp_count: usize,
}

#[derive(Debug, Clone)]
struct CommentEntry {
    line_start: usize,
    line_end: usize,
    text: String,
}

#[derive(Debug, Clone)]
struct GotoLabelInfo {
    name: String,
    line_start: usize,
    line_end: usize,
    vars_write: Vec<(String, String)>, // (lhs, rhs)
    calls: Vec<String>,
    comments: Vec<String>,
    summary: String,
}

pub fn analyze_function_xray(
    symbol_id: &str,
    name: &str,
    signature: &str,
    rel_file: &str,
    abs_path: &Path,
    line_start: usize,
    line_end: usize,
    defines: &HashMap<String, Option<String>>,
    strict_macros: bool,
) -> Result<FunctionXRayResponse, String> {
    let raw = read_text_auto(abs_path)
        .ok_or_else(|| format!("无法读取源文件: {}", abs_path.display()))?;
    let pruned = prune_inactive_branches(&raw, defines, strict_macros);
    let src = pruned.pruned_source.as_str();
    let bytes = src.as_bytes();

    let is_cpp = {
        let low = rel_file.to_ascii_lowercase();
        low.ends_with(".cpp")
            || low.ends_with(".cc")
            || low.ends_with(".cxx")
            || low.ends_with(".hpp")
    };

    let mut parser = Parser::new();
    let lang = if is_cpp {
        tree_sitter_cpp::LANGUAGE
    } else {
        tree_sitter_c::LANGUAGE
    };
    parser
        .set_language(&lang.into())
        .map_err(|e| format!("tree-sitter 语言初始化失败: {:?}", e))?;
    let tree = parser
        .parse(src, None)
        .ok_or_else(|| "tree-sitter 解析失败".to_string())?;

    let fn_node = find_target_function(tree.root_node(), bytes, name, line_start, line_end)
        .ok_or_else(|| format!("未在 {} 中定位到函数 {}()", rel_file, name))?;

    let actual_start = fn_node.start_position().row + 1;
    let actual_end = fn_node.end_position().row + 1;
    let line_count = actual_end.saturating_sub(actual_start) + 1;

    let body = find_child_by_kind(fn_node, "compound_statement")
        .ok_or_else(|| format!("函数 {}() 缺少函数体", name))?;

    let params = extract_param_names(fn_node, bytes);
    let comments = extract_meaningful_comments(body, bytes);
    let labels = extract_goto_labels(body, bytes, &comments);
    let label_map: HashMap<String, &GotoLabelInfo> =
        labels.iter().map(|l| (l.name.clone(), l)).collect();

    // Global variable stats across the whole function body
    let mut var_stats: HashMap<String, VarStats> = HashMap::new();
    collect_var_stats(body, bytes, false, &mut var_stats);

    // 1. Detect FSM (primary: switch(state_var), secondary: >=3 if/else-if on same var == CONST)
    let fsm_match = detect_primary_fsm(body, bytes, &comments, &label_map);
    let fsm_switch_node_id = fsm_match.as_ref().map(|m| m.switch_node_id);
    let fsm_dto = fsm_match.map(|m| m.fsm);

    // 2. Build coarse execution steps (used for Flow tab when non-FSM, and Skeleton tab for all)
    let (pre_gates, steps) =
        build_coarse_steps(body, bytes, &comments, &labels, fsm_switch_node_id);

    // 3. Build core variables list
    let core_vars = build_core_vars(&var_stats, &params, fsm_dto.as_ref());

    // 4. Build exits list (returns + goto labels + noreturn resets)
    let exits = build_exits(body, bytes, &labels);

    // 5. Classify pattern, badges, and 1-line summary
    let all_calls = collect_unique_calls(body, bytes, true);
    let (pattern, pattern_label) = classify_pattern(&fsm_dto, &steps, &exits);
    let badges = build_badges(&pattern, &all_calls, &var_stats, &labels);
    let summary = build_summary(
        name,
        &pattern,
        &fsm_dto,
        &steps,
        &core_vars,
        &all_calls,
        &exits,
    );

    Ok(FunctionXRayResponse {
        symbol_id: symbol_id.to_string(),
        name: name.to_string(),
        signature: signature.to_string(),
        file: rel_file.to_string(),
        abs_path: abs_path.to_string_lossy().replace('\\', "/"),
        line_start: actual_start,
        line_end: actual_end,
        line_count,
        pattern,
        pattern_label,
        summary,
        badges,
        pre_gates,
        fsm: fsm_dto,
        steps,
        core_vars,
        exits,
    })
}

fn node_text<'a>(node: Node<'a>, bytes: &'a [u8]) -> &'a str {
    node.utf8_text(bytes).unwrap_or("")
}

fn compact_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(120));
    let mut prev_space = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

fn find_child_by_kind<'a>(node: Node<'a>, kind: &str) -> Option<Node<'a>> {
    let mut cursor = node.walk();
    for ch in node.children(&mut cursor) {
        if ch.kind() == kind {
            return Some(ch);
        }
    }
    None
}

fn find_target_function<'a>(
    root: Node<'a>,
    bytes: &'a [u8],
    target_name: &str,
    line_start: usize,
    _line_end: usize,
) -> Option<Node<'a>> {
    let mut candidates: Vec<(usize, Node<'a>)> = Vec::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        if n.kind() == "function_definition" {
            let fn_start = n.start_position().row + 1;
            let fn_end = n.end_position().row + 1;
            let mut matched_name = false;
            if let Some(decl) = n.child_by_field_name("declarator") {
                if let Some(ident) = extract_declarator_name(decl, bytes) {
                    if ident == target_name {
                        matched_name = true;
                    }
                }
            }
            if matched_name {
                let dist = fn_start.abs_diff(line_start);
                candidates.push((dist, n));
            } else if line_start >= fn_start && line_start <= fn_end {
                candidates.push((10_000 + fn_start.abs_diff(line_start), n));
            }
        }
        let mut cursor = n.walk();
        for ch in n.children(&mut cursor) {
            stack.push(ch);
        }
    }
    candidates.sort_by_key(|(d, _)| *d);
    candidates.into_iter().next().map(|(_, n)| n)
}

fn extract_declarator_name<'a>(node: Node<'a>, bytes: &'a [u8]) -> Option<&'a str> {
    match node.kind() {
        "identifier" | "field_identifier" => Some(node_text(node, bytes)),
        "qualified_identifier" | "scoped_identifier" => {
            node.child_by_field_name("name")
                .map(|c| node_text(c, bytes))
        }
        _ => {
            if let Some(inner) = node.child_by_field_name("declarator") {
                if let Some(res) = extract_declarator_name(inner, bytes) {
                    return Some(res);
                }
            }
            let mut cursor = node.walk();
            for ch in node.children(&mut cursor) {
                if let Some(res) = extract_declarator_name(ch, bytes) {
                    return Some(res);
                }
            }
            None
        }
    }
}

fn extract_param_names(fn_node: Node, bytes: &[u8]) -> HashSet<String> {
    let mut out = HashSet::new();
    let mut stack = vec![fn_node];
    while let Some(n) = stack.pop() {
        if n.kind() == "compound_statement" {
            continue;
        }
        if n.kind() == "parameter_declaration" {
            if let Some(decl) = n.child_by_field_name("declarator") {
                if let Some(id) = extract_declarator_name(decl, bytes) {
                    if !id.is_empty() && id != "void" {
                        out.insert(id.to_string());
                    }
                }
            }
        }
        let mut cursor = n.walk();
        for ch in n.children(&mut cursor) {
            stack.push(ch);
        }
    }
    out
}

fn extract_meaningful_comments(body: Node, bytes: &[u8]) -> Vec<CommentEntry> {
    let mut out = Vec::new();
    let mut stack = vec![body];
    while let Some(n) = stack.pop() {
        if n.kind() == "comment" {
            let raw = node_text(n, bytes).trim();
            let cleaned = clean_comment_text(raw);
            if is_meaningful_comment(&cleaned) {
                out.push(CommentEntry {
                    line_start: n.start_position().row + 1,
                    line_end: n.end_position().row + 1,
                    text: truncate_str(&cleaned, 96),
                });
            }
            continue;
        }
        let mut cursor = n.walk();
        for ch in n.children(&mut cursor) {
            stack.push(ch);
        }
    }
    out.sort_by_key(|c| c.line_start);
    out
}

fn clean_comment_text(raw: &str) -> String {
    let stripped = if let Some(inner) = raw.strip_prefix("/*").and_then(|s| s.strip_suffix("*/")) {
        inner
            .lines()
            .map(|l| l.trim().trim_start_matches('*').trim())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    } else if let Some(inner) = raw.strip_prefix("//") {
        inner.trim().to_string()
    } else {
        raw.to_string()
    };
    compact_ws(&stripped)
}

fn is_meaningful_comment(s: &str) -> bool {
    if s.chars().count() < 3 {
        return false;
    }
    // Filter out commented-out C code lines like `status = foo();` or `if (x)`
    if s.ends_with(';') && (s.contains('(') || s.contains('=')) {
        return false;
    }
    let low = s.to_ascii_lowercase();
    if low.starts_with("if(")
        || low.starts_with("if (")
        || low.starts_with("goto ")
        || low.starts_with("return ")
        || low.starts_with("flag =")
        || low.starts_with("status =")
    {
        return false;
    }
    true
}

fn comments_in_range(comments: &[CommentEntry], start: usize, end: usize) -> Vec<String> {
    let mut out = Vec::new();
    for c in comments {
        if c.line_start >= start.saturating_sub(1) && c.line_end <= end {
            if !out.contains(&c.text) {
                out.push(c.text.clone());
            }
            if out.len() >= 3 {
                break;
            }
        }
    }
    out
}

fn is_all_caps_const(s: &str) -> bool {
    if s.len() < 2 {
        return false;
    }
    let has_alpha = s.chars().any(|c| c.is_ascii_uppercase());
    has_alpha
        && s.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

fn is_valid_var_expr(expr: &str) -> bool {
    let s = expr.trim();
    if s.is_empty() || s.len() > 48 {
        return false;
    }
    if C_KEYWORDS.contains(&s) || NOISE_CALLS.contains(&s) {
        return false;
    }
    if s.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(true) {
        return false;
    }
    if is_all_caps_const(s) {
        return false;
    }
    // Single-letter loop index noise
    if matches!(s, "i" | "j" | "k" | "n" | "x" | "y") {
        return false;
    }
    true
}

fn normalize_var_expr(node: Node, bytes: &[u8]) -> Option<String> {
    match node.kind() {
        "identifier" => {
            let t = node_text(node, bytes).trim();
            if is_valid_var_expr(t) {
                Some(t.to_string())
            } else {
                None
            }
        }
        "field_expression" => {
            let t = compact_ws(node_text(node, bytes))
                .replace(" -> ", "->")
                .replace(" . ", ".");
            if t.contains('(') || t.len() > 48 {
                return None;
            }
            Some(t)
        }
        "pointer_expression" => {
            let t = compact_ws(node_text(node, bytes));
            if t.starts_with('*') && !t.contains('(') && t.len() <= 24 {
                let inner = t.trim_start_matches('*').trim();
                if is_valid_var_expr(inner) {
                    return Some(format!("*{}", inner));
                }
            }
            None
        }
        "subscript_expression" => {
            if let Some(arr) = node.child_by_field_name("argument") {
                return normalize_var_expr(arr, bytes);
            }
            None
        }
        _ => None,
    }
}

fn collect_var_stats(
    node: Node,
    bytes: &[u8],
    in_cond: bool,
    stats: &mut HashMap<String, VarStats>,
) {
    match node.kind() {
        "call_expression" => {
            // Skip callee identifier; inspect only arguments
            if let Some(args) = node.child_by_field_name("arguments") {
                collect_var_stats(args, bytes, in_cond, stats);
            }
            return;
        }
        "switch_statement" => {
            if let Some(cond) = node.child_by_field_name("condition") {
                if let Some(v) = extract_switch_expr_var(cond, bytes) {
                    let e = stats.entry(v).or_default();
                    e.reads += 1;
                    e.in_switch = true;
                    e.in_cond = true;
                } else {
                    collect_var_stats(cond, bytes, true, stats);
                }
            }
            if let Some(body) = node.child_by_field_name("body") {
                collect_var_stats(body, bytes, false, stats);
            }
            return;
        }
        "if_statement" | "while_statement" | "do_statement" => {
            if let Some(cond) = node.child_by_field_name("condition") {
                collect_var_stats(cond, bytes, true, stats);
            }
            let mut cursor = node.walk();
            for ch in node.children(&mut cursor) {
                if node.child_by_field_name("condition").map(|c| c.id()) == Some(ch.id()) {
                    continue;
                }
                collect_var_stats(ch, bytes, false, stats);
            }
            return;
        }
        "binary_expression" => {
            if in_cond {
                if let (Some(l), Some(r)) = (
                    node.child_by_field_name("left"),
                    node.child_by_field_name("right"),
                ) {
                    let lt = compact_ws(node_text(l, bytes));
                    let rt = compact_ws(node_text(r, bytes));
                    if is_all_caps_const(&rt) {
                        if let Some(v) = normalize_var_expr(l, bytes) {
                            stats.entry(v).or_default().const_cmp_count += 1;
                        }
                    } else if is_all_caps_const(&lt) {
                        if let Some(v) = normalize_var_expr(r, bytes) {
                            stats.entry(v).or_default().const_cmp_count += 1;
                        }
                    }
                }
            }
        }
        "assignment_expression" => {
            if let Some(lhs) = node.child_by_field_name("left") {
                if let Some(v) = normalize_var_expr(lhs, bytes) {
                    stats.entry(v).or_default().writes += 1;
                }
            }
            if let Some(rhs) = node.child_by_field_name("right") {
                collect_var_stats(rhs, bytes, in_cond, stats);
            }
            return;
        }
        "update_expression" => {
            if let Some(arg) = node.child_by_field_name("argument") {
                if let Some(v) = normalize_var_expr(arg, bytes) {
                    let e = stats.entry(v).or_default();
                    e.reads += 1;
                    e.writes += 1;
                }
            }
            return;
        }
        "init_declarator" => {
            if let Some(decl) = node.child_by_field_name("declarator") {
                if let Some(id) = extract_declarator_name(decl, bytes) {
                    if is_valid_var_expr(id) {
                        stats.entry(id.to_string()).or_default().writes += 1;
                    }
                }
            }
            if let Some(val) = node.child_by_field_name("value") {
                collect_var_stats(val, bytes, in_cond, stats);
            }
            return;
        }
        "field_expression" | "identifier" => {
            if let Some(v) = normalize_var_expr(node, bytes) {
                let e = stats.entry(v).or_default();
                e.reads += 1;
                if in_cond {
                    e.in_cond = true;
                }
                return;
            }
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for ch in node.children(&mut cursor) {
        collect_var_stats(ch, bytes, in_cond, stats);
    }
}

fn collect_reads_writes_in_node(
    node: Node,
    bytes: &[u8],
    max_each: usize,
) -> (Vec<String>, Vec<String>) {
    let mut local: HashMap<String, VarStats> = HashMap::new();
    collect_var_stats(node, bytes, false, &mut local);
    let mut reads: Vec<(usize, String)> = local
        .iter()
        .filter(|(_, st)| st.reads > 0)
        .map(|(k, st)| (st.reads + if st.in_cond { 2 } else { 0 }, k.clone()))
        .collect();
    reads.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    let mut writes: Vec<(usize, String)> = local
        .iter()
        .filter(|(_, st)| st.writes > 0)
        .map(|(k, st)| (st.writes, k.clone()))
        .collect();
    writes.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    (
        reads.into_iter().take(max_each).map(|(_, k)| k).collect(),
        writes.into_iter().take(max_each).map(|(_, k)| k).collect(),
    )
}

fn collect_unique_calls(node: Node, bytes: &[u8], filter_noise: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        if n.kind() == "call_expression" {
            if let Some(func) = n.child_by_field_name("function") {
                let callee = compact_ws(node_text(func, bytes))
                    .replace(" -> ", "->")
                    .replace(" . ", ".");
                let short_name = callee
                    .rsplit(|c| c == '>' || c == '.')
                    .next()
                    .unwrap_or(&callee);
                if !callee.is_empty()
                    && (!filter_noise || !NOISE_CALLS.contains(&short_name))
                {
                    let formatted = format!("{}()", callee);
                    if !out.contains(&formatted) {
                        out.push(formatted);
                    }
                }
            }
        }
        let mut cursor = n.walk();
        let children: Vec<_> = n.children(&mut cursor).collect();
        for ch in children.into_iter().rev() {
            stack.push(ch);
        }
    }
    out
}

fn extract_switch_expr_var(cond_node: Node, bytes: &[u8]) -> Option<String> {
    // Unwrap parenthesized_expression and cast_expression
    let mut cur = cond_node;
    loop {
        match cur.kind() {
            "parenthesized_expression" => {
                if let Some(inner) = cur.named_child(0) {
                    cur = inner;
                    continue;
                }
                break;
            }
            "cast_expression" => {
                if let Some(val) = cur.child_by_field_name("value") {
                    cur = val;
                    continue;
                }
                break;
            }
            _ => break,
        }
    }
    normalize_var_expr(cur, bytes)
}

fn extract_goto_labels(
    body: Node,
    bytes: &[u8],
    comments: &[CommentEntry],
) -> Vec<GotoLabelInfo> {
    let mut out = Vec::new();
    let mut cursor = body.walk();
    let children: Vec<Node> = body.named_children(&mut cursor).collect();

    for (idx, ch) in children.iter().enumerate() {
        if ch.kind() == "labeled_statement" {
            let label_name = ch
                .child_by_field_name("label")
                .map(|l| node_text(l, bytes).trim().to_string())
                .unwrap_or_default();
            if label_name.is_empty() {
                continue;
            }
            let line_start = ch.start_position().row + 1;
            // A C labeled_statement in tree-sitter only attaches the first statement;
            // subsequent sibling statements until the next label or end of block belong to it!
            let mut end_idx = idx;
            while end_idx + 1 < children.len() {
                let next_k = children[end_idx + 1].kind();
                if next_k == "labeled_statement" {
                    break;
                }
                end_idx += 1;
                if matches!(next_k, "return_statement" | "goto_statement") {
                    break;
                }
            }
            let line_end = children[end_idx].end_position().row + 1;

            let mut vars_write = Vec::new();
            let mut calls = Vec::new();
            let mut goto_targets = Vec::new();
            for s in &children[idx..=end_idx] {
                collect_assignments(*s, bytes, &mut vars_write);
                for c in collect_unique_calls(*s, bytes, true) {
                    if !calls.contains(&c) {
                        calls.push(c);
                    }
                }
                collect_gotos(*s, bytes, &mut goto_targets);
            }
            // Fallthrough to next label if no return/goto at end
            if end_idx + 1 < children.len()
                && children[end_idx + 1].kind() == "labeled_statement"
                && !matches!(
                    children[end_idx].kind(),
                    "return_statement" | "goto_statement"
                )
            {
                if let Some(next_lbl) = children[end_idx + 1]
                    .child_by_field_name("label")
                    .map(|l| node_text(l, bytes).trim().to_string())
                {
                    if !goto_targets.contains(&next_lbl) {
                        goto_targets.push(next_lbl);
                    }
                }
            }

            let lbl_comments = comments_in_range(comments, line_start, line_end);
            let mut summary_parts = Vec::new();
            if let Some(first_c) = lbl_comments.first() {
                summary_parts.push(first_c.clone());
            } else {
                if !calls.is_empty() {
                    summary_parts.push(format!("调用 {}", calls.iter().take(2).cloned().collect::<Vec<_>>().join("、")));
                }
                if !vars_write.is_empty() {
                    let assigns: Vec<String> = vars_write
                        .iter()
                        .take(2)
                        .map(|(l, r)| format!("{} = {}", l, r))
                        .collect();
                    summary_parts.push(format!("置 {}", assigns.join("，")));
                }
            }
            if !goto_targets.is_empty() {
                summary_parts.push(format!("→ {}", goto_targets.join(" / ")));
            }
            let summary = if summary_parts.is_empty() {
                format!("标签 {} 出口处理", label_name)
            } else {
                summary_parts.join("；")
            };

            out.push(GotoLabelInfo {
                name: label_name,
                line_start,
                line_end,
                vars_write,
                calls,
                comments: lbl_comments,
                summary,
            });
        }
    }
    out
}

fn collect_assignments(node: Node, bytes: &[u8], out: &mut Vec<(String, String)>) {
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        if n.kind() == "assignment_expression" {
            if let (Some(l), Some(r)) = (
                n.child_by_field_name("left"),
                n.child_by_field_name("right"),
            ) {
                if let Some(lv) = normalize_var_expr(l, bytes) {
                    let rv = truncate_str(&compact_ws(node_text(r, bytes)), 40);
                    out.push((lv, rv));
                }
            }
        }
        let mut cursor = n.walk();
        for ch in n.children(&mut cursor) {
            stack.push(ch);
        }
    }
}

fn collect_gotos(node: Node, bytes: &[u8], out: &mut Vec<String>) {
    let mut stack = vec![node];
    while let Some(n) = stack.pop() {
        if n.kind() == "goto_statement" {
            if let Some(lbl) = n.child_by_field_name("label") {
                let name = node_text(lbl, bytes).trim().to_string();
                if !name.is_empty() && !out.contains(&name) {
                    out.push(name);
                }
            }
        }
        let mut cursor = n.walk();
        for ch in n.children(&mut cursor) {
            stack.push(ch);
        }
    }
}

struct FsmMatch {
    switch_node_id: usize,
    fsm: XRayFsmDto,
}

fn detect_primary_fsm(
    body: Node,
    bytes: &[u8],
    comments: &[CommentEntry],
    label_map: &HashMap<String, &GotoLabelInfo>,
) -> Option<FsmMatch> {
    // Find best switch_statement: prefer top-level switches with >= 3 cases where state_var is also written inside or via labels
    let mut best: Option<(usize, Node, String)> = None;
    let mut cursor = body.walk();
    for ch in body.named_children(&mut cursor) {
        if ch.kind() == "switch_statement" {
            if let Some(score_and_var) = score_fsm_switch(ch, bytes, label_map) {
                if best.as_ref().map(|b| score_and_var.0 > b.0).unwrap_or(true) {
                    best = Some((score_and_var.0, ch, score_and_var.1));
                }
            }
        }
    }

    let (_, switch_node, state_var) = best?;
    let switch_body = switch_node.child_by_field_name("body")?;

    let mut states: Vec<XRayFsmStateDto> = Vec::new();
    let mut all_transitions: Vec<XRayFsmTransitionDto> = Vec::new();
    let mut state_names: HashSet<String> = HashSet::new();

    // First pass: collect all case names
    let mut case_nodes: Vec<(String, Node)> = Vec::new();
    let mut sw_cursor = switch_body.walk();
    for item in switch_body.named_children(&mut sw_cursor) {
        if item.kind() == "case_statement" {
            if let Some(val) = item.child_by_field_name("value") {
                let cname = compact_ws(node_text(val, bytes));
                if !cname.is_empty() {
                    state_names.insert(cname.clone());
                    case_nodes.push((cname, item));
                }
            }
        }
    }

    if case_nodes.len() < 2 {
        return None;
    }

    // Second pass: analyze each case
    for (cname, cnode) in &case_nodes {
        let line_start = cnode.start_position().row + 1;
        let line_end = cnode.end_position().row + 1;
        let (vars_read, vars_write) = collect_reads_writes_in_node(*cnode, bytes, 6);
        let calls = collect_unique_calls(*cnode, bytes, true)
            .into_iter()
            .take(6)
            .collect::<Vec<_>>();
        let case_comments = comments_in_range(comments, line_start, line_end);

        let mut transitions = Vec::new();
        collect_state_transitions_in_case(
            *cnode,
            bytes,
            cname,
            &state_var,
            &state_names,
            label_map,
            &mut Vec::new(),
            &mut transitions,
        );
        // Dedup transitions by (from, to, via_label)
        let mut deduped: Vec<XRayFsmTransitionDto> = Vec::new();
        for tr in transitions {
            if !deduped
                .iter()
                .any(|d| d.from == tr.from && d.to == tr.to && d.via_label == tr.via_label)
            {
                deduped.push(tr);
            }
        }
        for tr in &deduped {
            all_transitions.push(tr.clone());
        }

        let summary = build_case_summary(cname, &calls, &vars_write, &case_comments, &deduped);

        states.push(XRayFsmStateDto {
            name: cname.clone(),
            line_start,
            line_end,
            summary,
            vars_read,
            vars_write,
            calls,
            comments: case_comments,
            transitions: deduped,
        });
    }

    // Third pass: scan statements BEFORE the switch for entry transitions (e.g. `case CMD_IMAGE_INFO: ctx->machine = WAIT_IMAGE_INFO;`)
    let mut pre_cursor = body.walk();
    let default_entry = states.first().map(|s| s.name.clone()).unwrap_or_default();
    for ch in body.named_children(&mut pre_cursor) {
        if ch.id() == switch_node.id() {
            break;
        }
        let mut pre_trans = Vec::new();
        collect_state_transitions_in_case(
            ch,
            bytes,
            &default_entry,
            &state_var,
            &state_names,
            label_map,
            &mut Vec::new(),
            &mut pre_trans,
        );
        for tr in pre_trans {
            if tr.from != tr.to
                && !all_transitions.iter().any(|d| d.from == tr.from && d.to == tr.to)
            {
                if let Some(st) = states.iter_mut().find(|s| s.name == tr.from) {
                    st.transitions.insert(0, tr.clone());
                }
                all_transitions.insert(0, tr);
            }
        }
    }

    Some(FsmMatch {
        switch_node_id: switch_node.id(),
        fsm: XRayFsmDto {
            state_var,
            states,
            transitions: all_transitions,
        },
    })
}

fn score_fsm_switch(
    switch_node: Node,
    bytes: &[u8],
    label_map: &HashMap<String, &GotoLabelInfo>,
) -> Option<(usize, String)> {
    let cond = switch_node.child_by_field_name("condition")?;
    let state_var = extract_switch_expr_var(cond, bytes)?;
    let body = switch_node.child_by_field_name("body")?;

    let mut case_count = 0usize;
    let mut self_writes = 0usize;
    let mut cursor = body.walk();
    for item in body.named_children(&mut cursor) {
        if item.kind() == "case_statement" && item.child_by_field_name("value").is_some() {
            case_count += 1;
            let mut assigns = Vec::new();
            collect_assignments(item, bytes, &mut assigns);
            if assigns.iter().any(|(l, _)| l == &state_var) {
                self_writes += 1;
            }
        }
    }
    let label_writes = label_map
        .values()
        .filter(|l| l.vars_write.iter().any(|(v, _)| v == &state_var))
        .count();

    // Must have >= 3 cases, OR >= 2 cases with explicit state self-transition
    if case_count >= 3 || (case_count >= 2 && (self_writes + label_writes) > 0) {
        let score = case_count * 10 + (self_writes + label_writes) * 25;
        Some((score, state_var))
    } else {
        None
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_state_transitions_in_case(
    node: Node,
    bytes: &[u8],
    from_state: &str,
    state_var: &str,
    state_names: &HashSet<String>,
    label_map: &HashMap<String, &GotoLabelInfo>,
    cond_stack: &mut Vec<String>,
    out: &mut Vec<XRayFsmTransitionDto>,
) {
    match node.kind() {
        "if_statement" => {
            let cond_str = node
                .child_by_field_name("condition")
                .map(|c| truncate_str(&compact_ws(node_text(c, bytes)), 44))
                .unwrap_or_default();
            if let Some(cons) = node.child_by_field_name("consequence") {
                if !cond_str.is_empty() {
                    cond_stack.push(cond_str.clone());
                }
                collect_state_transitions_in_case(
                    cons,
                    bytes,
                    from_state,
                    state_var,
                    state_names,
                    label_map,
                    cond_stack,
                    out,
                );
                if !cond_str.is_empty() {
                    cond_stack.pop();
                }
            }
            if let Some(alt) = node.child_by_field_name("alternative") {
                collect_state_transitions_in_case(
                    alt,
                    bytes,
                    from_state,
                    state_var,
                    state_names,
                    label_map,
                    cond_stack,
                    out,
                );
            }
            return;
        }
        "case_statement" => {
            // Nested switch (like switch(manager_cmd) before main switch)
            let case_val = node
                .child_by_field_name("value")
                .map(|v| compact_ws(node_text(v, bytes)));
            let pushed = if let Some(cv) = case_val {
                if cv != from_state {
                    cond_stack.push(cv);
                    true
                } else {
                    false
                }
            } else {
                false
            };
            let mut cursor = node.walk();
            for ch in node.children(&mut cursor) {
                if node.child_by_field_name("value").map(|v| v.id()) == Some(ch.id()) {
                    continue;
                }
                collect_state_transitions_in_case(
                    ch,
                    bytes,
                    from_state,
                    state_var,
                    state_names,
                    label_map,
                    cond_stack,
                    out,
                );
            }
            if pushed {
                cond_stack.pop();
            }
            return;
        }
        "assignment_expression" => {
            if let (Some(l), Some(r)) = (
                node.child_by_field_name("left"),
                node.child_by_field_name("right"),
            ) {
                if let Some(lv) = normalize_var_expr(l, bytes) {
                    if lv == state_var {
                        let rv = compact_ws(node_text(r, bytes));
                        if state_names.contains(&rv) {
                            let cond = cond_stack
                                .last()
                                .cloned()
                                .unwrap_or_else(|| "主干流转".to_string());
                            let kind = classify_transition_kind(&rv, None);
                            out.push(XRayFsmTransitionDto {
                                from: from_state.to_string(),
                                to: rv,
                                cond,
                                via_label: None,
                                kind,
                            });
                        }
                    }
                }
            }
            return;
        }
        "goto_statement" => {
            if let Some(lbl) = node.child_by_field_name("label") {
                let lname = node_text(lbl, bytes).trim().to_string();
                if let Some(linfo) = label_map.get(&lname) {
                    if let Some((_, target_state)) =
                        linfo.vars_write.iter().find(|(v, _)| v == state_var)
                    {
                        if state_names.contains(target_state) {
                            let cond = cond_stack
                                .last()
                                .cloned()
                                .unwrap_or_else(|| format!("goto {}", lname));
                            let kind = classify_transition_kind(target_state, Some(&lname));
                            out.push(XRayFsmTransitionDto {
                                from: from_state.to_string(),
                                to: target_state.clone(),
                                cond,
                                via_label: Some(lname),
                                kind,
                            });
                        }
                    }
                }
            }
            return;
        }
        _ => {}
    }

    let mut cursor = node.walk();
    for ch in node.children(&mut cursor) {
        collect_state_transitions_in_case(
            ch,
            bytes,
            from_state,
            state_var,
            state_names,
            label_map,
            cond_stack,
            out,
        );
    }
}

fn classify_transition_kind(to_state: &str, via_label: Option<&str>) -> String {
    let up = to_state.to_ascii_uppercase();
    let lbl = via_label.unwrap_or("").to_ascii_uppercase();
    if up.contains("ERR") || up.contains("FAIL") || lbl == "GC" || lbl.contains("ERR") {
        "err".to_string()
    } else if lbl.contains("REJECT") || lbl.contains("ABORT") || up.contains("IDLE") {
        "warn".to_string()
    } else if up.contains("FINISH") || up.contains("DONE") || up.contains("VERIFY") {
        "ok".to_string()
    } else {
        "normal".to_string()
    }
}

fn build_case_summary(
    cname: &str,
    calls: &[String],
    vars_write: &[String],
    comments: &[String],
    transitions: &[XRayFsmTransitionDto],
) -> String {
    if let Some(c) = comments.first() {
        return c.clone();
    }
    let mut parts = Vec::new();
    if !calls.is_empty() {
        parts.push(format!(
            "执行 {}",
            calls.iter().take(2).cloned().collect::<Vec<_>>().join("、")
        ));
    }
    if !vars_write.is_empty() {
        parts.push(format!(
            "更新 {}",
            vars_write
                .iter()
                .take(2)
                .cloned()
                .collect::<Vec<_>>()
                .join("、")
        ));
    }
    if let Some(main_tr) = transitions.iter().find(|t| t.kind != "err") {
        parts.push(format!("流向 {}", main_tr.to));
    }
    if parts.is_empty() {
        format!("处理 {} 状态", cname)
    } else {
        parts.join("；")
    }
}

fn is_early_exit_if(node: Node, bytes: &[u8]) -> Option<XRayGuardDto> {
    if node.kind() != "if_statement" || node.child_by_field_name("alternative").is_some() {
        return None;
    }
    let cons = node.child_by_field_name("consequence")?;
    let line_span = cons.end_position().row.saturating_sub(cons.start_position().row);
    if line_span > 6 {
        return None;
    }
    let exit_expr = find_simple_exit_expr(cons, bytes)?;
    let cond = node
        .child_by_field_name("condition")
        .map(|c| truncate_str(&compact_ws(node_text(c, bytes)), 64))
        .unwrap_or_default();
    Some(XRayGuardDto {
        cond,
        exit: exit_expr,
        line: node.start_position().row + 1,
    })
}

fn find_simple_exit_expr(node: Node, bytes: &[u8]) -> Option<String> {
    match node.kind() {
        "return_statement" | "goto_statement" => {
            Some(truncate_str(&compact_ws(node_text(node, bytes)), 56))
        }
        "compound_statement" => {
            let mut cursor = node.walk();
            let stmts: Vec<Node> = node
                .named_children(&mut cursor)
                .filter(|n| n.kind() != "comment")
                .collect();
            if stmts.len() <= 2 {
                if let Some(last) = stmts.last() {
                    if matches!(last.kind(), "return_statement" | "goto_statement") {
                        return Some(truncate_str(&compact_ws(node_text(*last, bytes)), 56));
                    }
                    // Also detect NVIC_SystemReset() as fatal exit
                    let txt = compact_ws(node_text(*last, bytes));
                    if txt.contains("SystemReset") || txt.contains("StartApp") {
                        return Some(truncate_str(&txt, 56));
                    }
                }
            }
            None
        }
        _ => None,
    }
}

fn build_coarse_steps(
    body: Node,
    bytes: &[u8],
    comments: &[CommentEntry],
    labels: &[GotoLabelInfo],
    fsm_switch_node_id: Option<usize>,
) -> (Vec<XRayStepDto>, Vec<XRayStepDto>) {
    let mut pre_gates = Vec::new();
    let mut steps: Vec<XRayStepDto> = Vec::new();

    let mut cursor = body.walk();
    let children: Vec<Node> = body
        .named_children(&mut cursor)
        .filter(|n| n.kind() != "comment")
        .collect();

    let mut seq_buf: Vec<Node> = Vec::new();
    let mut step_counter = 0usize;
    let mut seen_fsm = false;

    let flush_seq = |buf: &mut Vec<Node>,
                     steps: &mut Vec<XRayStepDto>,
                     pre_gates: &mut Vec<XRayStepDto>,
                     seen_fsm: bool,
                     step_counter: &mut usize| {
        if buf.is_empty() {
            return;
        }
        // Skip pure declaration-only preamble if it has zero calls and zero meaningful assignments
        let all_pure_decls = buf.iter().all(|n| {
            n.kind() == "declaration"
                && collect_unique_calls(*n, bytes, false).is_empty()
                && !node_text(*n, bytes).contains("->")
                && !node_text(*n, bytes).contains('*')
        });
        if all_pure_decls {
            buf.clear();
            return;
        }
        let ls = buf.first().unwrap().start_position().row + 1;
        let le = buf.last().unwrap().end_position().row + 1;
        let mut vars_r = Vec::new();
        let mut vars_w = Vec::new();
        let mut calls = Vec::new();
        let mut ok_exit = None;
        for n in buf.iter() {
            let (r, w) = collect_reads_writes_in_node(*n, bytes, 6);
            for x in r {
                if !vars_r.contains(&x) && vars_r.len() < 6 {
                    vars_r.push(x);
                }
            }
            for x in w {
                if !vars_w.contains(&x) && vars_w.len() < 6 {
                    vars_w.push(x);
                }
            }
            for c in collect_unique_calls(*n, bytes, true) {
                if !calls.contains(&c) && calls.len() < 6 {
                    calls.push(c);
                }
            }
            if n.kind() == "return_statement" {
                ok_exit = Some(truncate_str(&compact_ws(node_text(*n, bytes)), 56));
            }
        }
        let step_comments = comments_in_range(comments, ls, le);
        *step_counter += 1;
        let title = synthesize_step_title(*step_counter, &calls, &vars_w, &step_comments, ok_exit.is_some());
        let brief = synthesize_step_brief(&calls, &vars_r, &vars_w, &step_comments, ok_exit.as_deref());
        let step = XRayStepDto {
            id: format!("step_{}", *step_counter),
            kind: if ok_exit.is_some() {
                "exit".to_string()
            } else {
                "step".to_string()
            },
            title,
            line_start: ls,
            line_end: le,
            loop_cond: None,
            brief,
            vars_read: vars_r,
            vars_write: vars_w,
            calls,
            guards: Vec::new(),
            comments: step_comments,
            ok_exit,
        };
        if fsm_switch_node_id.is_some() && !seen_fsm {
            pre_gates.push(step.clone());
        }
        steps.push(step);
        buf.clear();
    };

    for ch in children {
        if ch.kind() == "labeled_statement" {
            break;
        }

        // 1. Check early-return/goto guard
        if let Some(guard) = is_early_exit_if(ch, bytes) {
            flush_seq(
                &mut seq_buf,
                &mut steps,
                &mut pre_gates,
                seen_fsm,
                &mut step_counter,
            );
            if let Some(prev) = steps.last_mut() {
                if prev.kind == "step" || prev.kind == "loop" {
                    prev.guards.push(guard);
                    continue;
                }
            }
            // Standalone leading guard (e.g. if (reply_phase == NOTIFYEXIT) return;)
            step_counter += 1;
            let (vr, vw) = collect_reads_writes_in_node(ch, bytes, 4);
            let st = XRayStepDto {
                id: format!("step_{}", step_counter),
                kind: "branch".to_string(),
                title: format!("前置门控：{}", truncate_str(&guard.cond, 36)),
                line_start: ch.start_position().row + 1,
                line_end: ch.end_position().row + 1,
                loop_cond: None,
                brief: format!("满足条件时提前出口：{}", guard.exit),
                vars_read: vr,
                vars_write: vw,
                calls: collect_unique_calls(ch, bytes, true),
                guards: vec![guard],
                comments: comments_in_range(
                    comments,
                    ch.start_position().row + 1,
                    ch.end_position().row + 1,
                ),
                ok_exit: None,
            };
            if fsm_switch_node_id.is_some() && !seen_fsm {
                pre_gates.push(st.clone());
            }
            steps.push(st);
            continue;
        }

        // 2. Control-flow blocks
        match ch.kind() {
            "while_statement" | "for_statement" | "do_statement" => {
                flush_seq(
                    &mut seq_buf,
                    &mut steps,
                    &mut pre_gates,
                    seen_fsm,
                    &mut step_counter,
                );
                let ls = ch.start_position().row + 1;
                let le = ch.end_position().row + 1;
                let loop_cond = extract_loop_header(ch, bytes);
                let is_infinite = loop_cond.contains("while (1)")
                    || loop_cond.contains("while(1)")
                    || loop_cond.contains("for (;;)")
                    || loop_cond.contains("for(;;)");

                if is_infinite {
                    if let Some(lbody) = ch.child_by_field_name("body") {
                        let mut lcur = lbody.walk();
                        let inner_stmts: Vec<Node> = lbody
                            .named_children(&mut lcur)
                            .filter(|n| n.kind() != "comment")
                            .collect();
                        if inner_stmts.len() >= 2 {
                            for (i, inner) in inner_stmts.iter().enumerate() {
                                let ils = inner.start_position().row + 1;
                                let ile = inner.end_position().row + 1;
                                let (vr, vw) = collect_reads_writes_in_node(*inner, bytes, 5);
                                let calls = collect_unique_calls(*inner, bytes, true);
                                let cmt = comments_in_range(comments, ils, ile);
                                let guard = is_early_exit_if(*inner, bytes);
                                step_counter += 1;
                                let kind = if i == 0 {
                                    "loop".to_string()
                                } else {
                                    "loop_item".to_string()
                                };
                                let title = if inner.kind() == "if_statement" {
                                    let cond = inner
                                        .child_by_field_name("condition")
                                        .map(|c| truncate_str(&compact_ws(node_text(c, bytes)), 42))
                                        .unwrap_or_default();
                                    format!("循环分支 ◇ {}", cond)
                                } else {
                                    synthesize_step_title(step_counter, &calls, &vw, &cmt, false)
                                };
                                let brief = synthesize_step_brief(&calls, &vr, &vw, &cmt, None);
                                steps.push(XRayStepDto {
                                    id: format!("step_{}", step_counter),
                                    kind,
                                    title,
                                    line_start: ils,
                                    line_end: ile,
                                    loop_cond: if i == 0 {
                                        Some(loop_cond.clone())
                                    } else {
                                        None
                                    },
                                    brief,
                                    vars_read: vr,
                                    vars_write: vw,
                                    calls,
                                    guards: guard.into_iter().collect(),
                                    comments: cmt,
                                    ok_exit: None,
                                });
                            }
                            continue;
                        }
                    }
                }

                // Compact loop (e.g. for copy loop in Jump2App)
                let (vr, vw) = collect_reads_writes_in_node(ch, bytes, 6);
                let calls = collect_unique_calls(ch, bytes, true);
                let cmt = comments_in_range(comments, ls, le);
                step_counter += 1;
                let title = if let Some(first_c) = cmt.first() {
                    format!("循环：{}", truncate_str(first_c, 32))
                } else if !calls.is_empty() {
                    format!("循环执行 {}", calls[0])
                } else {
                    format!("循环处理（{}）", truncate_str(&loop_cond, 32))
                };
                let brief = synthesize_step_brief(&calls, &vr, &vw, &cmt, None);
                steps.push(XRayStepDto {
                    id: format!("step_{}", step_counter),
                    kind: "loop".to_string(),
                    title,
                    line_start: ls,
                    line_end: le,
                    loop_cond: Some(loop_cond),
                    brief,
                    vars_read: vr,
                    vars_write: vw,
                    calls,
                    guards: Vec::new(),
                    comments: cmt,
                    ok_exit: None,
                });
            }
            "switch_statement" => {
                flush_seq(
                    &mut seq_buf,
                    &mut steps,
                    &mut pre_gates,
                    seen_fsm,
                    &mut step_counter,
                );
                if fsm_switch_node_id == Some(ch.id()) {
                    seen_fsm = true;
                }
                let ls = ch.start_position().row + 1;
                let le = ch.end_position().row + 1;
                let sw_expr = ch
                    .child_by_field_name("condition")
                    .map(|c| compact_ws(node_text(c, bytes)))
                    .unwrap_or_else(|| "(state)".to_string());
                let (vr, vw) = collect_reads_writes_in_node(ch, bytes, 6);
                let calls = collect_unique_calls(ch, bytes, true)
                    .into_iter()
                    .take(6)
                    .collect::<Vec<_>>();
                let cmt = comments_in_range(comments, ls, le);
                let mut case_names = Vec::new();
                if let Some(sb) = ch.child_by_field_name("body") {
                    let mut sc = sb.walk();
                    for it in sb.named_children(&mut sc) {
                        if it.kind() == "case_statement" {
                            if let Some(v) = it.child_by_field_name("value") {
                                case_names.push(compact_ws(node_text(v, bytes)));
                            }
                        }
                    }
                }
                step_counter += 1;
                let title = format!("状态/分支调度 switch {}", truncate_str(&sw_expr, 32));
                let brief = if case_names.is_empty() {
                    synthesize_step_brief(&calls, &vr, &vw, &cmt, None)
                } else {
                    format!(
                        "覆盖 {} 个分支：{}",
                        case_names.len(),
                        case_names.iter().take(6).cloned().collect::<Vec<_>>().join(" → ")
                    )
                };
                steps.push(XRayStepDto {
                    id: format!("step_{}", step_counter),
                    kind: "branch".to_string(),
                    title,
                    line_start: ls,
                    line_end: le,
                    loop_cond: None,
                    brief,
                    vars_read: vr,
                    vars_write: vw,
                    calls,
                    guards: Vec::new(),
                    comments: cmt,
                    ok_exit: None,
                });
            }
            "if_statement" => {
                flush_seq(
                    &mut seq_buf,
                    &mut steps,
                    &mut pre_gates,
                    seen_fsm,
                    &mut step_counter,
                );
                let ls = ch.start_position().row + 1;
                let le = ch.end_position().row + 1;
                let cond = ch
                    .child_by_field_name("condition")
                    .map(|c| truncate_str(&compact_ws(node_text(c, bytes)), 48))
                    .unwrap_or_default();
                let (vr, vw) = collect_reads_writes_in_node(ch, bytes, 6);
                let calls = collect_unique_calls(ch, bytes, true)
                    .into_iter()
                    .take(6)
                    .collect::<Vec<_>>();
                let cmt = comments_in_range(comments, ls, le);

                // Detect if/else return pattern (like CRC check at end of DecodeData)
                let mut ok_exit = None;
                let mut guards = Vec::new();
                if let (Some(cons), Some(alt)) = (
                    ch.child_by_field_name("consequence"),
                    ch.child_by_field_name("alternative"),
                ) {
                    if let Some(ex1) = find_simple_exit_expr(cons, bytes) {
                        ok_exit = Some(format!("if {} → {}", cond, ex1));
                    }
                    if let Some(ex2) = find_simple_exit_expr(alt, bytes) {
                        guards.push(XRayGuardDto {
                            cond: format!("else (!{})", cond),
                            exit: ex2,
                            line: alt.start_position().row + 1,
                        });
                    }
                }

                step_counter += 1;
                let title = format!("条件分支 ◇ {}", cond);
                let brief = synthesize_step_brief(&calls, &vr, &vw, &cmt, ok_exit.as_deref());
                let st = XRayStepDto {
                    id: format!("step_{}", step_counter),
                    kind: if ok_exit.is_some() {
                        "exit".to_string()
                    } else {
                        "branch".to_string()
                    },
                    title,
                    line_start: ls,
                    line_end: le,
                    loop_cond: None,
                    brief,
                    vars_read: vr,
                    vars_write: vw,
                    calls,
                    guards,
                    comments: cmt,
                    ok_exit,
                };
                if fsm_switch_node_id.is_some() && !seen_fsm {
                    pre_gates.push(st.clone());
                }
                steps.push(st);
            }
            _ => {
                seq_buf.push(ch);
            }
        }
    }

    flush_seq(
        &mut seq_buf,
        &mut steps,
        &mut pre_gates,
        seen_fsm,
        &mut step_counter,
    );

    // Append goto labels summary step if present
    if !labels.is_empty() {
        step_counter += 1;
        let ls = labels.first().unwrap().line_start;
        let le = labels.last().unwrap().line_end;
        let lbl_names: Vec<String> = labels.iter().map(|l| l.name.clone()).collect();
        let brief = labels
            .iter()
            .map(|l| format!("{}: {}", l.name, l.summary))
            .collect::<Vec<_>>()
            .join(" | ");
        let mut calls = Vec::new();
        let mut vars_w = Vec::new();
        for l in labels {
            for c in &l.calls {
                if !calls.contains(c) && calls.len() < 6 {
                    calls.push(c.clone());
                }
            }
            for (v, _) in &l.vars_write {
                if !vars_w.contains(v) && vars_w.len() < 6 {
                    vars_w.push(v.clone());
                }
            }
        }
        steps.push(XRayStepDto {
            id: format!("step_{}", step_counter),
            kind: "label_group".to_string(),
            title: format!("统一出口标签（{}）", lbl_names.join(" / ")),
            line_start: ls,
            line_end: le,
            loop_cond: None,
            brief: truncate_str(&brief, 180),
            vars_read: Vec::new(),
            vars_write: vars_w,
            calls,
            guards: Vec::new(),
            comments: labels
                .iter()
                .flat_map(|l| l.comments.iter().cloned())
                .take(3)
                .collect(),
            ok_exit: None,
        });
    }

    (pre_gates, steps)
}

fn extract_loop_header(node: Node, bytes: &[u8]) -> String {
    match node.kind() {
        "while_statement" => {
            let cond = node
                .child_by_field_name("condition")
                .map(|c| compact_ws(node_text(c, bytes)))
                .unwrap_or_else(|| "(...)".to_string());
            format!("while {}", truncate_str(&cond, 48))
        }
        "do_statement" => {
            let cond = node
                .child_by_field_name("condition")
                .map(|c| compact_ws(node_text(c, bytes)))
                .unwrap_or_else(|| "(...)".to_string());
            format!("do ... while {}", truncate_str(&cond, 44))
        }
        "for_statement" => {
            let init = node
                .child_by_field_name("initializer")
                .map(|c| compact_ws(node_text(c, bytes)).trim_end_matches(';').to_string())
                .unwrap_or_default();
            let cond = node
                .child_by_field_name("condition")
                .map(|c| compact_ws(node_text(c, bytes)))
                .unwrap_or_default();
            let upd = node
                .child_by_field_name("update")
                .map(|c| compact_ws(node_text(c, bytes)))
                .unwrap_or_default();
            truncate_str(&format!("for ({}; {}; {})", init, cond, upd), 56)
        }
        _ => "loop".to_string(),
    }
}

fn synthesize_step_title(
    idx: usize,
    calls: &[String],
    vars_w: &[String],
    comments: &[String],
    is_exit: bool,
) -> String {
    if let Some(c) = comments.first() {
        return format!("步骤 {} · {}", idx, truncate_str(c, 34));
    }
    if is_exit && !calls.is_empty() {
        return format!("步骤 {} · 调用 {} 并返回", idx, calls[0]);
    }
    if !calls.is_empty() {
        let preview = calls.iter().take(2).cloned().collect::<Vec<_>>().join(" / ");
        return format!("步骤 {} · 调用 {}", idx, truncate_str(&preview, 42));
    }
    if !vars_w.is_empty() {
        let preview = vars_w.iter().take(2).cloned().collect::<Vec<_>>().join("、");
        return format!("步骤 {} · 更新 {}", idx, truncate_str(&preview, 40));
    }
    format!("步骤 {} · 核心执行段", idx)
}

fn synthesize_step_brief(
    calls: &[String],
    vars_r: &[String],
    vars_w: &[String],
    comments: &[String],
    ok_exit: Option<&str>,
) -> String {
    let mut parts = Vec::new();
    if let Some(c) = comments.first() {
        parts.push(c.clone());
    }
    if !calls.is_empty() {
        parts.push(format!(
            "调用 {}",
            calls.iter().take(3).cloned().collect::<Vec<_>>().join("、")
        ));
    }
    if !vars_w.is_empty() {
        parts.push(format!(
            "写入 {}",
            vars_w.iter().take(3).cloned().collect::<Vec<_>>().join("、")
        ));
    } else if !vars_r.is_empty() {
        parts.push(format!(
            "读取 {}",
            vars_r.iter().take(3).cloned().collect::<Vec<_>>().join("、")
        ));
    }
    if let Some(ex) = ok_exit {
        parts.push(format!("出口 {}", ex));
    }
    if parts.is_empty() {
        "执行顺序控制与局部运算".to_string()
    } else {
        parts.join("；")
    }
}

fn build_core_vars(
    stats: &HashMap<String, VarStats>,
    params: &HashSet<String>,
    fsm: Option<&XRayFsmDto>,
) -> Vec<XRayVarDto> {
    let fsm_var = fsm.map(|f| f.state_var.as_str());
    let mut ranked: Vec<(usize, String, &VarStats)> = stats
        .iter()
        .filter(|(_, st)| (st.reads + st.writes) >= 1)
        .map(|(name, st)| {
            let mut score = st.reads + st.writes * 2;
            if Some(name.as_str()) == fsm_var || st.in_switch {
                score += 100;
            }
            if st.in_cond {
                score += 12;
            }
            if st.const_cmp_count >= 2 {
                score += 20;
            }
            if name.contains("->") {
                score += 6;
            }
            if params.contains(name) || name.starts_with('*') {
                score += 5;
            }
            (score, name.clone(), st)
        })
        .collect();

    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

    ranked
        .into_iter()
        .take(10)
        .map(|(_, name, st)| {
            let role = if Some(name.as_str()) == fsm_var || st.in_switch {
                "主状态机变量".to_string()
            } else if st.const_cmp_count >= 2 && st.writes > 0 {
                "子状态/阶段变量".to_string()
            } else if name.starts_with('*') {
                "出参指针写回".to_string()
            } else if params.contains(&name) {
                "函数输入参数".to_string()
            } else if st.in_cond && st.writes > 0 {
                "流控/状态标记".to_string()
            } else if name.contains("->") {
                "上下文/寄存器字段".to_string()
            } else {
                "核心局部变量".to_string()
            };

            let summary = if Some(name.as_str()) == fsm_var {
                format!(
                    "驱动 switch({}) 状态流转（读 {} / 写 {}）",
                    name, st.reads, st.writes
                )
            } else if st.in_cond && st.writes > 0 {
                format!("参与分支条件判定且在函数内被更新（读 {} / 写 {}）", st.reads, st.writes)
            } else if st.writes == 0 {
                format!("只读输入/参考上下文（读 {} 次）", st.reads)
            } else if st.reads == 0 {
                format!("结果输出/硬件寄存器写入（写 {} 次）", st.writes)
            } else {
                format!("贯穿核心逻辑读写（读 {} / 写 {}）", st.reads, st.writes)
            };

            XRayVarDto {
                name,
                role,
                reads: st.reads,
                writes: st.writes,
                summary,
            }
        })
        .collect()
}

fn build_exits(body: Node, bytes: &[u8], labels: &[GotoLabelInfo]) -> Vec<XRayExitDto> {
    let mut exits = Vec::new();

    // 1. Add goto labels first (high value for embedded C)
    for l in labels {
        let low = l.name.to_ascii_lowercase();
        let kind = if low == "gc" || low.contains("err") || low.contains("fail") {
            "err"
        } else if low.contains("reject") || low.contains("ignore") {
            "warn"
        } else {
            "goto_label"
        };
        exits.push(XRayExitDto {
            kind: kind.to_string(),
            label: format!("{}:", l.name),
            expr: format!("goto {} (L{})", l.name, l.line_start),
            line: l.line_start,
            cond: l.summary.clone(),
        });
    }

    // 2. Collect return statements & SystemReset / StartApp calls (capped at 12)
    let mut stack = vec![(body, String::new())];
    while let Some((n, cond)) = stack.pop() {
        match n.kind() {
            "if_statement" => {
                let cstr = n
                    .child_by_field_name("condition")
                    .map(|c| truncate_str(&compact_ws(node_text(c, bytes)), 46))
                    .unwrap_or_default();
                if let Some(alt) = n.child_by_field_name("alternative") {
                    stack.push((alt, format!("else (!{})", cstr)));
                }
                if let Some(cons) = n.child_by_field_name("consequence") {
                    stack.push((cons, cstr));
                }
                continue;
            }
            "return_statement" => {
                let expr = truncate_str(&compact_ws(node_text(n, bytes)), 52);
                let up = expr.to_ascii_uppercase();
                let kind = if up.contains("ERR") || up.contains("FAIL") || up.contains("INVALID") {
                    "err"
                } else if up.contains("OK") || expr == "return;" {
                    "ok"
                } else {
                    "warn"
                };
                exits.push(XRayExitDto {
                    kind: kind.to_string(),
                    label: "return".to_string(),
                    expr,
                    line: n.start_position().row + 1,
                    cond: if cond.is_empty() {
                        "主干返回".to_string()
                    } else {
                        cond
                    },
                });
                if exits.len() >= 14 {
                    break;
                }
                continue;
            }
            "call_expression" => {
                if let Some(f) = n.child_by_field_name("function") {
                    let fname = node_text(f, bytes);
                    if fname.contains("SystemReset") || fname.contains("StartApp") {
                        exits.push(XRayExitDto {
                            kind: if fname.contains("StartApp") {
                                "ok".to_string()
                            } else {
                                "warn".to_string()
                            },
                            label: "系统跳转/复位".to_string(),
                            expr: truncate_str(&compact_ws(node_text(n, bytes)), 52),
                            line: n.start_position().row + 1,
                            cond: if cond.is_empty() {
                                "直接执行".to_string()
                            } else {
                                cond.clone()
                            },
                        });
                    }
                }
            }
            _ => {}
        }
        let mut cursor = n.walk();
        let chs: Vec<_> = n.children(&mut cursor).collect();
        for ch in chs.into_iter().rev() {
            stack.push((ch, cond.clone()));
        }
    }

    exits
}

fn classify_pattern(
    fsm: &Option<XRayFsmDto>,
    steps: &[XRayStepDto],
    exits: &[XRayExitDto],
) -> (String, String) {
    if let Some(f) = fsm {
        return (
            "FSM".to_string(),
            format!(
                "识别形态：状态机调度（switch {} · {} 个状态）",
                f.state_var,
                f.states.len()
            ),
        );
    }
    let has_infinite_loop = steps.iter().any(|s| {
        s.loop_cond
            .as_deref()
            .map(|c| c.contains("while (1)") || c.contains("while(1)") || c.contains("for (;;)"))
            .unwrap_or(false)
    });
    if has_infinite_loop {
        return (
            "LOOP_DISPATCH".to_string(),
            "识别形态：初始化 + while(1) 主循环调度".to_string(),
        );
    }
    let guard_count: usize = steps.iter().map(|s| s.guards.len()).sum();
    if guard_count >= 2 || exits.iter().filter(|e| e.kind == "err").count() >= 3 {
        return (
            "GUARD_PIPELINE".to_string(),
            format!("识别形态：多级守卫校验流水线（{} 处早退守卫）", guard_count.max(1)),
        );
    }
    (
        "STEP_FLOW".to_string(),
        format!("识别形态：顺序步骤与分支流程（{} 个主干步骤）", steps.len()),
    )
}

fn build_badges(
    pattern: &str,
    calls: &[String],
    var_stats: &HashMap<String, VarStats>,
    labels: &[GotoLabelInfo],
) -> Vec<String> {
    let mut badges = Vec::new();
    match pattern {
        "FSM" => badges.push("🔄 状态机调度".to_string()),
        "LOOP_DISPATCH" => badges.push("🔁 主循环调度".to_string()),
        "GUARD_PIPELINE" => badges.push("🛡️ 多级守卫校验".to_string()),
        _ => badges.push("🧭 顺序步骤流程".to_string()),
    }
    let joined_calls = calls.join(" ").to_ascii_lowercase();
    let joined_vars = var_stats.keys().cloned().collect::<Vec<_>>().join(" ").to_ascii_lowercase();
    if joined_calls.contains("transmit")
        || joined_calls.contains("receive")
        || joined_calls.contains("rxdone")
        || joined_calls.contains("txdone")
        || joined_calls.contains("uart")
        || joined_calls.contains("i2c")
        || joined_calls.contains("spi")
        || joined_calls.contains("usb")
    {
        badges.push("📡 通信收发".to_string());
    }
    if joined_calls.contains("flash")
        || joined_calls.contains("erase")
        || joined_calls.contains("writeslot")
        || joined_calls.contains("program")
    {
        badges.push("💾 Flash 擦写".to_string());
    }
    if joined_calls.contains("crc")
        || joined_calls.contains("verify")
        || joined_calls.contains("signature")
        || joined_calls.contains("decode")
    {
        badges.push("🔐 解包与校验".to_string());
    }
    if joined_calls.contains("systemreset")
        || joined_calls.contains("startapp")
        || joined_calls.contains("jump")
    {
        badges.push("⚡ 跳转/系统复位".to_string());
    }
    if joined_vars.contains("nvic")
        || joined_vars.contains("systick")
        || joined_vars.contains("scb")
        || joined_calls.contains("__disable_irq")
    {
        badges.push("⚙️ 内核/寄存器操作".to_string());
    }
    if !labels.is_empty() {
        badges.push(format!("🏷️ {} 个 goto 汇聚出口", labels.len()));
    }
    badges
}

fn build_summary(
    name: &str,
    pattern: &str,
    fsm: &Option<XRayFsmDto>,
    steps: &[XRayStepDto],
    core_vars: &[XRayVarDto],
    calls: &[String],
    exits: &[XRayExitDto],
) -> String {
    let top_vars: Vec<String> = core_vars.iter().take(3).map(|v| v.name.clone()).collect();
    let top_calls: Vec<String> = calls.iter().take(3).cloned().collect();
    match pattern {
        "FSM" => {
            let f = fsm.as_ref().unwrap();
            format!(
                "{}() 围绕 {} 驱动 {} 个状态流转（{} 条转移路径），核心变量 {}，主要调用 {}。",
                name,
                f.state_var,
                f.states.len(),
                f.transitions.len(),
                if top_vars.is_empty() { "见下方变量列表".to_string() } else { top_vars.join("、") },
                if top_calls.is_empty() { "内部状态运算".to_string() } else { top_calls.join("、") }
            )
        }
        "LOOP_DISPATCH" => format!(
            "{}() 初始化后进入主循环持续轮询调度，核心围绕 {}，主要调用 {}。",
            name,
            if top_vars.is_empty() { "上下文变量".to_string() } else { top_vars.join("、") },
            if top_calls.is_empty() { "循环逻辑".to_string() } else { top_calls.join("、") }
        ),
        "GUARD_PIPELINE" => format!(
            "{}() 为多级校验流水线（共 {} 个主干步骤、{} 个出口），核心核对 {}。",
            name,
            steps.len(),
            exits.len(),
            if top_vars.is_empty() { "输入参数".to_string() } else { top_vars.join("、") }
        ),
        _ => format!(
            "{}() 按 {} 个主干步骤顺序执行，涉及变量 {}，关键调用 {}。",
            name,
            steps.len(),
            if top_vars.is_empty() { "无".to_string() } else { top_vars.join("、") },
            if top_calls.is_empty() { "本地运算/寄存器操作".to_string() } else { top_calls.join("、") }
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_function_xray_fsm_loop_and_guard_patterns() {
        let dir = tempfile::tempdir().unwrap();
        let src_path = dir.path().join("demo.c");
        let code = r#"
typedef enum {
    ST_IDLE = 0,
    ST_WAIT_INFO,
    ST_ERASE,
    ST_WRITE,
    ST_ERROR
} state_t;

typedef struct {
    state_t machine;
    int ready;
    int err;
} ctx_t;

void iap_fsm_loop(ctx_t *ctx) {
    if (!ctx) return;
    switch (ctx->machine) {
        case ST_IDLE:
            if (ctx->ready) {
                ctx->machine = ST_WAIT_INFO;
            }
            break;
        case ST_WAIT_INFO:
            if (ctx->err) goto GC;
            ctx->machine = ST_ERASE;
            break;
        case ST_ERASE:
            if (ctx->err) goto GC;
            ctx->machine = ST_WRITE;
            break;
        case ST_WRITE:
            ctx->machine = ST_IDLE;
            break;
        case ST_ERROR:
            ctx->err = 0;
            ctx->machine = ST_IDLE;
            break;
    }
    return;
GC:
    ctx->machine = ST_ERROR;
}

void bl_loop(ctx_t *ctx) {
    while (1) {
        iap_fsm_loop(ctx);
    }
}

int decode_pkt(const unsigned char *buf, int len) {
    if (!buf) return -1;
    if (len < 4) return -2;
    if (buf[0] != 0xAA) return -3;
    if (buf[1] != 0x55) return -4;
    return len;
}
"#;
        fs::write(&src_path, code).unwrap();
        let defines = HashMap::new();

        let fsm_res = analyze_function_xray(
            "sym:iap_fsm_loop",
            "iap_fsm_loop",
            "void iap_fsm_loop(ctx_t *ctx)",
            "demo.c",
            &src_path,
            16,
            43,
            &defines,
            false,
        )
        .expect("FSM xray should succeed");
        assert_eq!(fsm_res.pattern, "FSM");
        let fsm = fsm_res.fsm.expect("must detect FSM");
        assert_eq!(fsm.state_var, "ctx->machine");
        assert!(fsm.states.len() >= 5);
        assert!(
            fsm.transitions.iter().any(|t| t.to == "ST_ERROR" && t.via_label.as_deref() == Some("GC")),
            "must resolve goto GC -> ST_ERROR"
        );
        assert!(!fsm_res.pre_gates.is_empty());

        let loop_res = analyze_function_xray(
            "sym:bl_loop",
            "bl_loop",
            "void bl_loop(ctx_t *ctx)",
            "demo.c",
            &src_path,
            45,
            49,
            &defines,
            false,
        )
        .expect("Loop xray should succeed");
        assert_eq!(loop_res.pattern, "LOOP_DISPATCH");

        let guard_res = analyze_function_xray(
            "sym:decode_pkt",
            "decode_pkt",
            "int decode_pkt(const unsigned char *buf, int len)",
            "demo.c",
            &src_path,
            51,
            57,
            &defines,
            false,
        )
        .expect("Guard pipeline xray should succeed");
        assert_eq!(guard_res.pattern, "GUARD_PIPELINE");
        assert!(guard_res.exits.len() >= 4);
    }
}
