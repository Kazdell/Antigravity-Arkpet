//! Phase C split: Pre-eval static JS source safety scanners extracted from sandbox/mod.rs.

const MAX_SYNTAX_NESTING_DEPTH: usize = 64;
const MAX_REGEX_LITERAL_LEN: usize = 512;
pub(super) const MAX_TEMPLATE_LITERAL_DEPTH: usize = 16;
const MAX_BRACE_STACK_DEPTH: usize = 256;

/// L4-03: Pre-eval static source scan rejecting excessive bracket nesting and ReDoS regex literals
/// before `boa_engine` parses or compiles the script.
/// Wave 16C: O(N) template literal ${...} nesting depth scanner with regex & brace-stack cap.
pub(super) fn check_template_literal_depth(code: &str, max_depth: usize) -> Result<(), &'static str> {
    let b = code.as_bytes();
    let mut i = 0usize;
    let mut tpl_depth = 0usize;
    let mut brace_stack: Vec<bool> = Vec::new();
    let mut in_template = false;
    let mut prev_sig: u8 = b';';
    while i < b.len() {
        if in_template {
            match b[i] {
                b'\\' => { i = (i + 2).min(b.len()); }
                0x60 => { in_template = false; prev_sig = b'0'; i += 1; }
                b'$' if i + 1 < b.len() && b[i + 1] == b'{' => {
                    tpl_depth += 1;
                    if tpl_depth > max_depth { return Err("Template literal nesting depth exceeds limit"); }
                    if brace_stack.len() >= MAX_BRACE_STACK_DEPTH { return Err("Brace nesting stack exceeds limit"); }
                    brace_stack.push(true);
                    in_template = false;
                    prev_sig = b'{';
                    i += 2;
                }
                _ => { i += 1; }
            }
            continue;
        }
        let c = b[i];
        if matches!(c, b' ' | b'\t' | b'\r' | b'\n') { i += 1; continue; }
        if c == b'/' && i + 1 < b.len() && b[i + 1] == b'/' {
            i += 2;
            while i < b.len() && b[i] != b'\n' { i += 1; }
            continue;
        }
        if c == b'/' && i + 1 < b.len() && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') { i += 1; }
            i = (i + 2).min(b.len());
            continue;
        }
        if c == b'"' || c == b'\'' {
            let q = c;
            i += 1;
            while i < b.len() {
                if b[i] == b'\\' { i = (i + 2).min(b.len()); continue; }
                if b[i] == q { i += 1; break; }
                i += 1;
            }
            prev_sig = b'0';
            continue;
        }
        if c == 0x60 { in_template = true; i += 1; continue; }
        let can_regex = matches!(
            prev_sig,
            b';' | b'(' | b'[' | b'{' | b',' | b'=' | b':' | b'?' | b'!' | b'&' | b'|' | b'^' | b'~' | b'+' | b'-' | b'*' | b'%' | b'<' | b'>'
        ) || ends_with_regex_prefix_keyword(&b[..i]);
        if c == b'/' && can_regex {
            i += 1;
            let mut in_cls = false;
            while i < b.len() {
                if b[i] == b'\\' { i = (i + 2).min(b.len()); continue; }
                if b[i] == b'[' { in_cls = true; }
                else if b[i] == b']' { in_cls = false; }
                else if b[i] == b'/' && !in_cls { i += 1; break; }
                else if b[i] == b'\n' || b[i] == b'\r' { break; }
                i += 1;
            }
            while i < b.len() && b[i].is_ascii_alphabetic() { i += 1; }
            prev_sig = b'0';
            continue;
        }
        if c == b'{' {
            if brace_stack.len() >= MAX_BRACE_STACK_DEPTH { return Err("Brace nesting stack exceeds limit"); }
            brace_stack.push(false);
        } else if c == b'}' {
            if let Some(is_tpl) = brace_stack.pop() {
                if is_tpl {
                    tpl_depth = tpl_depth.saturating_sub(1);
                    in_template = true;
                    i += 1;
                    continue;
                }
            }
        }
        prev_sig = c;
        i += 1;
    }
    Ok(())
}

pub(super) fn scan_js_source_safety(src: &str) -> Result<(), (&'static str, String)> {
    check_template_literal_depth(src, MAX_TEMPLATE_LITERAL_DEPTH)
        .map_err(|msg| ("JS_ENGINE_ERROR", msg.to_string()))?;
    let bytes = src.as_bytes();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut prev_sig: u8 = b';';
    while i < bytes.len() {
        let b = bytes[i];
        if b == b' ' || b == b'\t' || b == b'\r' || b == b'\n' {
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == b'"' || b == b'\'' || b == b'`' {
            let quote = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            prev_sig = b'0';
            continue;
        }
        let can_start_regex = matches!(
            prev_sig,
            b';' | b'(' | b'[' | b'{' | b',' | b'=' | b':' | b'?' | b'!' | b'&' | b'|' | b'^' | b'~' | b'+' | b'-' | b'*' | b'%' | b'<' | b'>'
        ) || ends_with_regex_prefix_keyword(&bytes[..i]);
        if b == b'/' && can_start_regex {
            let start = i + 1;
            i += 1;
            let mut in_class = false;
            let mut closed = false;
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                if c == b'[' {
                    in_class = true;
                } else if c == b']' {
                    in_class = false;
                } else if c == b'/' && !in_class {
                    closed = true;
                    break;
                } else if c == b'\n' || c == b'\r' {
                    break;
                }
                i += 1;
            }
            if closed {
                let pat = &src[start..i];
                validate_regex_pattern_static(pat)?;
                i += 1;
                while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                    i += 1;
                }
                prev_sig = b'0';
                continue;
            }
        }
        if b == b'(' || b == b'[' || b == b'{' {
            depth += 1;
            if depth > MAX_SYNTAX_NESTING_DEPTH {
                return Err((
                    "SYNTAX_LIMIT_EXCEEDED",
                    format!("Script nesting depth exceeds {MAX_SYNTAX_NESTING_DEPTH} limit"),
                ));
            }
        } else if b == b')' || b == b']' || b == b'}' {
            depth = depth.saturating_sub(1);
        }
        prev_sig = b;
        i += 1;
    }
    Ok(())
}

fn ends_with_regex_prefix_keyword(prefix: &[u8]) -> bool {
    let mut end = prefix.len();
    while end > 0 && matches!(prefix[end - 1], b' ' | b'\t' | b'\r' | b'\n') {
        end -= 1;
    }
    let mut start = end;
    while start > 0 && (prefix[start - 1].is_ascii_alphanumeric() || prefix[start - 1] == b'_' || prefix[start - 1] == b'$') {
        start -= 1;
    }
    if start == end {
        return false;
    }
    matches!(
        &prefix[start..end],
        b"return"
            | b"throw"
            | b"case"
            | b"in"
            | b"of"
            | b"typeof"
            | b"void"
            | b"delete"
            | b"await"
            | b"yield"
            | b"else"
    )
}

fn validate_regex_pattern_static(pat: &str) -> Result<(), (&'static str, String)> {
    if pat.len() > MAX_REGEX_LITERAL_LEN {
        return Err((
            "REGEX_DENIED",
            format!("Regex literal exceeds {MAX_REGEX_LITERAL_LEN} char limit"),
        ));
    }
    let bytes = pat.as_bytes();
    let mut in_class = false;
    let mut escaped = false;
    let mut stack: Vec<(bool, bool)> = Vec::new();
    for (idx, &b) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            continue;
        }
        if b == b'[' && !in_class {
            in_class = true;
            continue;
        }
        if b == b']' && in_class {
            in_class = false;
            continue;
        }
        if in_class {
            continue;
        }
        match b {
            b'(' => {
                if stack.len() >= 12 {
                    return Err(("REGEX_DENIED", "Regex group nesting exceeds limit".into()));
                }
                stack.push((false, false));
            }
            b'|' => {
                if let Some(top) = stack.last_mut() {
                    top.1 = true;
                }
            }
            b')' => {
                if let Some((has_q, has_alt)) = stack.pop() {
                    let next = bytes.get(idx + 1).copied().unwrap_or(0);
                    let outer_q = matches!(next, b'+' | b'*' | b'{');
                    if outer_q && (has_q || has_alt) {
                        return Err((
                            "REGEX_DENIED",
                            "Nested quantifier or quantified alternation in regex literal rejected".into(),
                        ));
                    }
                    if let Some(parent) = stack.last_mut() {
                        if has_q || outer_q {
                            parent.0 = true;
                        }
                    }
                }
            }
            b'+' | b'*' | b'{' => {
                if let Some(top) = stack.last_mut() {
                    top.0 = true;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

