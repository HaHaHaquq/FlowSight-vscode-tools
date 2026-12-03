use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Copy)]
enum BranchState {
    Active,
    Inactive,
    UnknownKeep,
}

#[derive(Debug, Clone, Copy)]
struct PpFrame {
    parent_active: bool,
    current: BranchState,
    taken_any: bool,
    strip_directives: bool,
}

#[derive(Debug, Clone)]
pub struct PruneResult {
    pub pruned_source: String,
    pub pruned_lines: usize,
}

/// Evaluate a C/C++ preprocessor condition expression against known defines.
/// Supports `#if 0/1`, `defined(X)`, `IS_ENABLED(CONFIG_X)`, `IS_BUILTIN(...)`, `IS_MODULE(...)`,
/// integer comparisons (`==`, `!=`, `<`, `<=`, `>`, `>=`), boolean ops (`&&`, `||`, `!`).
/// Returns `None` if unknown (conservatively kept).
pub fn eval_pp_expr(
    expr: &str,
    defines: &HashMap<String, Option<String>>,
    strict_macros: bool,
) -> Option<bool> {
    let s = strip_inline_comment(expr).trim();
    if s.is_empty() {
        return None;
    }
    let s = strip_outer_parens(s);

    if let Some((lhs, rhs)) = split_top_level(s, "||") {
        let l = eval_pp_expr(lhs, defines, strict_macros);
        let r = eval_pp_expr(rhs, defines, strict_macros);
        return match (l, r) {
            (Some(true), _) | (_, Some(true)) => Some(true),
            (Some(false), Some(false)) => Some(false),
            _ => None,
        };
    }

    if let Some((lhs, rhs)) = split_top_level(s, "&&") {
        let l = eval_pp_expr(lhs, defines, strict_macros);
        let r = eval_pp_expr(rhs, defines, strict_macros);
        return match (l, r) {
            (Some(false), _) | (_, Some(false)) => Some(false),
            (Some(true), Some(true)) => Some(true),
            _ => None,
        };
    }

    if let Some(rest) = s.strip_prefix('!') {
        if !rest.starts_with('=') {
            return eval_pp_expr(rest.trim(), defines, strict_macros).map(|v| !v);
        }
    }

    // Handle Linux kernel IS_ENABLED(CONFIG_FOO), IS_BUILTIN(CONFIG_FOO), IS_MODULE(CONFIG_FOO)
    for k_macro in ["IS_ENABLED", "IS_BUILTIN", "IS_MODULE", "IS_REACHABLE"] {
        if let Some(rest) = s.strip_prefix(k_macro) {
            let after = rest.trim();
            if after.starts_with('(') && after.ends_with(')') {
                let inner = after[1..after.len() - 1].trim();
                if is_ident(inner) {
                    if let Some(v_opt) = defines.get(inner) {
                        let enabled = match v_opt {
                            Some(v) => v != "0" && v != "n",
                            None => true,
                        };
                        if k_macro == "IS_MODULE" {
                            let mod_key = format!("{}_MODULE", inner);
                            return Some(defines.contains_key(&mod_key) || v_opt.as_deref() == Some("m"));
                        }
                        return Some(enabled);
                    }
                    let mod_key = format!("{}_MODULE", inner);
                    if defines.contains_key(&mod_key) {
                        return Some(k_macro != "IS_BUILTIN");
                    }
                    return if strict_macros { Some(false) } else { None };
                }
            }
        }
    }

    if let Some(rest) = s.strip_prefix("defined") {
        let after = rest.trim();
        if after.starts_with('(') || rest.starts_with(char::is_whitespace) {
            let ident = after.trim_start_matches('(').trim_end_matches(')').trim();
            if is_ident(ident) {
                if defines.contains_key(ident) {
                    return Some(true);
                }
                return if strict_macros { Some(false) } else { None };
            }
        }
    }

    for (op, cmp_fn) in [
        ("==", (|a: i64, b: i64| a == b) as fn(i64, i64) -> bool),
        ("!=", |a, b| a != b),
        ("<=", |a, b| a <= b),
        (">=", |a, b| a >= b),
        ("<", |a, b| a < b),
        (">", |a, b| a > b),
    ] {
        if let Some((lhs, rhs)) = split_top_level(s, op) {
            let l = eval_pp_int(lhs, defines)?;
            let r = eval_pp_int(rhs, defines)?;
            return Some(cmp_fn(l, r));
        }
    }

    if let Some(num) = eval_pp_int(s, defines) {
        return Some(num != 0);
    }

    None
}

pub fn eval_pp_int(tok: &str, defines: &HashMap<String, Option<String>>) -> Option<i64> {
    let t = strip_outer_parens(tok.trim());
    if let Some(hex) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        let clean = hex.trim_end_matches(|c| matches!(c, 'u' | 'U' | 'l' | 'L'));
        return i64::from_str_radix(clean, 16).ok();
    }
    let clean_dec = t.trim_end_matches(|c| matches!(c, 'u' | 'U' | 'l' | 'L'));
    if let Ok(n) = clean_dec.parse::<i64>() {
        return Some(n);
    }
    if is_ident(t) {
        if let Some(val_opt) = defines.get(t) {
            return match val_opt {
                Some(v) => eval_pp_int(v, defines).or(Some(1)),
                None => Some(1),
            };
        }
    }
    None
}

/// Evaluate simple integer constant arithmetic expressions for `#define` and array dimensions,
/// e.g. `(512 * 2)`, `1U << 10`, `0x100 + 16`.
pub fn eval_const_expr(expr: &str, consts: &HashMap<String, i64>) -> Option<i64> {
    let s = strip_inline_comment(expr).trim();
    if s.is_empty() {
        return None;
    }
    let s = strip_outer_parens(s);

    if let Some((lhs, rhs)) = split_top_level(s, "<<") {
        let l = eval_const_expr(lhs, consts)?;
        let r = eval_const_expr(rhs, consts)?;
        return l.checked_shl(r as u32);
    }
    if let Some((lhs, rhs)) = split_top_level(s, ">>") {
        let l = eval_const_expr(lhs, consts)?;
        let r = eval_const_expr(rhs, consts)?;
        return l.checked_shr(r as u32);
    }
    if let Some((lhs, rhs)) = split_top_level_rhs(s, "+") {
        if !lhs.is_empty() {
            return eval_const_expr(lhs, consts)?.checked_add(eval_const_expr(rhs, consts)?);
        }
    }
    if let Some((lhs, rhs)) = split_top_level_rhs(s, "-") {
        if !lhs.is_empty() {
            return eval_const_expr(lhs, consts)?.checked_sub(eval_const_expr(rhs, consts)?);
        }
    }
    if let Some((lhs, rhs)) = split_top_level_rhs(s, "*") {
        return eval_const_expr(lhs, consts)?.checked_mul(eval_const_expr(rhs, consts)?);
    }
    if let Some((lhs, rhs)) = split_top_level_rhs(s, "/") {
        let d = eval_const_expr(rhs, consts)?;
        if d != 0 {
            return eval_const_expr(lhs, consts)?.checked_div(d);
        }
    }

    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        let clean = hex.trim_end_matches(|c| matches!(c, 'u' | 'U' | 'l' | 'L'));
        return i64::from_str_radix(clean, 16).ok();
    }
    let clean_dec = s.trim_end_matches(|c| matches!(c, 'u' | 'U' | 'l' | 'L'));
    if let Ok(n) = clean_dec.parse::<i64>() {
        return Some(n);
    }
    if is_ident(s) {
        return consts.get(s).copied();
    }
    None
}

/// Prune inactive `#if/#ifdef/#ifndef/#elif/#else/#endif` branches while strictly preserving
/// 1-based line numbers by replacing inactive lines with empty lines (`""`).
pub fn prune_inactive_branches(
    source: &str,
    known_defines: &HashMap<String, Option<String>>,
    strict_project_macros: bool,
) -> PruneResult {
    // Split preserving exact line count (split('\n') avoids trailing newline ambiguity)
    let raw_lines: Vec<&str> = source.split('\n').collect();
    let mut out_lines: Vec<String> = Vec::with_capacity(raw_lines.len());
    let mut stack: Vec<PpFrame> = Vec::new();
    let mut pruned_lines = 0usize;
    let mut paren_depth: i32 = 0;
    let mut in_block_comment = false;

    let mut live_defines = known_defines.clone();
    let mut undefs: HashSet<String> = HashSet::new();

    let is_strict_macro = |ident: &str| -> bool {
        if !strict_project_macros {
            return false;
        }
        let up = ident.to_ascii_uppercase();
        up.starts_with("CONFIG_")
            || up.starts_with("STM32")
            || up.starts_with("GD32")
            || up.starts_with("APM32")
            || up.starts_with("MH19")
            || up.starts_with("MH20")
            || up.starts_with("MH21")
            || up.starts_with("MH24")
            || up.starts_with("CH32")
            || up.starts_with("HC32")
            || up.starts_with("N32")
            || up.starts_with("NRF5")
            || up.starts_with("ESP32")
            || up.starts_with("USE_")
            || up.starts_with("ENABLE_")
            || up.starts_with("BOARD_")
            || up.starts_with("MCU_")
            || up.starts_with("CHIP_")
            || up.starts_with("SOC_")
    };

    for raw_line in raw_lines {
        let trimmed = raw_line.trim();
        let parent_active = stack
            .last()
            .map(|f| f.parent_active && !matches!(f.current, BranchState::Inactive))
            .unwrap_or(true);

        // Ignore pseudo-directives inside multi-line `/* ... */` block comments!
        if in_block_comment {
            if parent_active {
                update_paren_depth_safe(raw_line, &mut paren_depth, &mut in_block_comment);
                out_lines.push(raw_line.to_string());
            } else {
                // Still advance block-comment close marker `*/` even inside inactive branch
                let mut dummy_depth = paren_depth;
                update_paren_depth_safe(raw_line, &mut dummy_depth, &mut in_block_comment);
                pruned_lines += 1;
                out_lines.push(String::new());
            }
            continue;
        }

        if let Some(rest) = strip_pp_directive(trimmed, "ifdef") {
            let ident = strip_inline_comment(rest).trim();
            let state = if !parent_active {
                BranchState::Inactive
            } else if live_defines.contains_key(ident) {
                BranchState::Active
            } else if undefs.contains(ident) || is_strict_macro(ident) {
                BranchState::Inactive
            } else if paren_depth > 0 {
                BranchState::Active
            } else {
                BranchState::UnknownKeep
            };
            let strip_directives = !matches!(state, BranchState::UnknownKeep) || paren_depth > 0;
            stack.push(PpFrame {
                parent_active,
                current: state,
                taken_any: matches!(state, BranchState::Active),
                strip_directives,
            });
            out_lines.push(if strip_directives {
                String::new()
            } else {
                raw_line.to_string()
            });
            continue;
        }

        if let Some(rest) = strip_pp_directive(trimmed, "ifndef") {
            let ident = strip_inline_comment(rest).trim();
            let state = if !parent_active {
                BranchState::Inactive
            } else if live_defines.contains_key(ident) {
                BranchState::Inactive
            } else if undefs.contains(ident) || is_strict_macro(ident) || paren_depth > 0 {
                BranchState::Active
            } else {
                BranchState::UnknownKeep
            };
            let strip_directives = !matches!(state, BranchState::UnknownKeep) || paren_depth > 0;
            stack.push(PpFrame {
                parent_active,
                current: state,
                taken_any: matches!(state, BranchState::Active),
                strip_directives,
            });
            out_lines.push(if strip_directives {
                String::new()
            } else {
                raw_line.to_string()
            });
            continue;
        }

        if let Some(rest) = strip_pp_directive_expr(trimmed, "if") {
            let eval = if !parent_active {
                Some(false)
            } else {
                eval_pp_expr(rest, &live_defines, strict_project_macros)
            };
            let state = match eval {
                Some(true) => BranchState::Active,
                Some(false) => BranchState::Inactive,
                None if paren_depth > 0 => BranchState::Active,
                None => BranchState::UnknownKeep,
            };
            let strip_directives = !matches!(state, BranchState::UnknownKeep) || paren_depth > 0;
            stack.push(PpFrame {
                parent_active,
                current: state,
                taken_any: matches!(state, BranchState::Active),
                strip_directives,
            });
            out_lines.push(if strip_directives {
                String::new()
            } else {
                raw_line.to_string()
            });
            continue;
        }

        if let Some(rest) = strip_pp_directive_expr(trimmed, "elif") {
            let mut strip = false;
            if let Some(top) = stack.last_mut() {
                if !top.parent_active || top.taken_any {
                    top.current = BranchState::Inactive;
                } else {
                    match eval_pp_expr(rest, &live_defines, strict_project_macros) {
                        Some(true) => {
                            top.current = BranchState::Active;
                            top.taken_any = true;
                        }
                        Some(false) => top.current = BranchState::Inactive,
                        None if paren_depth > 0 => {
                            top.current = BranchState::Active;
                            top.taken_any = true;
                        }
                        None => top.current = BranchState::UnknownKeep,
                    }
                }
                strip = top.strip_directives;
            }
            out_lines.push(if strip {
                String::new()
            } else {
                raw_line.to_string()
            });
            continue;
        }

        if is_pp_directive(trimmed, "else") {
            let mut strip = false;
            if let Some(top) = stack.last_mut() {
                if !top.parent_active || top.taken_any {
                    top.current = BranchState::Inactive;
                } else if matches!(top.current, BranchState::Inactive) {
                    top.current = BranchState::Active;
                    top.taken_any = true;
                } else {
                    top.current = BranchState::UnknownKeep;
                }
                strip = top.strip_directives;
            }
            out_lines.push(if strip {
                String::new()
            } else {
                raw_line.to_string()
            });
            continue;
        }

        if is_pp_directive(trimmed, "endif") {
            let strip = stack.pop().map(|f| f.strip_directives).unwrap_or(false);
            out_lines.push(if strip {
                String::new()
            } else {
                raw_line.to_string()
            });
            continue;
        }

        let cur_active = stack
            .last()
            .map(|f| f.parent_active && !matches!(f.current, BranchState::Inactive))
            .unwrap_or(true);

        if cur_active {
            if !in_block_comment {
                if let Some(rest) = strip_pp_directive(trimmed, "define") {
                    let body = strip_inline_comment(rest).trim();
                    if !body.is_empty() {
                        let name_end = body
                            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                            .unwrap_or(body.len());
                        let name = &body[..name_end];
                        if is_ident(name) {
                            let after_name = &body[name_end..];
                            let val_opt = if after_name.starts_with('(') {
                                None
                            } else {
                                let v = after_name.trim();
                                if v.is_empty() {
                                    None
                                } else {
                                    Some(v.to_string())
                                }
                            };
                            live_defines.insert(name.to_string(), val_opt);
                            undefs.remove(name);
                        }
                    }
                } else if let Some(rest) = strip_pp_directive(trimmed, "undef") {
                    let ident = strip_inline_comment(rest).trim();
                    if is_ident(ident) {
                        live_defines.remove(ident);
                        undefs.insert(ident.to_string());
                    }
                }
            }
            update_paren_depth_safe(raw_line, &mut paren_depth, &mut in_block_comment);
            out_lines.push(raw_line.to_string());
        } else {
            pruned_lines += 1;
            out_lines.push(String::new());
        }
    }

    PruneResult {
        pruned_source: out_lines.join("\n"),
        pruned_lines,
    }
}

fn update_paren_depth_safe(line: &str, paren_depth: &mut i32, in_block_comment: &mut bool) {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    let mut in_chr = false;
    while i < bytes.len() {
        if *in_block_comment {
            if i + 1 < bytes.len() && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                *in_block_comment = false;
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        if in_str {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
            } else {
                if bytes[i] == b'"' {
                    in_str = false;
                }
                i += 1;
            }
            continue;
        }
        if in_chr {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
            } else {
                if bytes[i] == b'\'' {
                    in_chr = false;
                }
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            break;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            *in_block_comment = true;
            i += 2;
            continue;
        }
        match bytes[i] {
            b'"' => in_str = true,
            b'\'' => in_chr = true,
            b'(' => *paren_depth += 1,
            b')' => *paren_depth = (*paren_depth - 1).max(0),
            _ => {}
        }
        i += 1;
    }
}

fn strip_pp_directive<'a>(trimmed: &'a str, kw: &str) -> Option<&'a str> {
    let rest = trimmed.strip_prefix('#')?.trim_start();
    let after = rest.strip_prefix(kw)?;
    if after.is_empty() || after.starts_with(char::is_whitespace) {
        Some(after)
    } else {
        None
    }
}

fn strip_pp_directive_expr<'a>(trimmed: &'a str, kw: &str) -> Option<&'a str> {
    let rest = trimmed.strip_prefix('#')?.trim_start();
    let after = rest.strip_prefix(kw)?;
    if after.starts_with(char::is_whitespace) || after.starts_with('(') {
        Some(after)
    } else {
        None
    }
}

fn is_pp_directive(trimmed: &str, kw: &str) -> bool {
    let Some(rest) = trimmed.strip_prefix('#') else {
        return false;
    };
    let rest = rest.trim_start();
    let Some(after) = rest.strip_prefix(kw) else {
        return false;
    };
    after
        .chars()
        .next()
        .map_or(true, |c| !c.is_ascii_alphanumeric() && c != '_')
}

fn strip_inline_comment(s: &str) -> &str {
    let s = s.split("//").next().unwrap_or(s);
    s.split("/*").next().unwrap_or(s)
}

fn strip_outer_parens(mut s: &str) -> &str {
    loop {
        let t = s.trim();
        if t.starts_with('(') && t.ends_with(')') {
            let mut depth = 0i32;
            let mut wraps_all = true;
            for (idx, ch) in t.char_indices() {
                if ch == '(' {
                    depth += 1;
                } else if ch == ')' {
                    depth -= 1;
                    if depth == 0 && idx + 1 < t.len() {
                        wraps_all = false;
                        break;
                    }
                }
            }
            if wraps_all && depth == 0 {
                s = &t[1..t.len() - 1];
                continue;
            }
        }
        return t;
    }
}

fn split_top_level<'a>(s: &'a str, op: &str) -> Option<(&'a str, &'a str)> {
    let bytes = s.as_bytes();
    let op_bytes = op.as_bytes();
    let mut depth = 0i32;
    let mut i = 0;
    while i + op_bytes.len() <= bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth = (depth - 1).max(0),
            _ if depth == 0 && &bytes[i..i + op_bytes.len()] == op_bytes => {
                return Some((s[..i].trim(), s[i + op_bytes.len()..].trim()));
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn split_top_level_rhs<'a>(s: &'a str, op: &str) -> Option<(&'a str, &'a str)> {
    let bytes = s.as_bytes();
    let op_bytes = op.as_bytes();
    let mut depth = 0i32;
    let mut i = bytes.len();
    while i >= op_bytes.len() {
        let idx = i - op_bytes.len();
        if op_bytes.len() == 1 {
            match bytes[idx] {
                b')' => depth += 1,
                b'(' => depth = (depth - 1).max(0),
                _ if depth == 0 && bytes[idx] == op_bytes[0] => {
                    return Some((s[..idx].trim(), s[idx + 1..].trim()));
                }
                _ => {}
            }
        }
        i -= 1;
    }
    None
}

fn is_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_prune_preserves_exact_line_numbers_and_kernel_is_enabled() {
        let src = "\
#include <linux/module.h>
#if IS_ENABLED(CONFIG_TOUCHSCREEN_HTIX)
void active_fn(void) {
    return;
}
#else
void dead_fn_1(void) {
    return;
}
#endif
void after_fn(void) {}";

        let mut defines = HashMap::new();
        defines.insert("CONFIG_TOUCHSCREEN_HTIX".to_string(), Some("1".to_string()));
        let res = prune_inactive_branches(src, &defines, true);

        let orig_lines: Vec<&str> = src.split('\n').collect();
        let pruned_lines: Vec<&str> = res.pruned_source.split('\n').collect();
        assert_eq!(orig_lines.len(), pruned_lines.len());
        assert_eq!(pruned_lines[2], "void active_fn(void) {");
        assert_eq!(pruned_lines[6], "");
        assert_eq!(pruned_lines[10], "void after_fn(void) {}");
        assert_eq!(res.pruned_lines, 3);
    }

    #[test]
    fn test_eval_const_expr() {
        let mut consts = HashMap::new();
        consts.insert("PAGE_SHIFT".to_string(), 10);
        assert_eq!(eval_const_expr("1U << PAGE_SHIFT", &consts), Some(1024));
        assert_eq!(eval_const_expr("(512 * 2) + 16", &consts), Some(1040));
    }

    #[test]
    fn test_inline_ifdef_inside_call_args_and_comment_parens() {
        let code = r#"
void log_fn(void) {
    /* unmatched paren ( */
    const char *s = "(";
}
int main(void) {
    USBD_Init(&dev,
#ifdef USE_USB_OTG_HS
        USB_OTG_HS_CORE_ID,
#else
        USB_OTG_FS_CORE_ID,
#endif
        &cb);
}
#ifdef UNKNOWN_OPT
void opt_a(void) {}
#else
void opt_b(void) {}
#endif
"#;
        let mut defines = HashMap::new();
        defines.insert("USE_USB_OTG_FS".to_string(), None);
        let res = prune_inactive_branches(code, &defines, true);
        assert_eq!(res.pruned_source.split('\n').count(), code.split('\n').count());
        assert!(!res.pruned_source.contains("#ifdef USE_USB_OTG_HS"));
        assert!(!res.pruned_source.contains("USB_OTG_HS_CORE_ID"));
        assert!(res.pruned_source.contains("USB_OTG_FS_CORE_ID"));
        assert!(res.pruned_source.contains("opt_a"));
        assert!(res.pruned_source.contains("opt_b"));
    }

    #[test]
    fn test_header_guard_preserved_and_local_define_undef_sequential() {
        let hdr = r#"
#ifndef __MH2030B_DRIVER_H
#define __MH2030B_DRIVER_H
#define LOCAL_FLAG 1
#if LOCAL_FLAG
#include "active_sub.h"
#endif
#ifdef MH2030B
#include "mh2030b_regs.h"
#elif defined(MH2020)
#include "mh2020_regs.h"
#endif
#undef LOCAL_FLAG
#ifdef LOCAL_FLAG
#include "dead_after_undef.h"
#endif
typedef struct { int reg; } mh_reg_t;
#endif
"#;
        let mut defines = HashMap::new();
        defines.insert("MH2030B".to_string(), None);
        let res = prune_inactive_branches(hdr, &defines, true);
        assert!(res.pruned_source.contains("typedef struct { int reg; } mh_reg_t;"));
        assert!(res.pruned_source.contains("active_sub.h"));
        assert!(res.pruned_source.contains("mh2030b_regs.h"));
        assert!(!res.pruned_source.contains("mh2020_regs.h"));
        assert!(!res.pruned_source.contains("dead_after_undef.h"));
    }

    #[test]
    fn test_block_comment_pseudo_directives_and_elif_in_parens() {
        let src = "\
/*
#ifdef FAKE_IN_COMMENT
#else
*/
void foo(void) {
    call_fn(
#if 0
        0
#elif UNKNOWN_IN_PARENS
        1
#else
        2
#endif
    );
}";
        let defines = HashMap::new();
        let res = prune_inactive_branches(src, &defines, false);
        let lines: Vec<&str> = res.pruned_source.split('\n').collect();
        assert_eq!(lines.len(), src.split('\n').collect::<Vec<_>>().len());
        assert!(res.pruned_source.contains("void foo(void)"));
        assert!(!res.pruned_source.contains("#elif UNKNOWN_IN_PARENS"));
        assert!(res.pruned_source.contains("1"));
        assert!(!res.pruned_source.contains("\n        2\n"));
    }

    #[test]
    fn test_unknown_if_followed_by_known_elif_keeps_balanced_directives() {
        let src = "\
#if UNKNOWN_A
int a = 1;
#elif 1
int a = 2;
#endif
int after = 3;";
        let defines = HashMap::new();
        let res = prune_inactive_branches(src, &defines, false);
        assert!(res.pruned_source.contains("#if UNKNOWN_A"));
        assert!(res.pruned_source.contains("#elif 1"));
        assert!(res.pruned_source.contains("#endif"));
        assert!(res.pruned_source.contains("int after = 3;"));
    }
}
