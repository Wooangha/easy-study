//! LLM Markdown prepared for rendering (web/src/lib/mathDelimiters.ts, checked against it by tests/golden/markdown.json):
//! `\( … \)` → `$…$` and `\[ … \]` → `$$…$$` outside code, a line of only `$$ … $$` made a display block, `\$` inside
//! inline math spelled `{\char36}` (so the span ends where the author meant it to), and a stray `$` in prose escaped so
//! it does not pair with a later one. Unbalanced delimiters (an answer still streaming) are left as they are.
//!
//! The text is handled as chars: the TypeScript's UTF-16 indexes only ever meet ASCII delimiters, so the answers are
//! the same. `\s` and `trim` are JavaScript's (js_space).

/// JavaScript's `\s` (and what `String.prototype.trim` removes).
fn js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}

fn js_trim(s: &str) -> &str {
    s.trim_matches(js_space)
}

fn text(chars: &[char]) -> String {
    chars.iter().collect()
}

/// The fence a line opens (`^\s*(`{3,}|~{3,})`): its char and length.
fn fence_open(line: &[char]) -> Option<(char, usize)> {
    let start = line.iter().position(|c| !js_space(*c))?;
    let ch = line[start];
    if ch != '`' && ch != '~' {
        return None;
    }
    let len = line[start..].iter().take_while(|c| **c == ch).count();
    (len >= 3).then_some((ch, len))
}

/// A line that only closes a fence (`^\s*(`{3,}|~{3,})\s*$`).
fn fence_close(line: &[char]) -> Option<(char, usize)> {
    let (ch, len) = fence_open(line)?;
    let start = line.iter().position(|c| !js_space(*c))?;
    line[start + len..].iter().all(|c| js_space(*c)).then_some((ch, len))
}

/// `^([ \t]*)\$\$(.+?)\$\$[ \t]*$`: the indent and what sits between the `$$`.
fn display_line(line: &[char]) -> Option<(String, String)> {
    let indent = line.iter().take_while(|c| matches!(c, ' ' | '\t')).count();
    let rest = &line[indent..];
    if rest.len() < 2 || rest[0] != '$' || rest[1] != '$' {
        return None;
    }
    let body = &rest[2..];
    let end = body.len() - body.iter().rev().take_while(|c| matches!(c, ' ' | '\t')).count();
    let body = &body[..end];
    if body.len() < 3 || body[body.len() - 1] != '$' || body[body.len() - 2] != '$' {
        return None;
    }
    let inner = &body[..body.len() - 2];
    // `.` stops at line terminators.
    if inner.iter().any(|c| matches!(c, '\r' | '\u{2028}' | '\u{2029}')) {
        return None;
    }
    Some((text(&line[..indent]), text(inner)))
}

pub fn normalize_math_delimiters(markdown: &str) -> String {
    if !markdown.contains("\\(") && !markdown.contains("\\[") && !markdown.contains('$') {
        return markdown.to_string();
    }
    let mut out: Vec<String> = Vec::new();
    let mut prose: Vec<String> = Vec::new();
    let mut fence: Option<(char, usize)> = None;
    let flush = |prose: &mut Vec<String>, out: &mut Vec<String>| {
        if !prose.is_empty() {
            let joined: Vec<char> = prose.join("\n").chars().collect();
            let converted: Vec<char> = convert_prose(&joined).chars().collect();
            out.push(protect_inline_math(&converted));
            prose.clear();
        }
    };
    for line in markdown.split('\n') {
        let chars: Vec<char> = line.chars().collect();
        if let Some((ch, len)) = fence {
            out.push(line.to_string());
            if let Some((c, l)) = fence_close(&chars)
                && c == ch
                && l >= len
            {
                fence = None;
            }
            continue;
        }
        if let Some(open) = fence_open(&chars) {
            flush(&mut prose, &mut out);
            fence = Some(open);
            out.push(line.to_string());
            continue;
        }
        if let Some((indent, inner)) = display_line(&chars)
            && !inner.contains("$$")
            && !js_trim(&inner).is_empty()
        {
            prose.push(format!("{indent}$$"));
            prose.push(format!("{indent}{}", js_trim(&inner)));
            prose.push(format!("{indent}$$"));
            continue;
        }
        prose.push(line.to_string());
    }
    flush(&mut prose, &mut out);
    out.join("\n")
}

/// Prose split into inline code spans (kept verbatim) and text (math converted).
fn convert_prose(text: &[char]) -> String {
    let mut result = String::new();
    let mut i = 0;
    while i < text.len() {
        let Some(tick) = text[i..].iter().position(|c| *c == '`').map(|p| p + i) else {
            result.push_str(&convert_math(&text[i..]));
            break;
        };
        let mut run_end = tick;
        while run_end < text.len() && text[run_end] == '`' {
            run_end += 1;
        }
        let len = run_end - tick;
        match find_closing_backtick_run(text, run_end, len) {
            None => {
                // Unclosed backticks are literal text.
                result.push_str(&convert_math(&text[i..run_end]));
                i = run_end;
            }
            Some(close) => {
                result.push_str(&convert_math(&text[i..tick]));
                result.extend(&text[tick..close + len]);
                i = close + len;
            }
        }
    }
    result
}

fn find_closing_backtick_run(text: &[char], from: usize, len: usize) -> Option<usize> {
    let mut k = from;
    loop {
        let t = text.get(k..)?.iter().position(|c| *c == '`')? + k;
        let mut e = t;
        while e < text.len() && text[e] == '`' {
            e += 1;
        }
        if e - t == len {
            return Some(t);
        }
        k = e;
    }
}

/// The char at `index` is preceded by an odd number of backslashes.
fn is_escaped(s: &[char], index: usize) -> bool {
    s[..index].iter().rev().take_while(|c| **c == '\\').count() % 2 == 1
}

fn index_of(s: &[char], token: &[char; 2], from: usize) -> Option<usize> {
    (from..s.len().saturating_sub(1)).find(|&i| s[i] == token[0] && s[i + 1] == token[1])
}

/// The next unescaped `token` (`\\[`, a LaTeX line break with spacing, is not `\[`).
fn find_token(s: &[char], token: &[char; 2], from: usize) -> Option<usize> {
    let mut idx = index_of(s, token, from);
    while let Some(i) = idx {
        if !is_escaped(s, i) {
            break;
        }
        idx = index_of(s, token, i + 1);
    }
    idx
}

/// Every run of whitespace with a line break in it becomes one space (`/\s*\n\s*/g`).
fn join_lines(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        if js_space(chars[i]) {
            let start = i;
            while i < chars.len() && js_space(chars[i]) {
                i += 1;
            }
            if chars[start..i].contains(&'\n') {
                out.push(' ');
            } else {
                out.extend(&chars[start..i]);
            }
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

fn convert_math(s: &[char]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < s.len() {
        let paren = find_token(s, &['\\', '('], i);
        let bracket = find_token(s, &['\\', '['], i);
        let (start, display) = match (paren, bracket) {
            (None, None) => break,
            (Some(p), None) => (p, false),
            (Some(p), Some(b)) if p < b => (p, false),
            (_, Some(b)) => (b, true),
        };
        let Some(end) = find_token(s, if display { &['\\', ']'] } else { &['\\', ')'] }, start + 2) else {
            break; // unbalanced: the rest stays as it is
        };
        let inner_text = text(&s[start + 2..end]);
        let inner = js_trim(&inner_text);
        if inner.is_empty() {
            out.extend(&s[i..end + 2]);
            i = end + 2;
            continue;
        }
        out.extend(&s[i..start]);
        i = end + 2;
        if !display {
            out.push_str(&format!("${inner}$"));
            continue;
        }
        let line_start = s[..start].iter().rposition(|c| *c == '\n').map_or(0, |p| p + 1);
        let prefix = text(&s[line_start..start]);
        if prefix.chars().all(|c| c == ' ' || c == '\t') {
            // `\[` starts its line: a math block, indented like the line (list items stay whole).
            let body: Vec<String> = inner.split('\n').map(|l| format!("{prefix}{}", js_trim(l))).collect();
            out.push_str(&format!("$$\n{}\n{prefix}$$", body.join("\n")));
            let rest: String = s[i..].iter().take_while(|c| **c != '\n').collect();
            if !js_trim(&rest).is_empty() {
                out.push_str(&format!("\n{prefix}"));
            }
        } else {
            out.push_str(&format!("$${}$$", join_lines(inner)));
        }
    }
    out.extend(&s[i..]);
    out
}

// Inline math repair: `\$` inside `$…$`, a stray `$` in prose.

/// A literal dollar sign inside math, braced so a following digit is not part of the char code.
const MATH_DOLLAR: &str = "{\\char36}";

struct Edit {
    from: usize,
    to: usize,
    text: &'static str,
}

fn blank(line: &[char]) -> bool {
    line.iter().all(|c| js_space(*c))
}

/// The opening fence of a `$$` math block (`^\s*(\${2,})[^$]*$`): its length.
fn math_fence(line: &[char]) -> Option<usize> {
    let start = line.iter().position(|c| !js_space(*c))?;
    let len = line[start..].iter().take_while(|c| **c == '$').count();
    (len >= 2 && !line[start + len..].contains(&'$')).then_some(len)
}

/// `^\s*\${n,}\s*$`.
fn math_fence_close(line: &[char], n: usize) -> bool {
    let Some(start) = line.iter().position(|c| !js_space(*c)) else { return false };
    let len = line[start..].iter().take_while(|c| **c == '$').count();
    len >= n && line[start + len..].iter().all(|c| js_space(*c))
}

/// A GFM table delimiter row (`^\s*\|?\s*:?-+:?\s*(\|\s*:?-+:?\s*)*\|?\s*$`), e.g. `|---|:---:|` or `--- | ---`.
fn table_delimiter(line: &[char]) -> bool {
    let skip = |mut i: usize| {
        while i < line.len() && js_space(line[i]) {
            i += 1;
        }
        i
    };
    // `\s*:?-+:?\s*` from i: where it ends.
    let cell = |i: usize| -> Option<usize> {
        let mut i = skip(i);
        if line.get(i) == Some(&':') {
            i += 1;
        }
        let dashes = line[i.min(line.len())..].iter().take_while(|c| **c == '-').count();
        if dashes == 0 {
            return None;
        }
        i += dashes;
        if line.get(i) == Some(&':') {
            i += 1;
        }
        Some(skip(i))
    };
    let mut i = skip(0);
    if line.get(i) == Some(&'|') {
        i += 1;
    }
    let Some(mut i) = cell(i) else { return false };
    while line.get(i) == Some(&'|') {
        match cell(i + 1) {
            Some(next) => i = next,
            None => break,
        }
    }
    if line.get(i) == Some(&'|') {
        i += 1;
    }
    skip(i) == line.len()
}

/// 1–6 `#` and a space or the end, after the indent.
fn heading_at(line: &[char], start: usize) -> bool {
    let hashes = line[start..].iter().take_while(|c| **c == '#').count();
    (1..=6).contains(&hashes) && line.get(start + hashes).is_none_or(|c| js_space(*c))
}

/// A line that starts a block (`^\s*(#{1,6}(\s|$)|>|([-*+]|\d{1,9}[.)])(\s|$))`): an inline span never continues into it.
fn block_start(line: &[char]) -> bool {
    let start = line.iter().take_while(|c| js_space(**c)).count();
    let Some(&first) = line.get(start) else { return false };
    let space_or_end = |i: usize| line.get(i).is_none_or(|c| js_space(*c));
    match first {
        '#' => heading_at(line, start),
        '>' => true,
        '-' | '*' | '+' => space_or_end(start + 1),
        c if c.is_ascii_digit() => {
            let digits = line[start..].iter().take_while(|c| c.is_ascii_digit()).count();
            digits <= 9 && matches!(line.get(start + digits), Some('.' | ')')) && space_or_end(start + digits + 1)
        }
        _ => false,
    }
}

fn is_heading(line: &[char]) -> bool {
    let start = line.iter().take_while(|c| js_space(**c)).count();
    line.get(start) == Some(&'#') && heading_at(line, start)
}

/// Finds inline math the way remark-math does (a run of n `$` closes at the next run of exactly n, inside one
/// paragraph, heading or table cell), except that a `$` after an odd number of backslashes is content: such `\$` are
/// rewritten. `$$` blocks and inline code are left alone. `text` holds no fenced code.
fn protect_inline_math(text_chars: &[char]) -> String {
    if !text_chars.contains(&'$') {
        return text(text_chars);
    }
    let lines: Vec<&[char]> = text_chars.split(|c| *c == '\n').collect();
    let mut starts = Vec::with_capacity(lines.len());
    let mut offset = 0;
    for line in &lines {
        starts.push(offset);
        offset += line.len() + 1;
    }
    let line_end = |i: usize| starts[i] + lines[i].len();
    let table_lines = find_table_lines(&lines);
    let mut edits: Vec<Edit> = Vec::new();
    let mut run_start: Option<usize> = None;
    let end_run = |end: usize, edits: &mut Vec<Edit>, run_start: &mut Option<usize>| {
        if let Some(start) = run_start.take() {
            scan_inline(text_chars, start, end, edits);
        }
    };
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if blank(line) {
            end_run(starts[i], &mut edits, &mut run_start);
            i += 1;
            continue;
        }
        if let Some(len) = math_fence(line) {
            // A `$$` block: raw TeX up to a closing fence at least as long.
            end_run(starts[i], &mut edits, &mut run_start);
            let mut j = i + 1;
            while j < lines.len() && !math_fence_close(lines[j], len) {
                j += 1;
            }
            i = j + 1;
            continue;
        }
        if table_lines.contains(&i) {
            // Table cells one by one: a span never crosses an unescaped `|` or a row.
            end_run(starts[i], &mut edits, &mut run_start);
            let mut cell_start = starts[i];
            for k in starts[i]..=line_end(i) {
                if k == line_end(i) || (text_chars[k] == '|' && (k == 0 || text_chars[k - 1] != '\\')) {
                    scan_inline(text_chars, cell_start, k, &mut edits);
                    cell_start = k + 1;
                }
            }
            i += 1;
            continue;
        }
        if block_start(line) {
            end_run(starts[i], &mut edits, &mut run_start);
        }
        if run_start.is_none() {
            run_start = Some(starts[i]);
        }
        // A heading is a single line.
        if is_heading(line) {
            end_run(line_end(i), &mut edits, &mut run_start);
        }
        i += 1;
    }
    end_run(text_chars.len(), &mut edits, &mut run_start);
    if edits.is_empty() {
        return text(text_chars);
    }
    edits.sort_by_key(|e| e.from);
    let mut result = String::new();
    let mut pos = 0;
    for e in &edits {
        result.extend(&text_chars[pos..e.from]);
        result.push_str(e.text);
        pos = e.to;
    }
    result.extend(&text_chars[pos..]);
    result
}

/// The lines of GFM tables (header, delimiter and body rows).
fn find_table_lines(lines: &[&[char]]) -> std::collections::HashSet<usize> {
    let mut table = std::collections::HashSet::new();
    let mut i = 1;
    while i < lines.len() {
        let header = lines[i - 1];
        let skip = table.contains(&(i - 1))
            || !lines[i].contains(&'-')
            || !table_delimiter(lines[i])
            || !header.contains(&'|')
            || blank(header)
            || (!lines[i].contains(&'|') && header.iter().find(|c| !js_space(**c)) != Some(&'|'));
        if skip {
            i += 1;
            continue;
        }
        table.insert(i - 1);
        table.insert(i);
        let mut j = i + 1;
        while j < lines.len() && !blank(lines[j]) && !block_start(lines[j]) {
            table.insert(j);
            j += 1;
        }
        i = j + 1;
    }
    table
}

fn ascii_punctuation(c: Option<&char>) -> bool {
    c.is_some_and(|c| c.is_ascii_punctuation())
}

/// Scans text[from, to) — one paragraph, heading or table cell — for inline code and inline math.
fn scan_inline(text: &[char], from: usize, to: usize, edits: &mut Vec<Edit>) {
    let mut i = from;
    while i < to {
        let c = text[i];
        if c == '\\' {
            // A character escape (`\$`, `\\`, …) outside math.
            i += if ascii_punctuation(text.get(i + 1)) && i + 1 < to { 2 } else { 1 };
            continue;
        }
        if c == '`' {
            let mut run_end = i;
            while run_end < to && text[run_end] == '`' {
                run_end += 1;
            }
            let len = run_end - i;
            i = match find_backtick_run(text, run_end, to, len) {
                None => run_end,
                Some(close) => close + len,
            };
            continue;
        }
        if c != '$' {
            i += 1;
            continue;
        }
        let mut open_end = i;
        while open_end < to && text[open_end] == '$' {
            open_end += 1;
        }
        let size = open_end - i;
        let mut escaped_dollars = Vec::new();
        let mut close = None;
        let mut j = open_end;
        while j < to {
            if text[j] == '\\' {
                let mut k = j;
                while k < to && text[k] == '\\' {
                    k += 1;
                }
                if (k - j) % 2 == 1 && text.get(k) == Some(&'$') && k < to {
                    escaped_dollars.push(k); // `\$` inside math: content, not the closing delimiter
                    j = k + 1;
                } else {
                    j = k;
                }
                continue;
            }
            if text[j] == '$' {
                let mut k = j;
                while k < to && text[k] == '$' {
                    k += 1;
                }
                if k - j == size {
                    close = Some(j);
                    break;
                }
                j = k;
                continue;
            }
            j += 1;
        }
        let Some(close) = close else {
            // No closing run: the `$` are literal text.
            i = open_end;
            continue;
        };
        if size == 1 && looks_like_prose(&text[open_end..close]) {
            // A stray `$` in prose: kept literal so the next `$` can open real math.
            edits.push(Edit { from: i, to: open_end, text: "\\$" });
            i = open_end;
            continue;
        }
        for k in escaped_dollars {
            edits.push(Edit { from: k - 1, to: k + 1, text: MATH_DOLLAR });
        }
        i = close + size;
    }
}

fn find_backtick_run(text: &[char], from: usize, to: usize, len: usize) -> Option<usize> {
    let mut k = from;
    while k < to {
        let t = text[k..].iter().position(|c| *c == '`')? + k;
        if t >= to {
            return None;
        }
        let mut e = t;
        while e < to && text[e] == '`' {
            e += 1;
        }
        if e - t == len {
            return Some(t);
        }
        k = e;
    }
    None
}

fn hangul(c: char) -> bool {
    matches!(c, '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7af}')
}

/// The text between a `$` and the next is clearly prose, not TeX: it starts with a space, Hangul or a digit (a stray
/// `$` before a particle, or a price), uses no TeX command, and has Hangul outside braces or two English words.
fn looks_like_prose(content: &[char]) -> bool {
    let Some(&first) = content.first() else { return false };
    if !(js_space(first) || first.is_ascii_digit() || hangul(first)) {
        return false;
    }
    if content.iter().any(|c| matches!(c, '\\' | '^' | '_')) {
        return false;
    }
    let mut depth = 0usize;
    let mut hangul_outside = false;
    for &ch in content {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            c if depth == 0 && hangul(c) => hangul_outside = true,
            _ => {}
        }
    }
    hangul_outside || two_words(content)
}

/// `[A-Za-z]{2,}[ \t]+[A-Za-z]{2,}`.
fn two_words(s: &[char]) -> bool {
    let mut i = 0;
    while i < s.len() {
        if !s[i].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let start = i;
        while i < s.len() && s[i].is_ascii_alphabetic() {
            i += 1;
        }
        if i - start < 2 {
            continue;
        }
        let gap = s[i..].iter().take_while(|c| matches!(c, ' ' | '\t')).count();
        if gap > 0 && s[i + gap..].iter().take_while(|c| c.is_ascii_alphabetic()).count() >= 2 {
            return true;
        }
    }
    false
}
