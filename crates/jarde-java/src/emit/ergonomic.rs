//! Proof-preserving ergonomic Java presentation over already-proved canonical source units.
//!
//! All transformations operate strictly over a Java lexer token stream (never touching strings,
//! character literals, or diagnostic/fallback comments) and preserve exact JLS / IEEE-754
//! semantics:
//! 1. Strip ONLY the 5 canonical boilerplate banner/method comments while keeping every
//!    `// @bytecode`, `// jarde: no body:`, refusal, or stop diagnostic verbatim.
//! 2. Convert hex floating-point literals (`0x1.91eb851eb851fp1d`, `0x1.99999ap-4f`) to their
//!    shortest decimal representation ONLY when reparsing the decimal yields the exact original
//!    IEEE-754 `u32`/`u64` bit pattern.
//! 3. Omit redundant `extends java.lang.Object` on class declarations (never on generic bounds).
//! 4. Omit redundant trailing `return;` directly before a `void` method/constructor's closing `}`.
//! 5. Simplify `!(<primary> != null)` → `<primary> == null` and `!(<primary> == null)` →
//!    `<primary> != null` (never inverting `<`/`<=`/`>`/`>=` so IEEE-754 NaN behavior is exact).
//! 6. Plan collision-free `import` declarations and omit `java.lang.*` / same-package prefixes
//!    strictly when no nested type, type parameter, same-package class, local/field identifier, or
//!    cross-package collision can shadow the simple name.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

/// Presentation style for emitted Java source files.
#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum EmissionStyle {
    /// Exact proof-anchored canonical presentation with fully qualified names, hex floats, and
    /// per-method provenance banners.
    Canonical,
    /// Proof-preserving ergonomic presentation with collision-free imports, bit-exact decimal
    /// floats, omitted `extends java.lang.Object`, and stripped boilerplate banners.
    #[default]
    Ergonomic,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TokenKind {
    LineComment,
    BlockComment,
    StringLit,
    CharLit,
    Number,
    Ident,
    Punct,
    Whitespace,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Token<'a> {
    kind: TokenKind,
    text: Cow<'a, str>,
}

fn tokenize<'a>(src: &'a str) -> Vec<Token<'a>> {
    let bytes = src.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut out = Vec::with_capacity(len / 4 + 16);

    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            let start = i;
            i += 1;
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            out.push(Token {
                kind: TokenKind::Whitespace,
                text: Cow::Borrowed(&src[start..i]),
            });
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'/' {
            let start = i;
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            out.push(Token {
                kind: TokenKind::LineComment,
                text: Cow::Borrowed(&src[start..i]),
            });
            continue;
        }
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(len);
            out.push(Token {
                kind: TokenKind::BlockComment,
                text: Cow::Borrowed(&src[start..i]),
            });
            continue;
        }
        if b == b'"' || b == b'\'' {
            let quote = b;
            let start = i;
            i += 1;
            while i < len {
                if bytes[i] == b'\\' && i + 1 < len {
                    i += 2;
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            out.push(Token {
                kind: if quote == b'"' {
                    TokenKind::StringLit
                } else {
                    TokenKind::CharLit
                },
                text: Cow::Borrowed(&src[start..i]),
            });
            continue;
        }
        if b.is_ascii_digit() {
            let start = i;
            // Hex float (e.g. `0x1.91eb851eb851fp1d`, `0x1.99999ap-4f`) or ordinary number.
            if b == b'0' && i + 1 < len && matches!(bytes[i + 1], b'x' | b'X') {
                i += 2;
                while i < len && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                    i += 1;
                }
                if i < len && bytes[i] == b'.' {
                    i += 1;
                    while i < len && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
                if i < len && matches!(bytes[i], b'p' | b'P') {
                    i += 1;
                    if i < len && matches!(bytes[i], b'+' | b'-') {
                        i += 1;
                    }
                    while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
                if i < len && matches!(bytes[i], b'f' | b'F' | b'd' | b'D' | b'l' | b'L') {
                    i += 1;
                }
            } else {
                i += 1;
                while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
                if i + 1 < len && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                    i += 2;
                    while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
                if i < len && matches!(bytes[i], b'e' | b'E') {
                    i += 1;
                    if i < len && matches!(bytes[i], b'+' | b'-') {
                        i += 1;
                    }
                    while i < len && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
                if i < len && matches!(bytes[i], b'f' | b'F' | b'd' | b'D' | b'l' | b'L') {
                    i += 1;
                }
            }
            out.push(Token {
                kind: TokenKind::Number,
                text: Cow::Borrowed(&src[start..i]),
            });
            continue;
        }
        let ch = src[i..].chars().next().expect("i < len");
        if ch == '_' || ch == '$' || ch.is_alphabetic() {
            let start = i;
            i += ch.len_utf8();
            while i < len {
                let next = src[i..].chars().next().expect("i < len");
                if next == '_' || next == '$' || next.is_alphanumeric() {
                    i += next.len_utf8();
                } else {
                    break;
                }
            }
            out.push(Token {
                kind: TokenKind::Ident,
                text: Cow::Borrowed(&src[start..i]),
            });
            continue;
        }
        // Three-character varargs ellipsis (`...`) so `Type... Helper` does not look preceded by `.`.
        if i + 2 < len && &bytes[i..i + 3] == b"..." {
            out.push(Token {
                kind: TokenKind::Punct,
                text: Cow::Borrowed("..."),
            });
            i += 3;
            continue;
        }
        // Two-character ASCII punctuation pairs (`==`, `!=`, `::`, `->`, `<=`, `>=`, `&&`, `||`).
        if i + 1 < len
            && matches!(
                &bytes[i..i + 2],
                b"==" | b"!=" | b"::" | b"->" | b"<=" | b">=" | b"&&" | b"||"
            )
        {
            out.push(Token {
                kind: TokenKind::Punct,
                text: Cow::Borrowed(&src[i..i + 2]),
            });
            i += 2;
            continue;
        }
        let ch_len = ch.len_utf8();
        out.push(Token {
            kind: TokenKind::Punct,
            text: Cow::Borrowed(&src[i..i + ch_len]),
        });
        i += ch_len;
    }
    out
}

fn is_boilerplate_banner_comment(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("// jarde: presentation of `")
        || trimmed.starts_with("// jarde: not a compilable project:")
        || trimmed.starts_with("// @method ")
        || trimmed.starts_with("// @declaration ")
        || trimmed == "// recovered from bytecode; presentation is not claimed to compile"
}

fn strip_boilerplate_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.split_inclusive('\n') {
        if is_boilerplate_banner_comment(line) {
            continue;
        }
        out.push_str(line);
    }
    out
}

/// Converts a Jarde-emitted hex floating-point literal (`0x[01].[hex]p[exp][f|d]`) into its
/// shortest decimal literal ONLY when reparsing the decimal produces the exact IEEE-754 bits.
pub(crate) fn hex_float_to_bit_exact_decimal(token: &str) -> Option<String> {
    let body = token.strip_prefix("0x")?;
    let (body, suffix) = if let Some(b) = body.strip_suffix('f') {
        (b, 'f')
    } else {
        (body.strip_suffix('d')?, 'd')
    };
    let (significand, exp_str) = body.split_once('p')?;
    let (int_str, frac_str) = significand.split_once('.')?;
    let int_digit = u32::from_str_radix(int_str, 16).ok()?;
    let exp: i32 = exp_str.parse().ok()?;
    if int_digit > 1 {
        return None;
    }

    match suffix {
        'f' => {
            if frac_str.len() != 6 {
                return None;
            }
            let frac_shifted = u32::from_str_radix(frac_str, 16).ok()?;
            if frac_shifted & 1 != 0 {
                return None;
            }
            let mantissa = frac_shifted >> 1;
            let bits = if int_digit == 0 {
                if exp != -126 {
                    return None;
                }
                mantissa
            } else {
                if !(-126..=127).contains(&exp) {
                    return None;
                }
                (((exp + 127) as u32) << 23) | mantissa
            };
            let val = f32::from_bits(bits);
            if !val.is_finite() {
                return None;
            }
            let fixed = {
                let mut s = format!("{val}");
                if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                    s.push_str(".0");
                }
                s
            };
            let sci = format!("{val:e}");
            let dec = if sci.len() < fixed.len() { sci } else { fixed };
            let reparsed: f32 = dec.parse().ok()?;
            (reparsed.to_bits() == bits).then(|| format!("{dec}f"))
        }
        'd' => {
            if frac_str.len() != 13 {
                return None;
            }
            let mantissa = u64::from_str_radix(frac_str, 16).ok()?;
            let bits = if int_digit == 0 {
                if exp != -1022 {
                    return None;
                }
                mantissa
            } else {
                if !(-1022..=1023).contains(&exp) {
                    return None;
                }
                (((exp + 1023) as u64) << 52) | mantissa
            };
            let val = f64::from_bits(bits);
            if !val.is_finite() {
                return None;
            }
            let fixed = {
                let mut s = format!("{val}");
                if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                    s.push_str(".0");
                }
                s
            };
            let sci = format!("{val:e}");
            let dec = if sci.len() < fixed.len() { sci } else { fixed };
            let reparsed: f64 = dec.parse().ok()?;
            (reparsed.to_bits() == bits).then_some(dec)
        }
        _ => None,
    }
}

fn next_code(tokens: &[Token<'_>], mut idx: usize) -> Option<usize> {
    while idx < tokens.len() {
        if !matches!(
            tokens[idx].kind,
            TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment
        ) {
            return Some(idx);
        }
        idx += 1;
    }
    None
}

fn prev_code(tokens: &[Token<'_>], idx: usize) -> Option<usize> {
    let mut i = idx;
    while i > 0 {
        i -= 1;
        if !matches!(
            tokens[i].kind,
            TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment
        ) {
            return Some(i);
        }
    }
    None
}

fn rewrite_hex_floats(tokens: &mut [Token<'_>]) {
    for tok in tokens.iter_mut() {
        if tok.kind == TokenKind::Number
            && let Some(dec) = hex_float_to_bit_exact_decimal(&tok.text)
        {
            tok.text = Cow::Owned(dec);
        }
    }
}

fn omit_extends_object<'a>(tokens: Vec<Token<'a>>) -> Vec<Token<'a>> {
    let mut removals: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i < tokens.len() {
        if tokens[i].kind == TokenKind::Ident
            && tokens[i].text == "extends"
            && let Some(t1) = next_code(&tokens, i + 1)
            && tokens[t1].kind == TokenKind::Ident
            && tokens[t1].text == "java"
            && let Some(t2) = next_code(&tokens, t1 + 1)
            && tokens[t2].kind == TokenKind::Punct
            && tokens[t2].text == "."
            && let Some(t3) = next_code(&tokens, t2 + 1)
            && tokens[t3].kind == TokenKind::Ident
            && tokens[t3].text == "lang"
            && let Some(t4) = next_code(&tokens, t3 + 1)
            && tokens[t4].kind == TokenKind::Punct
            && tokens[t4].text == "."
            && let Some(t5) = next_code(&tokens, t4 + 1)
            && tokens[t5].kind == TokenKind::Ident
            && tokens[t5].text == "Object"
            && let Some(after) = next_code(&tokens, t5 + 1)
            && ((tokens[after].kind == TokenKind::Punct && tokens[after].text == "{")
                || (tokens[after].kind == TokenKind::Ident
                    && matches!(tokens[after].text.as_ref(), "implements" | "permits")))
        {
            removals.push((i, t5));
            i = t5 + 1;
            continue;
        }
        i += 1;
    }
    if removals.is_empty() {
        return tokens;
    }
    let mut out = Vec::with_capacity(tokens.len());
    let mut rem_idx = 0usize;
    for (idx, tok) in tokens.into_iter().enumerate() {
        if let Some(&(start, end)) = removals.get(rem_idx) {
            if idx == start {
                // Also drop one preceding single-line whitespace token if present so we don't leave a
                // double space before `{` / `implements` / `permits`.
                if out.last().is_some_and(|t: &Token<'_>| {
                    t.kind == TokenKind::Whitespace && !t.text.contains('\n')
                }) {
                    out.pop();
                }
                if start == end {
                    rem_idx += 1;
                }
                continue;
            }
            if idx > start && idx <= end {
                if idx == end {
                    rem_idx += 1;
                }
                continue;
            }
        }
        out.push(tok);
    }
    out
}

fn simplify_null_negations<'a>(tokens: Vec<Token<'a>>) -> Vec<Token<'a>> {
    // Non-overlapping edit records `(bang_idx, open_idx, close_idx, inner_cmp_idx, new_op)`
    // collected in a read-only pass so `prev_code` always inspects unmodified tokens.
    let mut edits: Vec<(usize, usize, usize, usize, &'static str)> = Vec::new();
    let mut i = 0usize;
    while i < tokens.len() {
        if tokens[i].kind == TokenKind::Punct
            && tokens[i].text == "!"
            && let Some(open) = next_code(&tokens, i + 1)
            && tokens[open].kind == TokenKind::Punct
            && tokens[open].text == "("
            && let Some((close, inner_cmp, new_op)) = match_simple_null_cmp(&tokens, open)
            && prev_code(&tokens, i).is_some_and(|p| {
                matches!(
                    tokens[p].text.as_ref(),
                    "(" | "&&" | "||" | "=" | "?" | ":" | "," | "return" | "when"
                )
            })
        {
            edits.push((i, open, close, inner_cmp, new_op));
            i = close + 1;
            continue;
        }
        i += 1;
    }
    if edits.is_empty() {
        return tokens;
    }
    let mut out = Vec::with_capacity(tokens.len());
    let mut edit_idx = 0usize;
    for (idx, tok) in tokens.into_iter().enumerate() {
        if let Some(&(bang, open, close, inner_cmp, new_op)) = edits.get(edit_idx) {
            if idx >= bang && idx <= open {
                continue;
            }
            if idx > open && idx < close {
                if idx == inner_cmp {
                    out.push(Token {
                        kind: TokenKind::Punct,
                        text: Cow::Borrowed(new_op),
                    });
                } else {
                    out.push(tok);
                }
                continue;
            }
            if idx == close {
                edit_idx += 1;
                continue;
            }
        }
        out.push(tok);
    }
    out
}

/// Recognizes `(<primary> == null)` or `(<primary> != null)` with no top-level binary operators
/// inside `<primary>`, returning `(close_paren_idx, cmp_idx, flipped_op)`.
fn match_simple_null_cmp(
    tokens: &[Token<'_>],
    open: usize,
) -> Option<(usize, usize, &'static str)> {
    let mut depth = 0usize;
    let mut cmp_idx = None;
    let mut close = None;
    let mut j = open + 1;
    while j < tokens.len() {
        let tok = &tokens[j];
        if tok.kind == TokenKind::Punct {
            match tok.text.as_ref() {
                "(" | "[" => depth += 1,
                ")" => {
                    if depth == 0 {
                        close = Some(j);
                        break;
                    }
                    depth -= 1;
                }
                "]" => {
                    if depth == 0 {
                        return None;
                    }
                    depth -= 1;
                }
                "==" | "!=" if depth == 0 => {
                    if cmp_idx.is_some() {
                        return None;
                    }
                    cmp_idx = Some(j);
                }
                "&&" | "||" | "?" | ":" | "=" | "<" | ">" | "<=" | ">=" | "+" | "-" | "*" | "/"
                | "%" | "&" | "|" | "^"
                    if depth == 0 =>
                {
                    return None;
                }
                _ => {}
            }
        }
        j += 1;
    }
    let close = close?;
    let cmp_idx = cmp_idx?;
    let rhs = next_code(tokens, cmp_idx + 1)?;
    if tokens[rhs].kind != TokenKind::Ident || tokens[rhs].text != "null" {
        return None;
    }
    if next_code(tokens, rhs + 1) != Some(close) {
        return None;
    }
    // Ensure LHS is non-empty.
    if next_code(tokens, open + 1) == Some(cmp_idx) {
        return None;
    }
    let flipped = if tokens[cmp_idx].text == "==" {
        "!="
    } else {
        "=="
    };
    Some((close, cmp_idx, flipped))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BraceKind {
    TypeBody,
    MethodBody,
    ControlOrOther,
}

/// Removes a trailing `return;` statement immediately closing a `void` method or constructor body
/// (`BraceKind::MethodBody`). Never touches early returns inside `if`/loops/switches/try blocks.
///
/// When `bare_method_root` is `true` (used for standalone method-body recovery outputs that begin
/// directly at `{` without an enclosing class or method signature), the first top-level `{` is
/// classified directly as `BraceKind::MethodBody`, while all nested braces continue through
/// [`classify_open_brace`].
fn omit_trailing_void_returns_inner<'a>(
    tokens: Vec<Token<'a>>,
    bare_method_root: bool,
) -> Vec<Token<'a>> {
    let mut brace_stack: Vec<BraceKind> = Vec::new();
    let mut remove = vec![false; tokens.len()];
    let mut any_removed = false;

    // Classify every `{` and detect standalone `return;` directly before a `MethodBody` closing `}`.
    let mut i = 0usize;
    while i < tokens.len() {
        if tokens[i].kind == TokenKind::Punct && tokens[i].text == "{" {
            let kind = if bare_method_root && brace_stack.is_empty() {
                BraceKind::MethodBody
            } else {
                classify_open_brace(&tokens, i, brace_stack.last().copied())
            };
            brace_stack.push(kind);
            i += 1;
            continue;
        }
        if tokens[i].kind == TokenKind::Punct && tokens[i].text == "}" {
            brace_stack.pop();
            i += 1;
            continue;
        }
        if brace_stack.last() == Some(&BraceKind::MethodBody)
            && tokens[i].kind == TokenKind::Ident
            && tokens[i].text == "return"
            && let Some(semi) = next_code(&tokens, i + 1)
            && tokens[semi].kind == TokenKind::Punct
            && tokens[semi].text == ";"
            && let Some(close) = next_code(&tokens, semi + 1)
            && tokens[close].kind == TokenKind::Punct
            && tokens[close].text == "}"
            && prev_code(&tokens, i).is_some_and(|p| {
                tokens[p].kind == TokenKind::Punct
                    && matches!(tokens[p].text.as_ref(), ";" | "{" | "}")
            })
        {
            // Only remove when there are NO diagnostic/fallback comments between `return;` and `}`.
            let has_comment_between = tokens[i..close]
                .iter()
                .any(|t| matches!(t.kind, TokenKind::LineComment | TokenKind::BlockComment));
            if !has_comment_between {
                any_removed = true;
                for slot in &mut remove[i..=semi] {
                    *slot = true;
                }
            }
        }
        i += 1;
    }

    if !any_removed {
        return tokens;
    }

    // Reconstruct tokens while cleanly collapsing blank lines left by removed `return;` statements.
    let mut out: Vec<Token<'a>> = Vec::with_capacity(tokens.len());
    let mut iter = tokens.into_iter().enumerate().peekable();
    while let Some((j, tok)) = iter.next() {
        if remove[j] {
            // Trim trailing spaces after the last `\n` from the preceding whitespace token.
            if let Some(prev) = out.last_mut()
                && prev.kind == TokenKind::Whitespace
                && let Some(nl) = prev.text.rfind('\n')
            {
                match &mut prev.text {
                    Cow::Borrowed(s) => *s = &s[..nl + 1],
                    Cow::Owned(s) => s.truncate(nl + 1),
                }
            }
            while let Some(&(next_j, _)) = iter.peek() {
                if remove[next_j] {
                    iter.next();
                } else {
                    break;
                }
            }
            // Also drop one leading `\n` from the following whitespace token (the newline after `;`).
            if let Some((_, next_tok)) = iter.next() {
                if next_tok.kind == TokenKind::Whitespace && next_tok.text.starts_with('\n') {
                    let trimmed = match next_tok.text {
                        Cow::Borrowed(s) => Cow::Borrowed(s.strip_prefix('\n').unwrap_or(s)),
                        Cow::Owned(mut s) => {
                            s.remove(0);
                            Cow::Owned(s)
                        }
                    };
                    if !trimmed.is_empty() {
                        out.push(Token {
                            kind: TokenKind::Whitespace,
                            text: trimmed,
                        });
                    }
                } else {
                    out.push(next_tok);
                }
            }
            continue;
        }
        out.push(tok);
    }
    out
}

fn classify_open_brace(
    tokens: &[Token<'_>],
    open_idx: usize,
    parent: Option<BraceKind>,
) -> BraceKind {
    // Scan backwards inside the header preceding `{` (stopping at `;`, `{`, `}`).
    let mut paren_depth = 0usize;
    let mut angle_depth = 0usize;
    let mut saw_type_keyword = false;
    let mut saw_control_keyword = false;
    let mut saw_assign_or_array = false;
    let mut saw_new = false;
    let mut saw_close_paren = false;
    let mut j = open_idx;
    while j > 0 {
        j -= 1;
        let tok = &tokens[j];
        if matches!(
            tok.kind,
            TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment
        ) {
            continue;
        }
        if tok.kind == TokenKind::Punct {
            match tok.text.as_ref() {
                ")" => {
                    if paren_depth == 0 {
                        saw_close_paren = true;
                    }
                    paren_depth += 1;
                }
                "(" => {
                    if paren_depth == 0 {
                        saw_assign_or_array = true;
                        break;
                    }
                    paren_depth -= 1;
                }
                ">" => angle_depth += 1,
                "<" => angle_depth = angle_depth.saturating_sub(1),
                ";" | "{" | "}" if paren_depth == 0 => break,
                "=" | "->" if paren_depth == 0 && angle_depth == 0 => {
                    saw_assign_or_array = true;
                    break;
                }
                _ => {}
            }
        } else if tok.kind == TokenKind::Ident && paren_depth == 0 && angle_depth == 0 {
            match tok.text.as_ref() {
                "class" | "interface" | "enum" | "record" => {
                    saw_type_keyword = true;
                    break;
                }
                "if" | "else" | "for" | "while" | "do" | "switch" | "try" | "catch" | "finally"
                | "synchronized" => {
                    saw_control_keyword = true;
                    break;
                }
                "new" => {
                    saw_new = true;
                    break;
                }
                _ => {}
            }
        }
    }
    if saw_type_keyword || saw_new {
        return BraceKind::TypeBody;
    }
    if saw_control_keyword || saw_assign_or_array {
        return BraceKind::ControlOrOther;
    }
    if parent == Some(BraceKind::TypeBody) && saw_close_paren {
        return BraceKind::MethodBody;
    }
    BraceKind::ControlOrOther
}

/// True reserved Java keywords plus boolean/null literals, excluding contextual keywords
/// (`permits`, `record`, `sealed`, `var`, `when`, `yield`) that may legally appear as package
/// segments or (for `when`) type identifiers.
fn is_reserved_java_keyword(s: &str) -> bool {
    matches!(
        s,
        "abstract"
            | "assert"
            | "boolean"
            | "break"
            | "byte"
            | "case"
            | "catch"
            | "char"
            | "class"
            | "const"
            | "continue"
            | "default"
            | "do"
            | "double"
            | "else"
            | "enum"
            | "extends"
            | "false"
            | "final"
            | "finally"
            | "float"
            | "for"
            | "goto"
            | "if"
            | "implements"
            | "import"
            | "instanceof"
            | "int"
            | "interface"
            | "long"
            | "native"
            | "new"
            | "null"
            | "package"
            | "private"
            | "protected"
            | "public"
            | "return"
            | "short"
            | "static"
            | "strictfp"
            | "super"
            | "switch"
            | "synchronized"
            | "this"
            | "throw"
            | "throws"
            | "transient"
            | "true"
            | "try"
            | "void"
            | "volatile"
            | "while"
    )
}

fn is_java_keyword(s: &str) -> bool {
    is_reserved_java_keyword(s)
        || matches!(
            s,
            "permits" | "record" | "sealed" | "var" | "when" | "yield"
        )
}

fn is_package_segment(s: &str) -> bool {
    !s.is_empty()
        && !is_java_keyword(s)
        && s.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn is_simple_type_ident(s: &str) -> bool {
    !s.is_empty() && !s.contains('$') && s.bytes().next().is_some_and(|b| b.is_ascii_uppercase())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InheritedScopeProof {
    /// Current and all enclosing types inherit only member-free bases (only `java.lang.Object` or
    /// a `record` without `implements` implicitly extending `java.lang.Record`), with no
    /// `implements`, no `enum`, and no non-`java.lang.Object` anonymous class.
    ClosedNoInheritedMembers,
    /// An unproved superclass (including `enum`, `interface extends`, or non-`java.lang.Object`
    /// `class extends`), any `implements`, or a non-`java.lang.Object` anonymous class is in scope.
    OpenUnproved,
}

struct TypeDeclHeader {
    name_idx: usize,
    body_open_brace: usize,
    body_scope: InheritedScopeProof,
    /// For a `record` carrying `implements`, the inclusive token span `(open_paren, close_paren)`
    /// of its component parameter list, which lies inside the record's inherited scope (JLS §8.10.3).
    open_record_components: Option<(usize, usize)>,
}

fn read_qualified_name(tokens: &[Token<'_>], start: usize) -> Option<(String, usize)> {
    let first = next_code(tokens, start)?;
    if tokens[first].kind != TokenKind::Ident || is_reserved_java_keyword(&tokens[first].text) {
        return None;
    }
    let mut name = tokens[first].text.as_ref().to_owned();
    let mut end = first;
    while let Some(dot) = next_code(tokens, end + 1) {
        if tokens[dot].kind != TokenKind::Punct || tokens[dot].text != "." {
            break;
        }
        let Some(seg) = next_code(tokens, dot + 1) else {
            break;
        };
        if tokens[seg].kind != TokenKind::Ident || is_reserved_java_keyword(&tokens[seg].text) {
            break;
        }
        name.push('.');
        name.push_str(&tokens[seg].text);
        end = seg;
    }
    Some((name, end))
}

fn skip_parens(tokens: &[Token<'_>], open_idx: usize) -> Option<usize> {
    if tokens.get(open_idx)?.kind != TokenKind::Punct || tokens[open_idx].text != "(" {
        return None;
    }
    let mut depth = 0usize;
    let mut j = open_idx;
    while j < tokens.len() {
        if tokens[j].kind == TokenKind::Punct {
            if tokens[j].text == "(" {
                depth += 1;
            } else if tokens[j].text == ")" {
                depth -= 1;
                if depth == 0 {
                    return Some(j);
                }
            }
        }
        j += 1;
    }
    None
}

fn skip_angle_brackets(tokens: &[Token<'_>], lt_idx: usize) -> Option<usize> {
    if tokens.get(lt_idx)?.kind != TokenKind::Punct || tokens[lt_idx].text != "<" {
        return None;
    }
    let mut angle_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut j = lt_idx;
    while j < tokens.len() {
        let tok = &tokens[j];
        if tok.kind == TokenKind::Punct {
            match tok.text.as_ref() {
                "(" => paren_depth += 1,
                ")" => {
                    if paren_depth == 0 {
                        return None;
                    }
                    paren_depth -= 1;
                }
                "<" if paren_depth == 0 => angle_depth += 1,
                ">" if paren_depth == 0 => {
                    angle_depth = angle_depth.saturating_sub(1);
                    if angle_depth == 0 {
                        return Some(j);
                    }
                }
                ";" | "{" | "}" if paren_depth == 0 => return None,
                _ => {}
            }
        }
        j += 1;
    }
    None
}

fn skip_leading_annotations(tokens: &[Token<'_>], mut idx: usize) -> Option<(usize, bool)> {
    let mut saw_any = false;
    loop {
        let cur = next_code(tokens, idx)?;
        if tokens[cur].kind != TokenKind::Punct || tokens[cur].text != "@" {
            return Some((cur, saw_any));
        }
        saw_any = true;
        let (_, end) = read_qualified_name(tokens, cur + 1)?;
        let after = next_code(tokens, end + 1)?;
        if tokens[after].kind == TokenKind::Punct && tokens[after].text == "(" {
            let close = skip_parens(tokens, after)?;
            idx = close + 1;
        } else {
            idx = after;
        }
    }
}

/// Recognizes a type declaration header (`class`/`interface`/`enum`/`record`) starting at `kw_idx`
/// in a single forward scan, applying contextual-keyword guardrails for `record` and computing
/// whether the declared body (and record component header, when `implements` is present) enters
/// `OpenUnproved`.
fn parse_type_decl_header(tokens: &[Token<'_>], kw_idx: usize) -> Option<TypeDeclHeader> {
    if tokens.get(kw_idx)?.kind != TokenKind::Ident {
        return None;
    }
    let kw = tokens[kw_idx].text.as_ref();
    if !matches!(kw, "class" | "interface" | "enum" | "record") {
        return None;
    }
    if prev_code(tokens, kw_idx).is_some_and(|p| {
        tokens[p].kind == TokenKind::Punct && matches!(tokens[p].text.as_ref(), "." | "::")
    }) {
        return None;
    }
    let name_idx = next_code(tokens, kw_idx + 1)?;
    if tokens[name_idx].kind != TokenKind::Ident || is_reserved_java_keyword(&tokens[name_idx].text)
    {
        return None;
    }

    let mut paren_depth = 0usize;
    let mut angle_depth = 0usize;
    let mut has_extends = false;
    let mut has_non_object_extends = false;
    let mut has_implements = false;
    let mut record_header: Option<(usize, usize)> = None;
    let mut current_record_open: Option<usize> = None;

    let mut j = name_idx + 1;
    while j < tokens.len() {
        let tok = &tokens[j];
        if matches!(
            tok.kind,
            TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment
        ) {
            j += 1;
            continue;
        }
        if tok.kind == TokenKind::Punct {
            match tok.text.as_ref() {
                "(" => {
                    if paren_depth == 0
                        && angle_depth == 0
                        && kw == "record"
                        && record_header.is_none()
                        && !has_implements
                    {
                        current_record_open = Some(j);
                    }
                    paren_depth += 1;
                }
                ")" => {
                    if paren_depth == 0 {
                        return None;
                    }
                    paren_depth -= 1;
                    if paren_depth == 0
                        && angle_depth == 0
                        && let Some(open) = current_record_open.take()
                    {
                        record_header = Some((open, j));
                    }
                }
                "<" if paren_depth == 0 => angle_depth += 1,
                ">" if paren_depth == 0 => {
                    if angle_depth == 0 {
                        return None;
                    }
                    angle_depth -= 1;
                }
                ";" | "=" | "}" if paren_depth == 0 && angle_depth == 0 => return None,
                "{" if paren_depth == 0 && angle_depth == 0 => {
                    if kw == "record" && record_header.is_none() {
                        return None;
                    }
                    let body_scope = match kw {
                        "enum" => InheritedScopeProof::OpenUnproved,
                        "interface" => {
                            if has_extends {
                                InheritedScopeProof::OpenUnproved
                            } else {
                                InheritedScopeProof::ClosedNoInheritedMembers
                            }
                        }
                        "class" => {
                            if has_non_object_extends || has_implements {
                                InheritedScopeProof::OpenUnproved
                            } else {
                                InheritedScopeProof::ClosedNoInheritedMembers
                            }
                        }
                        "record" => {
                            if has_implements {
                                InheritedScopeProof::OpenUnproved
                            } else {
                                InheritedScopeProof::ClosedNoInheritedMembers
                            }
                        }
                        _ => unreachable!(),
                    };
                    let open_record_components = (kw == "record" && has_implements)
                        .then_some(record_header)
                        .flatten();
                    return Some(TypeDeclHeader {
                        name_idx,
                        body_open_brace: j,
                        body_scope,
                        open_record_components,
                    });
                }
                _ => {}
            }
        } else if tok.kind == TokenKind::Ident && paren_depth == 0 && angle_depth == 0 {
            match tok.text.as_ref() {
                "extends" => {
                    has_extends = true;
                    if kw == "class" {
                        let is_object =
                            read_qualified_name(tokens, j + 1).is_some_and(|(name, end)| {
                                name == "java.lang.Object"
                                    && !next_code(tokens, end + 1).is_some_and(|n| {
                                        tokens[n].kind == TokenKind::Punct
                                            && matches!(tokens[n].text.as_ref(), "<" | ".")
                                    })
                            });
                        if !is_object {
                            has_non_object_extends = true;
                        }
                    }
                }
                "implements" => has_implements = true,
                "throws" => return None,
                _ => {}
            }
        }
        j += 1;
    }
    None
}

/// Recognizes an anonymous class creation `new <Type> [ <...> ] ( ... ) {` in a forward scan,
/// strictly rejecting array initializers (`new T[] { ... }`) and lambdas (`(...) -> { ... }`),
/// and ignoring `<`/`>` inside constructor argument parentheses.
fn parse_anonymous_class_new(
    tokens: &[Token<'_>],
    new_idx: usize,
) -> Option<(usize, InheritedScopeProof)> {
    if tokens.get(new_idx)?.kind != TokenKind::Ident || tokens[new_idx].text != "new" {
        return None;
    }
    if prev_code(tokens, new_idx)
        .is_some_and(|p| tokens[p].kind == TokenKind::Punct && tokens[p].text == "::")
    {
        return None;
    }
    let is_qualified_new = prev_code(tokens, new_idx)
        .is_some_and(|p| tokens[p].kind == TokenKind::Punct && tokens[p].text == ".");

    let mut has_extra_syntax = false;
    let mut cur = next_code(tokens, new_idx + 1)?;

    // Optional explicit constructor type arguments: `new <T> Foo(...) { ... }`.
    if tokens[cur].kind == TokenKind::Punct && tokens[cur].text == "<" {
        has_extra_syntax = true;
        let close = skip_angle_brackets(tokens, cur)?;
        cur = next_code(tokens, close + 1)?;
    }

    let (after_ann, saw_ann) = skip_leading_annotations(tokens, cur)?;
    if saw_ann {
        has_extra_syntax = true;
    }
    cur = after_ann;

    if tokens[cur].kind != TokenKind::Ident || is_reserved_java_keyword(&tokens[cur].text) {
        return None;
    }
    let mut type_name = tokens[cur].text.as_ref().to_owned();
    let mut end = cur;

    loop {
        let next = next_code(tokens, end + 1)?;
        if tokens[next].kind != TokenKind::Punct {
            return None;
        }
        match tokens[next].text.as_ref() {
            "<" => {
                has_extra_syntax = true;
                end = skip_angle_brackets(tokens, next)?;
            }
            "." => {
                let (seg, seg_ann) = skip_leading_annotations(tokens, next + 1)?;
                if seg_ann {
                    has_extra_syntax = true;
                }
                if tokens[seg].kind != TokenKind::Ident
                    || is_reserved_java_keyword(&tokens[seg].text)
                {
                    return None;
                }
                type_name.push('.');
                type_name.push_str(&tokens[seg].text);
                end = seg;
            }
            "(" => {
                let close_paren = skip_parens(tokens, next)?;
                let after_paren = next_code(tokens, close_paren + 1)?;
                if tokens[after_paren].kind == TokenKind::Punct && tokens[after_paren].text == "{" {
                    let scope = if !is_qualified_new
                        && !has_extra_syntax
                        && type_name == "java.lang.Object"
                    {
                        InheritedScopeProof::ClosedNoInheritedMembers
                    } else {
                        InheritedScopeProof::OpenUnproved
                    };
                    return Some((after_paren, scope));
                }
                return None;
            }
            _ => return None,
        }
    }
}

/// Computes `InheritedScopeProof` for every token in a single forward lexical scope-stack pass
/// over the canonical (pre-shortening) token stream.
fn compute_inherited_scopes(
    tokens: &[Token<'_>],
    in_header_directive: impl Fn(usize) -> bool,
) -> Vec<InheritedScopeProof> {
    const FLAG_OPEN_BRACE_UNPROVED: u8 = 1 << 0;
    const FLAG_FORCED_OPEN_TOKEN: u8 = 1 << 1;
    let mut flags = vec![0u8; tokens.len()];

    for i in 0..tokens.len() {
        if in_header_directive(i) || tokens[i].kind != TokenKind::Ident {
            continue;
        }
        match tokens[i].text.as_ref() {
            "class" | "interface" | "enum" | "record" => {
                if let Some(decl) = parse_type_decl_header(tokens, i) {
                    if decl.body_scope == InheritedScopeProof::OpenUnproved {
                        flags[decl.body_open_brace] |= FLAG_OPEN_BRACE_UNPROVED;
                    }
                    if let Some((open, close)) = decl.open_record_components {
                        for flag in &mut flags[open..=close] {
                            *flag |= FLAG_FORCED_OPEN_TOKEN;
                        }
                    }
                }
            }
            "new" => {
                if let Some((brace, InheritedScopeProof::OpenUnproved)) =
                    parse_anonymous_class_new(tokens, i)
                {
                    flags[brace] |= FLAG_OPEN_BRACE_UNPROVED;
                }
            }
            _ => {}
        }
    }

    let mut brace_stack: Vec<InheritedScopeProof> = Vec::new();
    let mut open_depth = 0usize;
    let mut token_scope = vec![InheritedScopeProof::ClosedNoInheritedMembers; tokens.len()];

    for i in 0..tokens.len() {
        if tokens[i].kind == TokenKind::Punct {
            if tokens[i].text == "{" {
                let frame = if flags[i] & FLAG_OPEN_BRACE_UNPROVED != 0 {
                    InheritedScopeProof::OpenUnproved
                } else {
                    InheritedScopeProof::ClosedNoInheritedMembers
                };
                if frame == InheritedScopeProof::OpenUnproved {
                    open_depth += 1;
                }
                brace_stack.push(frame);
            } else if tokens[i].text == "}"
                && let Some(popped) = brace_stack.pop()
                && popped == InheritedScopeProof::OpenUnproved
            {
                open_depth = open_depth.saturating_sub(1);
            }
        }
        if open_depth > 0 || (flags[i] & FLAG_FORCED_OPEN_TOKEN != 0) {
            token_scope[i] = InheritedScopeProof::OpenUnproved;
        }
    }

    token_scope
}

struct QualifiedOccurrence<'t> {
    start_idx: usize,
    end_idx: usize,
    package: String,
    simple: &'t str,
}

/// Plans collision-free `import` declarations and shortens `java.lang.*`, same-package, and
/// non-colliding external package qualifiers over the token stream.
fn plan_and_apply_imports<'a>(
    tokens: Vec<Token<'a>>,
    same_package_types: &BTreeSet<String>,
) -> Vec<Token<'a>> {
    let (package_semi_idx, imports_to_add, approved) = {
        let tokens: &[Token<'a>] = &tokens;

        // 1. Locate `package a.b.c;` if present, and any existing `import` statements.
        let mut current_package: Option<String> = None;
        let mut package_semi_idx: Option<usize> = None;
        let mut skip_ranges: Vec<std::ops::Range<usize>> = Vec::new();
        let mut i = 0usize;
        while i < tokens.len() {
            if tokens[i].kind == TokenKind::Ident && tokens[i].text == "package" {
                let mut pkg = String::new();
                let mut j = i + 1;
                while j < tokens.len() {
                    if tokens[j].kind == TokenKind::Punct && tokens[j].text == ";" {
                        package_semi_idx = Some(j);
                        skip_ranges.push(i..j + 1);
                        break;
                    }
                    if matches!(tokens[j].kind, TokenKind::Ident | TokenKind::Punct) {
                        pkg.push_str(&tokens[j].text);
                    }
                    j += 1;
                }
                if !pkg.is_empty() {
                    current_package = Some(pkg);
                }
                i = j + 1;
                continue;
            }
            if tokens[i].kind == TokenKind::Ident && tokens[i].text == "import" {
                let mut j = i + 1;
                while j < tokens.len() {
                    if tokens[j].kind == TokenKind::Punct && tokens[j].text == ";" {
                        skip_ranges.push(i..j + 1);
                        break;
                    }
                    j += 1;
                }
                i = j + 1;
                continue;
            }
            i += 1;
        }

        let in_header_directive = |idx: usize| skip_ranges.iter().any(|r| r.contains(&idx));
        let token_scope = compute_inherited_scopes(tokens, in_header_directive);

        // 2. Collect declared type names (top-level vs nested), type parameters, and value identifiers
        //    so we never shadow a local/field/parameter/nested-type/type-param.
        let mut top_level_type: Option<&str> = None;
        let mut nested_types: BTreeSet<&str> = BTreeSet::new();
        let mut type_params: BTreeSet<&str> = BTreeSet::new();
        let mut value_idents: BTreeSet<&str> = BTreeSet::new();
        let mut bare_upper_idents: BTreeSet<&str> = BTreeSet::new();

        let mut brace_depth = 0usize;
        let mut k = 0usize;
        while k < tokens.len() {
            if in_header_directive(k) {
                k += 1;
                continue;
            }
            let tok = &tokens[k];
            if tok.kind == TokenKind::Punct {
                if tok.text == "{" {
                    brace_depth += 1;
                } else if tok.text == "}" {
                    brace_depth = brace_depth.saturating_sub(1);
                }
            } else if tok.kind == TokenKind::Ident {
                if let Some(decl) = parse_type_decl_header(tokens, k) {
                    let name = tokens[decl.name_idx].text.as_ref();
                    if brace_depth == 0 && top_level_type.is_none() {
                        top_level_type = Some(name);
                    } else {
                        nested_types.insert(name);
                    }
                    // Also capture type parameter names directly following `<...>`.
                    if let Some(lt) = next_code(tokens, decl.name_idx + 1)
                        && tokens[lt].kind == TokenKind::Punct
                        && tokens[lt].text == "<"
                    {
                        collect_type_param_names(tokens, lt, &mut type_params);
                    }
                    k = decl.name_idx + 1;
                    continue;
                } else if !is_java_keyword(&tok.text) {
                    let preceded_by_dot = prev_code(tokens, k).is_some_and(|p| {
                        tokens[p].kind == TokenKind::Punct && tokens[p].text == "."
                    });
                    if !preceded_by_dot {
                        let followed_by_dot = next_code(tokens, k + 1).is_some_and(|n| {
                            tokens[n].kind == TokenKind::Punct && tokens[n].text == "."
                        });
                        if !followed_by_dot
                            && tok
                                .text
                                .bytes()
                                .next()
                                .is_some_and(|b| b.is_ascii_lowercase())
                        {
                            // Any bare lowercase identifier (not preceded or followed by `.`) could be
                            // a local/field/parameter name; track it so we never treat it as a package
                            // prefix.
                            value_idents.insert(tok.text.as_ref());
                        } else if tok
                            .text
                            .bytes()
                            .next()
                            .is_some_and(|b| b.is_ascii_uppercase())
                        {
                            // Track every bare uppercase identifier (including `Double.NaN` followed by
                            // `.`) except method/constructor declarations or calls `Name(` (unless
                            // preceded by `new` or `@`).
                            let followed_by_lparen = next_code(tokens, k + 1).is_some_and(|n| {
                                tokens[n].kind == TokenKind::Punct && tokens[n].text == "("
                            });
                            let preceded_by_new_or_at = prev_code(tokens, k).is_some_and(|p| {
                                (tokens[p].kind == TokenKind::Ident && tokens[p].text == "new")
                                    || (tokens[p].kind == TokenKind::Punct && tokens[p].text == "@")
                            });
                            if !followed_by_lparen || preceded_by_new_or_at {
                                bare_upper_idents.insert(tok.text.as_ref());
                            }
                        }
                    }
                }
            }
            k += 1;
        }

        // Also capture method-level type parameters (`public static <T extends ...> ...`).
        for idx in 0..tokens.len() {
            if in_header_directive(idx) {
                continue;
            }
            if tokens[idx].kind == TokenKind::Punct
                && tokens[idx].text == "<"
                && prev_code(tokens, idx).is_some_and(|p| {
                    tokens[p].kind == TokenKind::Ident
                        && matches!(
                            tokens[p].text.as_ref(),
                            "public"
                                | "protected"
                                | "private"
                                | "static"
                                | "final"
                                | "abstract"
                                | "synchronized"
                                | "default"
                                | "native"
                        )
                })
            {
                collect_type_param_names(tokens, idx, &mut type_params);
            }
        }

        // 3. Scan all candidate package-qualified type references `pkg.Simple`.
        let mut occurrences: Vec<QualifiedOccurrence<'_>> = Vec::new();
        let mut idx = 0usize;
        while idx < tokens.len() {
            if in_header_directive(idx)
                || tokens[idx].kind != TokenKind::Ident
                || !is_package_segment(&tokens[idx].text)
            {
                idx += 1;
                continue;
            }
            // Must NOT be preceded by `.`, `::`, identifier (except a keyword like `return`/`new`/`case`/etc.), `)`, or `]`.
            if let Some(prev) = prev_code(tokens, idx) {
                let pt = &tokens[prev];
                if pt.kind == TokenKind::Punct && matches!(pt.text.as_ref(), "." | "::" | ")" | "]")
                {
                    idx += 1;
                    continue;
                }
                if pt.kind == TokenKind::Ident && !is_java_keyword(&pt.text) {
                    idx += 1;
                    continue;
                }
            }
            let first_seg = tokens[idx].text.as_ref();
            if value_idents.contains(first_seg)
                || nested_types.contains(first_seg)
                || top_level_type == Some(first_seg)
                || type_params.contains(first_seg)
            {
                idx += 1;
                continue;
            }
            // Walk `seg0 . seg1 . ... . Simple`.
            let mut pkg_parts: Vec<&str> = vec![first_seg];
            let mut cursor = idx;
            let mut found: Option<(usize, &str)> = None;
            while let Some(dot) = next_code(tokens, cursor + 1) {
                if tokens[dot].kind != TokenKind::Punct || tokens[dot].text != "." {
                    break;
                }
                let Some(next_ident) = next_code(tokens, dot + 1) else {
                    break;
                };
                if tokens[next_ident].kind != TokenKind::Ident {
                    break;
                }
                let seg = tokens[next_ident].text.as_ref();
                if is_package_segment(seg) {
                    pkg_parts.push(seg);
                    cursor = next_ident;
                    continue;
                }
                if is_simple_type_ident(seg) {
                    found = Some((next_ident, seg));
                }
                break;
            }

            if let Some((simple_idx, simple)) = found {
                let package = pkg_parts.join(".");
                let is_same_pkg = current_package.as_deref() == Some(package.as_str());
                let is_java_lang = package == "java.lang";
                let is_multi_seg = pkg_parts.len() >= 2;
                // Reject `foo.bar.Method()` (followed by `(` unless preceded by `new` or `@`).
                let followed_by_lparen = next_code(tokens, simple_idx + 1)
                    .is_some_and(|n| tokens[n].kind == TokenKind::Punct && tokens[n].text == "(");
                let preceded_by_new_or_at = prev_code(tokens, idx).is_some_and(|p| {
                    (tokens[p].kind == TokenKind::Ident && tokens[p].text == "new")
                        || (tokens[p].kind == TokenKind::Punct && tokens[p].text == "@")
                });
                // Also reject if the token directly after `simple` is `(` with no `new`/`@`, or if
                // single-segment package does not match `current_package`.
                if (is_java_lang || is_same_pkg || is_multi_seg)
                    && (!followed_by_lparen || preceded_by_new_or_at)
                {
                    occurrences.push(QualifiedOccurrence {
                        start_idx: idx,
                        end_idx: simple_idx,
                        package,
                        simple,
                    });
                    idx = simple_idx + 1;
                    continue;
                }
            }
            idx += 1;
        }

        // 4. Resolve collisions across all discovered `(package, simple)` pairs BEFORE scope gating,
        //    so a cross-package collision remains visible even when one site stays qualified inside an
        //    `OpenUnproved` inherited scope.
        let mut by_simple: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
        for occ in &occurrences {
            by_simple
                .entry(occ.simple)
                .or_default()
                .insert(occ.package.as_str());
        }

        let mut imports_to_add: BTreeSet<String> = BTreeSet::new();
        let mut approved: Vec<(usize, usize)> = Vec::new();

        for occ in &occurrences {
            if token_scope[occ.start_idx] == InheritedScopeProof::OpenUnproved {
                continue;
            }
            if by_simple[occ.simple].len() != 1 {
                continue;
            }
            if nested_types.contains(occ.simple) || type_params.contains(occ.simple) {
                continue;
            }
            let is_same_pkg = current_package.as_deref() == Some(occ.package.as_str());
            let is_java_lang = occ.package == "java.lang";
            if is_java_lang {
                if top_level_type == Some(occ.simple)
                    || same_package_types.contains(occ.simple)
                    || bare_upper_idents.contains(occ.simple)
                {
                    continue;
                }
                approved.push((occ.start_idx, occ.end_idx));
            } else if is_same_pkg {
                if bare_upper_idents.contains(occ.simple) {
                    continue;
                }
                approved.push((occ.start_idx, occ.end_idx));
            } else {
                // External package: must not collide with top-level class, same-package classes, or
                // any already-bare uppercase identifier (such as an unimported `java.lang` name).
                if top_level_type == Some(occ.simple)
                    || same_package_types.contains(occ.simple)
                    || bare_upper_idents.contains(occ.simple)
                {
                    continue;
                }
                imports_to_add.insert(format!("{}.{}", occ.package, occ.simple));
                approved.push((occ.start_idx, occ.end_idx));
            }
        }

        (package_semi_idx, imports_to_add, approved)
    };

    if approved.is_empty() && imports_to_add.is_empty() {
        return tokens;
    }

    // 5. Rebuild token stream with approved shortenings and insert sorted `import` block.
    let mut out = Vec::with_capacity(tokens.len() + imports_to_add.len() * 2 + 2);
    let mut import_inserted = imports_to_add.is_empty();
    let emit_imports = |out: &mut Vec<Token<'a>>, imports: &BTreeSet<String>, after_pkg: bool| {
        if imports.is_empty() {
            return;
        }
        if after_pkg {
            out.push(Token {
                kind: TokenKind::Whitespace,
                text: Cow::Borrowed("\n\n"),
            });
        }
        for (n, fqcn) in imports.iter().enumerate() {
            if n > 0 {
                out.push(Token {
                    kind: TokenKind::Whitespace,
                    text: Cow::Borrowed("\n"),
                });
            }
            out.push(Token {
                kind: TokenKind::Ident,
                text: Cow::Owned(format!("import {fqcn};")),
            });
        }
        if !after_pkg {
            out.push(Token {
                kind: TokenKind::Whitespace,
                text: Cow::Borrowed("\n\n"),
            });
        }
    };

    if package_semi_idx.is_none() && !import_inserted {
        emit_imports(&mut out, &imports_to_add, false);
        import_inserted = true;
    }

    let mut app_idx = 0usize;
    for (pos, tok) in tokens.into_iter().enumerate() {
        if let Some(&(start_idx, end_idx)) = approved.get(app_idx) {
            if pos >= start_idx && pos < end_idx {
                continue;
            }
            if pos == end_idx {
                out.push(tok);
                app_idx += 1;
                continue;
            }
        }
        out.push(tok);
        if Some(pos) == package_semi_idx && !import_inserted {
            emit_imports(&mut out, &imports_to_add, true);
            import_inserted = true;
        }
    }
    out
}

fn collect_type_param_names<'t>(
    tokens: &'t [Token<'_>],
    lt_idx: usize,
    out: &mut BTreeSet<&'t str>,
) {
    let mut depth = 0usize;
    let mut expect_name = true;
    let mut j = lt_idx;
    while j < tokens.len() {
        let tok = &tokens[j];
        if tok.kind == TokenKind::Punct {
            match tok.text.as_ref() {
                "<" => {
                    depth += 1;
                    if depth == 1 {
                        expect_name = true;
                    }
                }
                ">" => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        break;
                    }
                }
                "," if depth == 1 => expect_name = true,
                _ => {}
            }
        } else if depth == 1 && expect_name && tok.kind == TokenKind::Ident {
            if !is_java_keyword(&tok.text) {
                out.insert(tok.text.as_ref());
            }
            expect_name = false;
        }
        j += 1;
    }
}

fn is_module_info_unit(tokens: &[Token<'_>]) -> bool {
    let mut i = 0usize;
    while i < tokens.len() {
        let tok = &tokens[i];
        match tok.kind {
            TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment => {
                i += 1;
            }
            TokenKind::Punct if tok.text == "@" => {
                // Skip leading module-level annotation (e.g. `@Deprecated` or `@SuppressWarnings(...)`).
                i += 1;
                while i < tokens.len() {
                    let t = &tokens[i];
                    if t.kind == TokenKind::Ident || (t.kind == TokenKind::Punct && t.text == ".") {
                        i += 1;
                    } else if t.kind == TokenKind::Punct && t.text == "(" {
                        let mut depth = 0usize;
                        while i < tokens.len() {
                            if tokens[i].kind == TokenKind::Punct {
                                if tokens[i].text == "(" {
                                    depth += 1;
                                } else if tokens[i].text == ")" {
                                    depth = depth.saturating_sub(1);
                                    if depth == 0 {
                                        i += 1;
                                        break;
                                    }
                                }
                            }
                            i += 1;
                        }
                        break;
                    } else {
                        break;
                    }
                }
            }
            TokenKind::Ident if tok.text == "module" => return true,
            TokenKind::Ident if tok.text == "open" => {
                let mut j = i + 1;
                while j < tokens.len()
                    && matches!(
                        tokens[j].kind,
                        TokenKind::Whitespace | TokenKind::LineComment | TokenKind::BlockComment
                    )
                {
                    j += 1;
                }
                return tokens
                    .get(j)
                    .is_some_and(|t| t.kind == TokenKind::Ident && t.text == "module");
            }
            _ => return false,
        }
    }
    false
}

/// Applies proof-preserving ergonomic presentation passes to one canonical compilation unit,
/// shortening qualified type names only when `same_package_types` provides a closed same-package
/// inventory.
///
/// Passing `Some(same_pkg)` is identical to [`format_ergonomic_source`]. Passing `None` skips
/// `plan_and_apply_imports` and applies only scope-independent simplifications (stripping
/// boilerplate banners, bit-exact decimal floats, omitting `extends java.lang.Object`, simplifying
/// simple null negations, and eliding trailing void `return;`).
pub fn format_ergonomic_source_with_import_scope(
    source: &str,
    same_package_types: Option<&BTreeSet<String>>,
) -> String {
    if source.is_empty() {
        return String::new();
    }
    let stripped = strip_boilerplate_comments(source);
    let mut tokens = tokenize(&stripped);
    if is_module_info_unit(&tokens) {
        let trimmed = stripped.trim_start_matches('\n');
        return if trimmed.len() == stripped.len() {
            stripped
        } else {
            trimmed.to_owned()
        };
    }
    rewrite_hex_floats(&mut tokens);
    let tokens = omit_extends_object(tokens);
    let tokens = simplify_null_negations(tokens);
    let tokens = omit_trailing_void_returns_inner(tokens, false);
    let tokens = match same_package_types {
        Some(same_pkg) => plan_and_apply_imports(tokens, same_pkg),
        None => tokens,
    };

    let mut out = String::with_capacity(stripped.len());
    for tok in tokens {
        out.push_str(&tok.text);
    }
    // Trim leading blank lines left after removing file-top boilerplate comments.
    let trimmed = out.trim_start_matches('\n');
    if trimmed.len() == out.len() {
        out
    } else {
        trimmed.to_owned()
    }
}

/// Applies all proof-preserving ergonomic presentation passes to one canonical compilation unit.
pub fn format_ergonomic_source(source: &str, same_package_types: &BTreeSet<String>) -> String {
    format_ergonomic_source_with_import_scope(source, Some(same_package_types))
}

/// Applies proof-preserving, import-free ergonomic simplifications to a single recovered method
/// body (`RecoveryReport::text`).
///
/// Strips canonical boilerplate comments, converts bit-exact hex floats to decimal, simplifies
/// simple null negations, and elides a redundant trailing `return;` at the bare method root.
/// Never inserts `import` declarations or shortens qualified type names.
pub fn format_ergonomic_method(source: &str) -> String {
    if source.is_empty() {
        return String::new();
    }
    let stripped = strip_boilerplate_comments(source);
    let mut tokens = tokenize(&stripped);
    rewrite_hex_floats(&mut tokens);
    let tokens = simplify_null_negations(tokens);
    let tokens = omit_trailing_void_returns_inner(tokens, true);

    let mut out = String::with_capacity(stripped.len());
    for tok in tokens {
        out.push_str(&tok.text);
    }
    let trimmed = out.trim_start_matches('\n');
    if trimmed.len() == out.len() {
        out
    } else {
        trimmed.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_float_and_double_literals_roundtrip_bit_identically() {
        for bits in [
            0x0000_0000u32,  // +0.0f
            0x0000_0001u32,  // Float.MIN_VALUE subnormal
            0x0080_0000u32,  // Float.MIN_NORMAL
            0x3dcc_cccd_u32, // 0.1f
            0x3f80_0000u32,  // 1.0f
            0x4049_0fdbu32,  // 3.1415927f
            0x7f7f_ffffu32,  // Float.MAX_VALUE
        ] {
            let hex = crate::emit::spell_float(bits);
            let dec = hex_float_to_bit_exact_decimal(&hex).expect("finite float converts");
            let parsed: f32 = dec.strip_suffix('f').unwrap().parse().unwrap();
            assert_eq!(parsed.to_bits(), bits, "hex={hex} dec={dec}");
        }
        assert_eq!(
            hex_float_to_bit_exact_decimal(&crate::emit::spell_float(0x3dcc_cccd)),
            Some("0.1f".to_owned())
        );

        for bits in [
            0x0000_0000_0000_0000u64, // +0.0
            0x0000_0000_0000_0001u64, // Double.MIN_VALUE subnormal
            0x0010_0000_0000_0000u64, // Double.MIN_NORMAL
            0x3fb9_9999_9999_999au64, // 0.1
            0x3ff0_0000_0000_0000u64, // 1.0
            0x4009_1eb8_51eb_851fu64, // 3.14
            0x7fef_ffff_ffff_ffffu64, // Double.MAX_VALUE
        ] {
            let hex = crate::emit::spell_double(bits);
            let dec = hex_float_to_bit_exact_decimal(&hex).expect("finite double converts");
            let parsed: f64 = dec.parse().unwrap();
            assert_eq!(parsed.to_bits(), bits, "hex={hex} dec={dec}");
        }
        assert_eq!(
            hex_float_to_bit_exact_decimal("0x1.91eb851eb851fp1d"),
            Some("3.14".to_owned())
        );
        assert_eq!(
            hex_float_to_bit_exact_decimal("0x1.0000000000000p1d"),
            Some("2.0".to_owned())
        );
    }

    #[test]
    fn ergonomic_formatter_plans_imports_strips_boilerplate_and_preserves_semantics() {
        let canonical = r#"// jarde: presentation of `demo/Sample` from the class file's own declaration and one recovery run per member.
// jarde: not a compilable project: no imports and no resources are claimed.
package demo;

public class Sample extends java.lang.Object {
    public Sample() {
        // @method <init>()V
        // @declaration a constructor of `demo.Sample`, member flags 0x0001
        // recovered from bytecode; presentation is not claimed to compile
        super();
        return;
    }

    public static void work(java.lang.Object arg0, double d) {
        // @method work(Ljava/lang/Object;D)V
        // @declaration a static method of `demo.Sample`, member flags 0x0009
        // recovered from bytecode; presentation is not claimed to compile
        if (!(arg0 != null)) {
            java.lang.System.out.println("0x1.91eb851eb851fp1d java.io.PrintStream");
            return;
        }
        if (!(d < 0x1.91eb851eb851fp1d)) {
            java.io.PrintStream out = java.lang.System.out;
            out.println((java.lang.Object) "ok");
        }
        return;
    }

    public static void bad() {
        // @bytecode 0 1 2
        // unrecovered fallback must stay verbatim
    }
}
"#;
        let same_pkg = BTreeSet::from(["Sample".to_owned()]);
        let out = format_ergonomic_source(canonical, &same_pkg);
        assert!(
            out.starts_with(
                "package demo;\n\nimport java.io.PrintStream;\n\npublic class Sample {"
            ),
            "{out}"
        );
        assert!(!out.contains("extends java.lang.Object"), "{out}");
        assert!(!out.contains("// @method"), "{out}");
        assert!(!out.contains("// jarde: presentation"), "{out}");
        // String literal untouched!
        assert!(
            out.contains("\"0x1.91eb851eb851fp1d java.io.PrintStream\""),
            "{out}"
        );
        // Null negation folded, NaN-sensitive `!(d < 3.14)` preserved!
        assert!(out.contains("if (arg0 == null)"), "{out}");
        assert!(out.contains("if (!(d < 3.14))"), "{out}");
        // Early return inside `if` preserved, trailing void return removed!
        assert!(out.contains("return;\n        }"), "{out}");
        assert!(!out.contains("}\n        return;\n    }"), "{out}");
        // Explicit overload cast preserved!
        assert!(out.contains("out.println((Object) \"ok\");"), "{out}");
        // Diagnostic fallback comment preserved verbatim!
        assert!(out.contains("// @bytecode 0 1 2"), "{out}");
    }

    #[test]
    fn ergonomic_formatter_keeps_fqcn_inside_implements_body_while_shortening_header() {
        let canonical = r#"package demo;

public class Sample extends java.lang.Object implements java.io.Serializable {
    public static void work(java.lang.Object arg0, double d) {
        if (!(arg0 != null)) {
            java.lang.System.out.println("ok");
            return;
        }
        if (!(d < 0x1.91eb851eb851fp1d)) {
            java.io.PrintStream out = java.lang.System.out;
            out.println((java.lang.Object) "ok");
        }
        return;
    }
}
"#;
        let same_pkg = BTreeSet::from(["Sample".to_owned()]);
        let out = format_ergonomic_source(canonical, &same_pkg);
        // Header `implements` lies outside the inherited scope, so `Serializable` shortens.
        assert!(
            out.starts_with(
                "package demo;\n\nimport java.io.Serializable;\n\npublic class Sample implements Serializable {"
            ),
            "{out}"
        );
        // Body lies in `OpenUnproved`, so every type reference inside the body stays FQCN.
        assert!(!out.contains("import java.io.PrintStream;"), "{out}");
        assert!(out.contains("java.lang.Object arg0"), "{out}");
        assert!(out.contains("java.io.PrintStream out"), "{out}");
        assert!(out.contains("java.lang.System.out"), "{out}");
        // Non-name ergonomic passes still preserve semantics cleanly.
        assert!(out.contains("if (arg0 == null)"), "{out}");
        assert!(out.contains("if (!(d < 3.14))"), "{out}");
        assert!(!out.contains("}\n        return;\n    }"), "{out}");
    }

    #[test]
    fn inherited_scope_guard_protects_subclass_enum_record_implements_anonymous_and_shadowing() {
        // 1. Subclass of `java.lang.Thread` must keep `javax.swing.plaf.nimbus.State` FQCN inside
        //    the body, while shortening `java.lang.Thread` in the header `extends` clause.
        let thread_sub = r#"package demo;

public class Probe extends java.lang.Thread {
    public static java.lang.String stateName() {
        return javax.swing.plaf.nimbus.State.class.getName();
    }
}
"#;
        let out = format_ergonomic_source(thread_sub, &BTreeSet::new());
        assert!(out.contains("public class Probe extends Thread {"), "{out}");
        assert!(
            out.contains("javax.swing.plaf.nimbus.State.class.getName()"),
            "{out}"
        );
        assert!(out.contains("java.lang.String stateName()"), "{out}");
        assert!(
            !out.contains("import javax.swing.plaf.nimbus.State;"),
            "{out}"
        );

        // 2. Every `enum` body (even with no `implements`) enters `OpenUnproved` because
        //    `java.lang.Enum` declares `EnumDesc` and implements interfaces.
        let enum_src = r#"package demo;

public enum Kind {
    A;
    public static java.lang.String probe() {
        return other.pkg.EnumDesc.class.getName();
    }
}
"#;
        let out = format_ergonomic_source(enum_src, &BTreeSet::new());
        assert!(out.contains("other.pkg.EnumDesc.class.getName()"), "{out}");
        assert!(out.contains("java.lang.String probe()"), "{out}");
        assert!(!out.contains("import other.pkg.EnumDesc;"), "{out}");

        // 3. `record` WITH `implements` marks BOTH component list `(...)` and body as `OpenUnproved`,
        //    while `record` WITHOUT `implements` stays `ClosedNoInheritedMembers`.
        let rec_impl = r#"package demo;

public record Rec(other.pkg.State s) implements other.pkg.HasState {
    public java.lang.String name() {
        return other.pkg.State.class.getName();
    }
}
"#;
        let out = format_ergonomic_source(rec_impl, &BTreeSet::new());
        assert!(out.contains("import other.pkg.HasState;"), "{out}");
        assert!(!out.contains("import other.pkg.State;"), "{out}");
        assert!(
            out.contains("public record Rec(other.pkg.State s) implements HasState {"),
            "{out}"
        );
        assert!(out.contains("other.pkg.State.class.getName()"), "{out}");

        let rec_plain = r#"package demo;

public record Plain(other.pkg.State s) {
    public java.lang.String name() {
        return other.pkg.State.class.getName();
    }
}
"#;
        let out = format_ergonomic_source(rec_plain, &BTreeSet::new());
        assert!(out.contains("import other.pkg.State;"), "{out}");
        assert!(out.contains("public record Plain(State s) {"), "{out}");
        assert!(out.contains("public String name()"), "{out}");

        // 4. Generic `<T extends java.lang.Thread>` is NOT a superclass `extends`.
        let generic_bound = r#"package demo;

public class Box<T extends java.lang.Thread> extends java.lang.Object {
    public static java.lang.String ok() {
        return javax.swing.plaf.nimbus.State.class.getName();
    }
}
"#;
        let out = format_ergonomic_source(generic_bound, &BTreeSet::new());
        assert!(
            out.contains("import javax.swing.plaf.nimbus.State;"),
            "{out}"
        );
        assert!(
            out.contains("public class Box<T extends Thread> {"),
            "{out}"
        );
        assert!(out.contains("return State.class.getName();"), "{out}");

        // 5. Contextual keyword `record` as local/field variable + array initializer `new T[] { ... }`
        //    + lambda `(...) -> { ... }` must NOT falsely mark surrounding class as `OpenUnproved`,
        //    while anonymous `new Thread(x > y ? "a" : "b") { ... }` MUST mark its body `OpenUnproved`.
        let mixed = r#"package demo;

public class Mixed extends java.lang.Object {
    public static java.lang.String run(int x, int y) {
        java.lang.Object record = null;
        if (record != null) {
            java.lang.String[] arr = new java.lang.String[] { "x" };
            java.lang.Runnable r = () -> {
                java.lang.System.out.println(arr[0]);
            };
            r.run();
        }
        java.lang.Thread t = new java.lang.Thread(x > y ? "a" : "b") {
            public void run() {
                java.lang.System.out.println(javax.swing.plaf.nimbus.State.class.getName());
            }
        };
        java.lang.Object o = new java.lang.Object() {
            public java.lang.String toString() {
                return java.lang.String.valueOf(1);
            }
        };
        return t.getName() + o.toString();
    }
}
"#;
        let out = format_ergonomic_source(mixed, &BTreeSet::new());
        assert!(out.contains("Object record = null;"), "{out}");
        assert!(
            out.contains("String[] arr = new String[] { \"x\" };"),
            "{out}"
        );
        assert!(out.contains("System.out.println(arr[0]);"), "{out}");
        // Inside anonymous `new Thread(x > y ? "a" : "b") { ... }`: FQCN preserved!
        assert!(
            out.contains(
                "java.lang.System.out.println(javax.swing.plaf.nimbus.State.class.getName());"
            ),
            "{out}"
        );
        assert!(
            !out.contains("import javax.swing.plaf.nimbus.State;"),
            "{out}"
        );
        // Inside anonymous `new Object() { ... }`: `java.lang.Object` is closed, so shortening works!
        assert!(out.contains("return String.valueOf(1);"), "{out}");

        // 6. Cross-package collision must be computed BEFORE scope gating so an `OpenUnproved`
        //    occurrence still blocks importing the conflicting simple name in a closed scope.
        let cross_scope_collision = r#"package demo;

public class Outer extends java.lang.Object {
    public static java.util.Date closed() {
        return new java.util.Date();
    }

    public static class Sub extends java.lang.Thread {
        public static java.sql.Date open() {
            return new java.sql.Date(0L);
        }
    }
}
"#;
        let out = format_ergonomic_source(cross_scope_collision, &BTreeSet::new());
        assert!(!out.contains("import java.util.Date;"), "{out}");
        assert!(!out.contains("import java.sql.Date;"), "{out}");
        assert!(out.contains("java.util.Date closed()"), "{out}");
        assert!(out.contains("java.sql.Date open()"), "{out}");

        // 7. Same-package type shadowed by a bare uppercase field/local identifier stays qualified.
        let same_pkg_field_shadow = r#"package demo;

public class FieldShadow extends java.lang.Object {
    public static demo.Other Helper = new demo.Other();

    public static int probe() {
        return demo.Helper.VAL + demo.FieldShadow.Helper.x;
    }
}
"#;
        let same_pkg = BTreeSet::from([
            "FieldShadow".to_owned(),
            "Helper".to_owned(),
            "Other".to_owned(),
        ]);
        let out = format_ergonomic_source(same_pkg_field_shadow, &same_pkg);
        assert!(
            out.contains("public static Other Helper = new Other();"),
            "{out}"
        );
        assert!(out.contains("demo.Helper.VAL"), "{out}");
        assert!(out.contains("FieldShadow.Helper.x"), "{out}");

        // 8. `interface` without `extends` is closed; `interface` with `extends` is `OpenUnproved`.
        let iface_ext = r#"package demo;

public interface SubIface extends other.pkg.ParentIface {
    default java.lang.String probe() {
        return javax.swing.plaf.nimbus.State.class.getName();
    }
}
"#;
        let out = format_ergonomic_source(iface_ext, &BTreeSet::new());
        assert!(out.contains("import other.pkg.ParentIface;"), "{out}");
        assert!(
            out.contains("public interface SubIface extends ParentIface {"),
            "{out}"
        );
        assert!(
            out.contains("javax.swing.plaf.nimbus.State.class.getName()"),
            "{out}"
        );
        assert!(
            !out.contains("import javax.swing.plaf.nimbus.State;"),
            "{out}"
        );

        // 9. Generic record carrying `implements`: `<T extends Comparable<T>>` and `implements`
        //    stay in outer scope (shortened), while component list `(...)` and body stay FQCN.
        let generic_rec_impl = r#"package demo;

public record R<T extends java.lang.Comparable<T>>(other.pkg.State s) implements other.pkg.HasState {
    public java.lang.String probe() {
        return other.pkg.State.class.getName();
    }
}
"#;
        let out = format_ergonomic_source(generic_rec_impl, &BTreeSet::new());
        assert!(out.contains("import other.pkg.HasState;"), "{out}");
        assert!(!out.contains("import other.pkg.State;"), "{out}");
        assert!(
            out.contains(
                "public record R<T extends Comparable<T>>(other.pkg.State s) implements HasState {"
            ),
            "{out}"
        );
        assert!(out.contains("other.pkg.State.class.getName()"), "{out}");
    }

    #[test]
    fn contextual_keywords_varargs_ellipsis_and_bare_dotted_upper_idents_are_guarded() {
        // B1.1: Anonymous subclass whose package contains contextual keyword `record`.
        let anon_record_pkg = r#"package demo;

public class AnonRecordPkg extends java.lang.Object {
    public static java.lang.String run() {
        org.example.record.RecBase b = new org.example.record.RecBase() {
            public java.lang.String eval() {
                return javax.swing.plaf.nimbus.State.class.getName();
            }
        };
        return b.eval();
    }
}
"#;
        let out = format_ergonomic_source(anon_record_pkg, &BTreeSet::new());
        assert!(
            out.contains("javax.swing.plaf.nimbus.State.class.getName()"),
            "{out}"
        );
        assert!(
            !out.contains("import javax.swing.plaf.nimbus.State;"),
            "{out}"
        );

        // B1.2: Type named with contextual keyword `when` extending `java.lang.Thread`.
        let class_when = r#"package demo;

public class when extends java.lang.Thread {
    public static java.lang.String probe() {
        return javax.swing.plaf.nimbus.State.class.getName();
    }
}
"#;
        let out = format_ergonomic_source(class_when, &BTreeSet::new());
        assert!(out.contains("public class when extends Thread {"), "{out}");
        assert!(
            out.contains("javax.swing.plaf.nimbus.State.class.getName()"),
            "{out}"
        );
        assert!(
            !out.contains("import javax.swing.plaf.nimbus.State;"),
            "{out}"
        );

        // B1.3: Type-use annotation on anonymous `new` whose package contains `record`.
        let anon_annotated = r#"package demo;

public class AnonAnnotated extends java.lang.Object {
    public static java.lang.String run() {
        p.pkg.Base b = new @org.example.record.Ann p.pkg.Base() {
            public java.lang.String eval() {
                return javax.swing.plaf.nimbus.State.class.getName();
            }
        };
        return b.eval();
    }
}
"#;
        let out = format_ergonomic_source(anon_annotated, &BTreeSet::new());
        assert!(
            out.contains("javax.swing.plaf.nimbus.State.class.getName()"),
            "{out}"
        );
        assert!(
            !out.contains("import javax.swing.plaf.nimbus.State;"),
            "{out}"
        );

        // B2: Varargs ellipsis `...` must be one Punct token so `java.lang.Object... Helper`
        //     registers `Helper` in `bare_upper_idents` and never shortens `demo.Helper.length`.
        let varargs_shadow = r#"package demo;

public class VarargsShadow extends java.lang.Object {
    public static int probe(java.lang.Object... Helper) {
        return demo.Helper.length + Helper.length;
    }
}
"#;
        let same_pkg = BTreeSet::from(["VarargsShadow".to_owned(), "Helper".to_owned()]);
        let out = format_ergonomic_source(varargs_shadow, &same_pkg);
        assert!(out.contains("probe(Object... Helper)"), "{out}");
        assert!(out.contains("demo.Helper.length + Helper.length"), "{out}");

        // B3: Bare uppercase identifier followed by `.` (such as `Double.NaN` in an annotation)
        //     must still populate `bare_upper_idents` so `other.pkg.Double` is NOT imported.
        let bare_dotted_upper = r#"package demo;

@demo.Ann(value = Double.NaN)
public class DoubleAnnHost extends java.lang.Object {
    public static other.pkg.Double ref;
}
"#;
        let out = format_ergonomic_source(bare_dotted_upper, &BTreeSet::new());
        assert!(!out.contains("import other.pkg.Double;"), "{out}");
        assert!(out.contains("public static other.pkg.Double ref;"), "{out}");
        assert!(out.contains("@Ann(value = Double.NaN)"), "{out}");
    }

    #[test]
    fn import_planner_refuses_collisions_and_same_package_shadowing() {
        let src = r#"package demo;

public class Collide extends java.lang.Object {
    public static void f(java.util.Date a, java.sql.Date b, java.lang.String s, java.lang.reflect.Modifier m) {
        java.lang.System.out.println(a);
    }
}
"#;
        // Simulate a same-package class named `String` shadowing `java.lang.String`!
        let same_pkg = BTreeSet::from(["Collide".to_owned(), "String".to_owned()]);
        let out = format_ergonomic_source(src, &same_pkg);
        // `Date` collides across `java.util` and `java.sql` -> neither imported!
        assert!(out.contains("java.util.Date a"), "{out}");
        assert!(out.contains("java.sql.Date b"), "{out}");
        assert!(!out.contains("import java.util.Date"), "{out}");
        assert!(!out.contains("import java.sql.Date"), "{out}");
        // `java.lang.String` shadowed by `demo.String` -> stays qualified!
        assert!(out.contains("java.lang.String s"), "{out}");
        // `java.lang.reflect.Modifier` is NOT in `java.lang` -> cleanly imported!
        assert!(out.contains("import java.lang.reflect.Modifier;"), "{out}");
        assert!(out.contains("Modifier m"), "{out}");
        // `java.lang.System` not shadowed -> shortened!
        assert!(out.contains("System.out.println"), "{out}");
    }

    #[test]
    fn generic_extends_object_bound_is_never_stripped() {
        let src = "package demo;\n\npublic class Box<T extends java.lang.Object> extends java.lang.Object {\n}\n";
        let out = format_ergonomic_source(src, &BTreeSet::new());
        assert!(
            out.contains("public class Box<T extends Object> {"),
            "{out}"
        );
    }

    #[test]
    fn borrowed_token_passes_preserve_tight_braces_consecutive_negations_and_no_edit_fast_paths() {
        // Post-removal token after `return;` is `}` directly (no `\n` whitespace) — must keep `}`!
        let tight_return = "package demo;\n\npublic class Tight {\n    void f() { return;}\n}\n";
        let out = format_ergonomic_source(tight_return, &BTreeSet::new());
        assert_eq!(
            out,
            "package demo;\n\npublic class Tight {\n    void f() { }\n}\n"
        );

        // Consecutive null negations and default-package imports.
        let consecutive = "public class C extends java.lang.Object {\n    static boolean f(java.io.File a, java.lang.Object b) {\n        return !(a != null) && !(b == null);\n    }\n}\n";
        let out = format_ergonomic_source(consecutive, &BTreeSet::new());
        assert_eq!(
            out,
            "import java.io.File;\n\npublic class C {\n    static boolean f(File a, Object b) {\n        return a == null && b != null;\n    }\n}\n"
        );

        // Zero-edit fast-return across all four passes.
        let plain = "public class Plain {\n    int x;\n}\n";
        assert_eq!(format_ergonomic_source(plain, &BTreeSet::new()), plain);
    }

    #[test]
    fn format_ergonomic_source_with_none_scope_skips_imports_but_runs_safe_simplifications() {
        let canonical = r#"// jarde: presentation of `demo/Sample` from the class file's own declaration and one recovery run per member.
// jarde: not a compilable project: no imports and no resources are claimed.
package demo;

public class Sample extends java.lang.Object {
    public static void work(java.lang.Object arg0, double d) {
        // @method work(Ljava/lang/Object;D)V
        // @declaration a static method of `demo.Sample`, member flags 0x0009
        // recovered from bytecode; presentation is not claimed to compile
        if (!(arg0 != null)) {
            java.io.PrintStream out = java.lang.System.out;
            out.println(0x1.91eb851eb851fp1d);
            return;
        }
        return;
    }
}
"#;
        let out = format_ergonomic_source_with_import_scope(canonical, None);
        // Scope-independent simplifications ran:
        assert!(!out.contains("// jarde: presentation"), "{out}");
        assert!(!out.contains("// @method"), "{out}");
        assert!(!out.contains("extends java.lang.Object"), "{out}");
        assert!(out.contains("if (arg0 == null)"), "{out}");
        assert!(out.contains("out.println(3.14);"), "{out}");
        assert!(out.contains("return;\n        }"), "{out}");
        assert!(!out.contains("}\n        return;\n    }"), "{out}");
        // Import planning & shortening was skipped completely:
        assert!(!out.contains("import "), "{out}");
        assert!(out.contains("java.lang.Object arg0"), "{out}");
        assert!(out.contains("java.io.PrintStream out"), "{out}");
        assert!(out.contains("java.lang.System.out"), "{out}");
    }

    #[test]
    fn format_ergonomic_method_elides_root_void_return_and_never_emits_imports() {
        let bare = r#"// @method work(Ljava/lang/Object;D)V
// @declaration a static method of `demo.Sample`, member flags 0x0009
// recovered from bytecode; presentation is not claimed to compile
{
    if (!(arg0 == null)) {
        java.io.PrintStream out = java.lang.System.out;
        out.println(0x1.91eb851eb851fp1d);
        return;
    }
    return;
}
"#;
        let out = format_ergonomic_method(bare);
        assert!(out.starts_with("{\n"), "{out}");
        assert!(!out.contains("// @method"), "{out}");
        assert!(!out.contains("// @declaration"), "{out}");
        assert!(!out.contains("// recovered from bytecode"), "{out}");
        assert!(!out.contains("import "), "{out}");
        assert!(
            out.contains("java.io.PrintStream out = java.lang.System.out;"),
            "{out}"
        );
        assert!(out.contains("if (arg0 != null)"), "{out}");
        assert!(out.contains("out.println(3.14);"), "{out}");
        // Early return inside nested `if` preserved, root trailing `return;` elided:
        assert!(out.contains("return;\n    }\n}\n"), "{out}");
        assert!(!out.contains("}\n    return;\n}"), "{out}");

        // Diagnostic/fallback comments in bare method bodies stay verbatim.
        let with_diag = "// @method bad()V\n// recovered from bytecode; presentation is not claimed to compile\n{\n    // @bytecode 0 1 2\n    return;\n}\n";
        let diag_out = format_ergonomic_method(with_diag);
        assert!(diag_out.contains("// @bytecode 0 1 2"), "{diag_out}");
        assert!(!diag_out.contains("return;"), "{diag_out}");

        // Non-void `return expr;` at bare root is never stripped.
        let value_return = "// @method id(I)I\n{\n    return arg0;\n}\n";
        assert_eq!(
            format_ergonomic_method(value_return),
            "{\n    return arg0;\n}\n"
        );
    }
}
