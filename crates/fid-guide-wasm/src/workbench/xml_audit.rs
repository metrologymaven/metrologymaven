//! Hardened zero-DTD, namespace-aware XML 1.0 scanner for `workbench.qif_check`
//! implementing the `IO.QIF.XML.PARSE` security invariants purely in memory (WASM-safe,
//! zero OS/filesystem crates, `#![forbid(unsafe_code)]`, zero panics, `BTreeMap`/`BTreeSet` only).
//!
//! Runs in strict $O(N)$ linear time and refuses fail-closed before resolving anything:
//! - `<!DOCTYPE`, `<!ENTITY`, `<!ELEMENT`, `<!ATTLIST`, `<!NOTATION` (`xml_forbidden_construct`)
//! - Entity references other than `&amp;`, `&lt;`, `&gt;`, `&quot;`, `&apos;`, and valid XML 1.0
//!   numeric char refs (`xml_forbidden_construct` / `malformed`)
//! - Elements in the XInclude namespace `http://www.w3.org/2001/XInclude` (`xml_forbidden_construct`)
//! - Declared encodings other than UTF-8 or invalid UTF-8 bytes (`xml_encoding_unsupported`)
//! - Nesting depth > 64, attributes > 256, bytes > 512 KiB (`limit_exceeded`)
//! - Literal `<` in attribute values, duplicate attributes / xmlns declarations, missing
//!   whitespace between attributes, unbound namespace prefixes, invalid QNames, `--` inside
//!   comments, `]]>` inside character data, mismatched close tags, and unclosed elements
//!   (`malformed` / `truncated_file`).

use std::collections::{BTreeMap, BTreeSet};

pub const XINCLUDE_NS: &str = "http://www.w3.org/2001/XInclude";
pub const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
pub const MAX_DEPTH: usize = 64;
pub const MAX_ATTRS: usize = 256;
pub const MAX_XML_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XmlPos {
    pub byte: u64,
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlAuditError {
    pub code: &'static str,
    pub message: String,
    pub pos: XmlPos,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlAttr {
    pub local: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlStartTag {
    pub local: String,
    pub ns: Option<String>,
    pub attrs: Vec<XmlAttr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XmlToken {
    Start(XmlStartTag),
    End { local: String },
    Text(String),
}

fn is_xml_char(c: u32) -> bool {
    matches!(c, 0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x10000..=0x10FFFF)
}

fn validate_qname(raw: &str, pos: XmlPos) -> Result<(Option<&str>, &str), XmlAuditError> {
    if raw.is_empty() {
        return Err(XmlAuditError {
            code: "malformed",
            message: format!("malformed: empty XML name at {}:{}", pos.line, pos.col),
            pos,
        });
    }
    match raw.split_once(':') {
        Some((p, l)) => {
            if p.is_empty() || l.is_empty() || l.contains(':') {
                return Err(XmlAuditError {
                    code: "malformed",
                    message: format!("malformed: invalid qualified name at {}:{}", pos.line, pos.col),
                    pos,
                });
            }
            Ok((Some(p), l))
        }
        None => Ok((None, raw)),
    }
}

struct Scanner<'a> {
    src: &'a [u8],
    text: &'a str,
    i: usize,
    line: u32,
    col: u32,
}

impl<'a> Scanner<'a> {
    fn new(text: &'a str) -> Self {
        Self { src: text.as_bytes(), text, i: 0, line: 1, col: 1 }
    }

    fn pos(&self) -> XmlPos {
        XmlPos { byte: self.i as u64, line: self.line, col: self.col }
    }

    fn rest(&self) -> &'a [u8] {
        self.src.get(self.i..).unwrap_or(&[])
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.i).copied()
    }

    fn starts_with(&self, pat: &[u8]) -> bool {
        self.rest().starts_with(pat)
    }

    fn advance(&mut self, n: usize) {
        let end = self.i.saturating_add(n).min(self.src.len());
        for &b in self.src.get(self.i..end).unwrap_or(&[]) {
            if b == b'\n' {
                self.line = self.line.saturating_add(1);
                self.col = 1;
            } else {
                self.col = self.col.saturating_add(1);
            }
        }
        self.i = end;
    }

    fn skip_ws(&mut self) -> usize {
        let start = self.i;
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.advance(1);
        }
        self.i - start
    }

    fn read_name(&mut self) -> Result<String, XmlAuditError> {
        let start_pos = self.pos();
        let start = self.i;
        match self.peek() {
            Some(b) if b.is_ascii_alphabetic() || b == b'_' || b == b':' => self.advance(1),
            _ => {
                return Err(XmlAuditError {
                    code: "malformed",
                    message: format!("malformed: expected XML name at {}:{}", start_pos.line, start_pos.col),
                    pos: start_pos,
                });
            }
        }
        while matches!(
            self.peek(),
            Some(b) if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':')
        ) {
            self.advance(1);
        }
        let s = self.text.get(start..self.i).unwrap_or("");
        Ok(s.to_string())
    }

    fn read_until(&mut self, needle: &[u8], start_pos: XmlPos) -> Result<&'a str, XmlAuditError> {
        let r = self.rest();
        if let Some(off) = r.windows(needle.len()).position(|w| w == needle) {
            let body_start = self.i;
            let body_end = body_start + off;
            self.advance(off + needle.len());
            Ok(self.text.get(body_start..body_end).unwrap_or(""))
        } else {
            Err(XmlAuditError {
                code: "truncated_file",
                message: format!("truncated_file: unterminated construct at {}:{}", start_pos.line, start_pos.col),
                pos: self.pos(),
            })
        }
    }

    /// Reads character data (when `stop_at == b'<'`) or an attribute value (when `stop_at` is `'` or `"`),
    /// in strict $O(N)$ linear time over already UTF-8-validated input.
    fn read_decoded_text(&mut self, stop_at: u8) -> Result<String, XmlAuditError> {
        let is_attr = stop_at != b'<';
        let mut out = String::new();
        while let Some(b) = self.peek() {
            if b == stop_at {
                return Ok(out);
            }
            if is_attr && b == b'<' {
                let epos = self.pos();
                return Err(XmlAuditError {
                    code: "malformed",
                    message: format!("malformed: `<` is forbidden in attribute values at {}:{}", epos.line, epos.col),
                    pos: epos,
                });
            }
            if b == b'&' {
                let epos = self.pos();
                self.advance(1);
                let start = self.i;
                while let Some(c) = self.peek() {
                    if c == b';' {
                        break;
                    }
                    if c == b'<' || c == b'&' || (is_attr && c == stop_at) || self.i - start > 32 {
                        return Err(XmlAuditError {
                            code: "malformed",
                            message: format!("malformed: unterminated entity reference at {}:{}", epos.line, epos.col),
                            pos: epos,
                        });
                    }
                    self.advance(1);
                }
                if self.peek() != Some(b';') {
                    return Err(XmlAuditError {
                        code: "truncated_file",
                        message: format!("truncated_file: unterminated entity reference at {}:{}", epos.line, epos.col),
                        pos: epos,
                    });
                }
                let ent = self.text.get(start..self.i).unwrap_or("");
                self.advance(1); // consume ';'
                match ent {
                    "amp" => out.push('&'),
                    "lt" => out.push('<'),
                    "gt" => out.push('>'),
                    "quot" => out.push('"'),
                    "apos" => out.push('\''),
                    num if num.starts_with('#') => {
                        let code_val = if let Some(hex) = num.strip_prefix("#x") {
                            if hex.is_empty() {
                                None
                            } else {
                                u32::from_str_radix(hex, 16).ok()
                            }
                        } else if let Some(dec) = num.strip_prefix('#') {
                            if dec.is_empty() {
                                None
                            } else {
                                dec.parse::<u32>().ok()
                            }
                        } else {
                            None
                        };
                        match code_val.filter(|&cp| is_xml_char(cp)).and_then(char::from_u32) {
                            Some(ch) => out.push(ch),
                            None => {
                                return Err(XmlAuditError {
                                    code: "malformed",
                                    message: format!(
                                        "malformed: invalid XML 1.0 character reference at {}:{}",
                                        epos.line, epos.col
                                    ),
                                    pos: epos,
                                });
                            }
                        }
                    }
                    _ => {
                        return Err(XmlAuditError {
                            code: "xml_forbidden_construct",
                            message: format!("xml_forbidden_construct: entity_reference at {}:{}", epos.line, epos.col),
                            pos: epos,
                        });
                    }
                }
            } else {
                // O(N) chunk scan until next stop byte, `&`, or (in attributes) `<`
                let chunk_start = self.i;
                let rest = self.rest();
                let mut len = 0usize;
                while len < rest.len() {
                    let c = rest[len];
                    if c == stop_at || c == b'&' || (is_attr && c == b'<') {
                        break;
                    }
                    len += 1;
                }
                let slice = self.text.get(chunk_start..chunk_start + len).unwrap_or("");
                if !is_attr && slice.contains("]]>") {
                    let epos = self.pos();
                    return Err(XmlAuditError {
                        code: "malformed",
                        message: format!("malformed: `]]>` forbidden in character data at {}:{}", epos.line, epos.col),
                        pos: epos,
                    });
                }
                for ch in slice.chars() {
                    if !is_xml_char(ch as u32) {
                        let epos = self.pos();
                        return Err(XmlAuditError {
                            code: "malformed",
                            message: format!(
                                "malformed: illegal XML 1.0 control character at {}:{}",
                                epos.line, epos.col
                            ),
                            pos: epos,
                        });
                    }
                }
                out.push_str(slice);
                self.advance(len);
            }
        }
        if is_attr {
            let epos = self.pos();
            return Err(XmlAuditError {
                code: "truncated_file",
                message: format!("truncated_file: unterminated attribute value at {}:{}", epos.line, epos.col),
                pos: epos,
            });
        }
        Ok(out)
    }
}

fn check_xml_decl_encoding(body: &str, pos: XmlPos) -> Result<(), XmlAuditError> {
    if let Some(enc_idx) = body.find("encoding") {
        let after = body.get(enc_idx + "encoding".len()..).unwrap_or("").trim_start();
        if let Some(after_eq) = after.strip_prefix('=') {
            let after_eq = after_eq.trim_start();
            let quote = after_eq.as_bytes().first().copied();
            if matches!(quote, Some(b'"' | b'\'')) {
                let q = quote.unwrap_or(b'"') as char;
                if let Some(rest) = after_eq.get(1..) {
                    if let Some(end) = rest.find(q) {
                        let enc = rest.get(..end).unwrap_or("");
                        if !enc.eq_ignore_ascii_case("UTF-8") {
                            return Err(XmlAuditError {
                                code: "xml_encoding_unsupported",
                                message: format!(
                                    "xml_encoding_unsupported: only UTF-8 is accepted at {}:{}",
                                    pos.line, pos.col
                                ),
                                pos,
                            });
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

/// Scans `data` in $O(N)$ time enforcing `IO.QIF.XML.PARSE` security and XML 1.0 invariants.
pub fn scan_xml(data: &[u8]) -> Result<Vec<XmlToken>, XmlAuditError> {
    if data.len() > MAX_XML_BYTES {
        return Err(XmlAuditError {
            code: "limit_exceeded",
            message: format!("limit_exceeded: document exceeds {MAX_XML_BYTES} bytes"),
            pos: XmlPos { byte: 0, line: 1, col: 1 },
        });
    }
    // Reject UTF-16 BOM or invalid UTF-8 up front in a single O(N) pass.
    if data.starts_with(&[0xFE, 0xFF]) || data.starts_with(&[0xFF, 0xFE]) {
        return Err(XmlAuditError {
            code: "xml_encoding_unsupported",
            message: "xml_encoding_unsupported: UTF-16 is not supported in browser WASM audit (use UTF-8)".to_string(),
            pos: XmlPos { byte: 0, line: 1, col: 1 },
        });
    }
    let slice = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(data);
    let text = std::str::from_utf8(slice).map_err(|e| {
        let valid_prefix = slice.get(..e.valid_up_to()).unwrap_or(&[]);
        let mut line = 1u32;
        let mut col = 1u32;
        for &b in valid_prefix {
            if b == b'\n' {
                line = line.saturating_add(1);
                col = 1;
            } else {
                col = col.saturating_add(1);
            }
        }
        XmlAuditError {
            code: "xml_encoding_unsupported",
            message: format!("xml_encoding_unsupported: invalid UTF-8 at {line}:{col}"),
            pos: XmlPos { byte: e.valid_up_to() as u64, line, col },
        }
    })?;

    let mut sc = Scanner::new(text);
    let mut tokens: Vec<XmlToken> = Vec::new();
    let mut elem_stack: Vec<(String, String)> = Vec::new();
    let mut ns_stack: Vec<BTreeMap<Option<String>, String>> = vec![BTreeMap::new()];
    let mut seen_root = false;

    while sc.peek().is_some() {
        if sc.peek() != Some(b'<') {
            let tpos = sc.pos();
            let chunk = sc.read_decoded_text(b'<')?;
            if elem_stack.is_empty() {
                if !chunk.trim().is_empty() {
                    return Err(XmlAuditError {
                        code: "malformed",
                        message: format!(
                            "malformed: character data outside root element at {}:{}",
                            tpos.line, tpos.col
                        ),
                        pos: tpos,
                    });
                }
            } else if !chunk.is_empty() {
                tokens.push(XmlToken::Text(chunk));
            }
            continue;
        }

        let start_pos = sc.pos();
        if sc.starts_with(b"<!--") {
            sc.advance(4);
            let body = sc.read_until(b"-->", start_pos)?;
            if body.contains("--") || body.ends_with('-') {
                return Err(XmlAuditError {
                    code: "malformed",
                    message: format!(
                        "malformed: `--` is forbidden inside XML comments at {}:{}",
                        start_pos.line, start_pos.col
                    ),
                    pos: start_pos,
                });
            }
        } else if sc.starts_with(b"<![CDATA[") {
            if elem_stack.is_empty() {
                return Err(XmlAuditError {
                    code: "malformed",
                    message: format!("malformed: CDATA outside root at {}:{}", start_pos.line, start_pos.col),
                    pos: start_pos,
                });
            }
            sc.advance(9);
            let body = sc.read_until(b"]]>", start_pos)?;
            tokens.push(XmlToken::Text(body.to_string()));
        } else if sc.starts_with(b"<!DOCTYPE") {
            return Err(XmlAuditError {
                code: "xml_forbidden_construct",
                message: format!("xml_forbidden_construct: doctype at {}:{}", start_pos.line, start_pos.col),
                pos: start_pos,
            });
        } else if sc.starts_with(b"<!ENTITY") {
            return Err(XmlAuditError {
                code: "xml_forbidden_construct",
                message: format!("xml_forbidden_construct: entity_declaration at {}:{}", start_pos.line, start_pos.col),
                pos: start_pos,
            });
        } else if sc.starts_with(b"<!ELEMENT") || sc.starts_with(b"<!ATTLIST") || sc.starts_with(b"<!NOTATION") {
            return Err(XmlAuditError {
                code: "xml_forbidden_construct",
                message: format!("xml_forbidden_construct: markup_declaration at {}:{}", start_pos.line, start_pos.col),
                pos: start_pos,
            });
        } else if sc.starts_with(b"<?") {
            sc.advance(2);
            let body = sc.read_until(b"?>", start_pos)?;
            if body.starts_with("xml")
                && body.as_bytes().get(3).is_some_and(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
            {
                if start_pos.byte != 0 {
                    return Err(XmlAuditError {
                        code: "malformed",
                        message: format!(
                            "malformed: XML declaration must appear at start of document at {}:{}",
                            start_pos.line, start_pos.col
                        ),
                        pos: start_pos,
                    });
                }
                check_xml_decl_encoding(body, start_pos)?;
            }
        } else if sc.starts_with(b"</") {
            sc.advance(2);
            let close_raw = sc.read_name()?;
            let _ = validate_qname(&close_raw, start_pos)?;
            sc.skip_ws();
            if sc.peek() != Some(b'>') {
                return Err(XmlAuditError {
                    code: "malformed",
                    message: format!("malformed: expected `>` in close tag at {}:{}", start_pos.line, start_pos.col),
                    pos: sc.pos(),
                });
            }
            sc.advance(1);
            let Some((open_raw, open_local)) = elem_stack.pop() else {
                return Err(XmlAuditError {
                    code: "malformed",
                    message: format!("malformed: unexpected close tag at {}:{}", start_pos.line, start_pos.col),
                    pos: start_pos,
                });
            };
            if open_raw != close_raw {
                return Err(XmlAuditError {
                    code: "malformed",
                    message: format!("malformed: mismatched close tag at {}:{}", start_pos.line, start_pos.col),
                    pos: start_pos,
                });
            }
            ns_stack.pop();
            tokens.push(XmlToken::End { local: open_local });
        } else {
            // Start tag
            if seen_root && elem_stack.is_empty() {
                return Err(XmlAuditError {
                    code: "malformed",
                    message: format!("malformed: multiple root elements at {}:{}", start_pos.line, start_pos.col),
                    pos: start_pos,
                });
            }
            if elem_stack.len() >= MAX_DEPTH {
                return Err(XmlAuditError {
                    code: "limit_exceeded",
                    message: format!(
                        "limit_exceeded: depth {MAX_DEPTH} reached at {}:{}",
                        start_pos.line, start_pos.col
                    ),
                    pos: start_pos,
                });
            }
            sc.advance(1); // '<'
            let raw_name = sc.read_name()?;
            let _ = validate_qname(&raw_name, start_pos)?;
            let mut scope = ns_stack.last().cloned().unwrap_or_default();
            let mut seen_xmlns: BTreeSet<Option<String>> = BTreeSet::new();
            let mut raw_attrs: Vec<(String, String, XmlPos)> = Vec::new();
            let mut attr_total = 0usize;
            let mut empty = false;

            loop {
                let ws_len = sc.skip_ws();
                match sc.peek() {
                    None => {
                        return Err(XmlAuditError {
                            code: "truncated_file",
                            message: format!(
                                "truncated_file: input ends inside start tag at {}:{}",
                                sc.pos().line,
                                sc.pos().col
                            ),
                            pos: sc.pos(),
                        });
                    }
                    Some(b'>') => {
                        sc.advance(1);
                        break;
                    }
                    Some(b'/') => {
                        sc.advance(1);
                        if sc.peek() != Some(b'>') {
                            return Err(XmlAuditError {
                                code: "malformed",
                                message: format!("malformed: expected `/>` at {}:{}", sc.pos().line, sc.pos().col),
                                pos: sc.pos(),
                            });
                        }
                        sc.advance(1);
                        empty = true;
                        break;
                    }
                    Some(_) => {
                        if ws_len == 0 {
                            let ap = sc.pos();
                            return Err(XmlAuditError {
                                code: "malformed",
                                message: format!(
                                    "malformed: whitespace required before attribute at {}:{}",
                                    ap.line, ap.col
                                ),
                                pos: ap,
                            });
                        }
                        attr_total += 1;
                        if attr_total > MAX_ATTRS {
                            return Err(XmlAuditError {
                                code: "limit_exceeded",
                                message: format!(
                                    "limit_exceeded: attributes {MAX_ATTRS} exceeded at {}:{}",
                                    sc.pos().line,
                                    sc.pos().col
                                ),
                                pos: sc.pos(),
                            });
                        }
                        let apos = sc.pos();
                        let aname = sc.read_name()?;
                        let _ = validate_qname(&aname, apos)?;
                        sc.skip_ws();
                        if sc.peek() != Some(b'=') {
                            return Err(XmlAuditError {
                                code: "malformed",
                                message: format!(
                                    "malformed: expected `=` after attribute at {}:{}",
                                    sc.pos().line,
                                    sc.pos().col
                                ),
                                pos: sc.pos(),
                            });
                        }
                        sc.advance(1);
                        sc.skip_ws();
                        let quote = match sc.peek() {
                            Some(q @ (b'"' | b'\'')) => {
                                sc.advance(1);
                                q
                            }
                            _ => {
                                return Err(XmlAuditError {
                                    code: "malformed",
                                    message: format!(
                                        "malformed: expected quoted attribute value at {}:{}",
                                        sc.pos().line,
                                        sc.pos().col
                                    ),
                                    pos: sc.pos(),
                                });
                            }
                        };
                        let aval = sc.read_decoded_text(quote)?;
                        sc.advance(1); // closing quote

                        if aname == "xmlns" {
                            if !seen_xmlns.insert(None) {
                                return Err(XmlAuditError {
                                    code: "malformed",
                                    message: format!(
                                        "malformed: duplicate default xmlns declaration at {}:{}",
                                        apos.line, apos.col
                                    ),
                                    pos: apos,
                                });
                            }
                            scope.insert(None, aval);
                        } else if let Some(pfx) = aname.strip_prefix("xmlns:") {
                            if !seen_xmlns.insert(Some(pfx.to_string())) {
                                return Err(XmlAuditError {
                                    code: "malformed",
                                    message: format!(
                                        "malformed: duplicate xmlns prefix declaration at {}:{}",
                                        apos.line, apos.col
                                    ),
                                    pos: apos,
                                });
                            }
                            scope.insert(Some(pfx.to_string()), aval);
                        } else {
                            raw_attrs.push((aname, aval, apos));
                        }
                    }
                }
            }

            // Resolve and check duplicate expanded attribute names + bound prefixes
            let mut seen_attr_keys: BTreeSet<(Option<String>, String)> = BTreeSet::new();
            let mut attrs: Vec<XmlAttr> = Vec::with_capacity(raw_attrs.len());
            for (aname, aval, apos) in raw_attrs {
                let (apfx, alocal) = validate_qname(&aname, apos)?;
                let ans = match apfx {
                    Some("xml") => Some(XML_NS.to_string()),
                    Some(p) => match scope.get(&Some(p.to_string())) {
                        Some(uri) => Some(uri.clone()),
                        None => {
                            return Err(XmlAuditError {
                                code: "malformed",
                                message: format!(
                                    "malformed: unbound attribute namespace prefix at {}:{}",
                                    apos.line, apos.col
                                ),
                                pos: apos,
                            });
                        }
                    },
                    None => None,
                };
                if !seen_attr_keys.insert((ans, alocal.to_string())) {
                    return Err(XmlAuditError {
                        code: "malformed",
                        message: format!("malformed: duplicate attribute at {}:{}", apos.line, apos.col),
                        pos: apos,
                    });
                }
                attrs.push(XmlAttr { local: alocal.to_string(), value: aval });
            }

            let (prefix, local) = validate_qname(&raw_name, start_pos)?;
            let resolved_ns = match prefix {
                Some("xml") => Some(XML_NS.to_string()),
                Some(p) => match scope.get(&Some(p.to_string())) {
                    Some(uri) => Some(uri.clone()),
                    None => {
                        return Err(XmlAuditError {
                            code: "malformed",
                            message: format!(
                                "malformed: unbound element namespace prefix at {}:{}",
                                start_pos.line, start_pos.col
                            ),
                            pos: start_pos,
                        });
                    }
                },
                None => scope.get(&None).cloned(),
            };
            if resolved_ns.as_deref() == Some(XINCLUDE_NS) {
                return Err(XmlAuditError {
                    code: "xml_forbidden_construct",
                    message: format!("xml_forbidden_construct: xinclude at {}:{}", start_pos.line, start_pos.col),
                    pos: start_pos,
                });
            }
            seen_root = true;
            let local_str = local.to_string();
            tokens.push(XmlToken::Start(XmlStartTag { local: local_str.clone(), ns: resolved_ns, attrs }));
            if empty {
                tokens.push(XmlToken::End { local: local_str });
            } else {
                elem_stack.push((raw_name, local_str));
                ns_stack.push(scope);
            }
        }
    }

    if !seen_root || !elem_stack.is_empty() {
        let p = sc.pos();
        return Err(XmlAuditError {
            code: "truncated_file",
            message: format!("truncated_file: input ends before root element closes at {}:{}", p.line, p.col),
            pos: p,
        });
    }
    Ok(tokens)
}
