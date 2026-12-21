//! Zero-dependency RFC 8259 JSON parser and serializer with ergonomic lookup helpers.

use crate::error::{Error, Result};
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsonValue>),
    Object(BTreeMap<String, JsonValue>),
}

impl JsonValue {
    pub fn parse(input: &str) -> Result<Self> {
        let mut parser = Parser::new(input);
        let val = parser.parse_value()?;
        parser.skip_ws();
        if parser.pos < parser.bytes.len() {
            return Err(Error::JsonParse(format!("Trailing characters at byte {}", parser.pos)));
        }
        Ok(val)
    }

    pub fn object(entries: Vec<(&str, JsonValue)>) -> Self {
        let mut map = BTreeMap::new();
        for (k, v) in entries { map.insert(k.to_string(), v); }
        JsonValue::Object(map)
    }

    pub fn get(&self, key: &str) -> Option<&JsonValue> {
        match self { JsonValue::Object(map) => map.get(key), _ => None }
    }

    pub fn path(&self, keys: &[&str]) -> Option<&JsonValue> {
        let mut cur = self;
        for k in keys { cur = cur.get(k)?; }
        Some(cur)
    }

    pub fn as_str(&self) -> Option<&str> {
        match self { JsonValue::String(s) => Some(s.as_str()), _ => None }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self { JsonValue::Bool(b) => Some(*b), _ => None }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            JsonValue::Number(n) => Some(*n),
            JsonValue::String(s) => s.parse::<f64>().ok(),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            JsonValue::Number(n) if *n >= 0.0 => Some(*n as u64),
            JsonValue::String(s) => s.parse::<u64>().ok(),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[JsonValue]> {
        match self { JsonValue::Array(arr) => Some(arr.as_slice()), _ => None }
    }

    pub fn as_object(&self) -> Option<&BTreeMap<String, JsonValue>> {
        match self { JsonValue::Object(map) => Some(map), _ => None }
    }

    pub fn yt_text(&self) -> Option<String> {
        if let Some(s) = self.as_str() { return Some(s.to_string()); }
        if let Some(s) = self.get("simpleText").and_then(JsonValue::as_str) { return Some(s.to_string()); }
        if let Some(runs) = self.get("runs").and_then(JsonValue::as_array) {
            let mut out = String::new();
            for run in runs {
                if let Some(t) = run.get("text").and_then(JsonValue::as_str) { out.push_str(t); }
            }
            if !out.is_empty() { return Some(out); }
        }
        None
    }

    pub fn to_json_string(&self) -> String {
        let mut out = String::new();
        self.write_to(&mut out);
        out
    }

    fn write_to(&self, out: &mut String) {
        match self {
            JsonValue::Null => out.push_str("null"),
            JsonValue::Bool(true) => out.push_str("true"),
            JsonValue::Bool(false) => out.push_str("false"),
            JsonValue::Number(n) => {
                if n.fract() == 0.0 && *n >= (i64::MIN as f64) && *n <= (i64::MAX as f64) {
                    out.push_str(&(*n as i64).to_string());
                } else { out.push_str(&n.to_string()); }
            }
            JsonValue::String(s) => write_escaped_str(s, out),
            JsonValue::Array(arr) => {
                out.push('[');
                for (i, item) in arr.iter().enumerate() {
                    if i > 0 { out.push(','); }
                    item.write_to(out);
                }
                out.push(']');
            }
            JsonValue::Object(map) => {
                out.push('{');
                for (i, (k, v)) in map.iter().enumerate() {
                    if i > 0 { out.push(','); }
                    write_escaped_str(k, out);
                    out.push(':');
                    v.write_to(out);
                }
                out.push('}');
            }
        }
    }
}

fn write_escaped_str(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

const MAX_JSON_DEPTH: usize = 64;

struct Parser<'a> { src: &'a str, bytes: &'a [u8], pos: usize, depth: usize }

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self { Self { src, bytes: src.as_bytes(), pos: 0, depth: 0 } }
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b' '|b'\t'|b'\r'|b'\n') {
            self.pos += 1;
        }
    }
    fn peek(&self) -> Option<u8> { self.bytes.get(self.pos).copied() }
    fn parse_value(&mut self) -> Result<JsonValue> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => self.parse_string().map(JsonValue::String),
            Some(b't') => self.parse_literal(b"true", JsonValue::Bool(true)),
            Some(b'f') => self.parse_literal(b"false", JsonValue::Bool(false)),
            Some(b'n') => self.parse_literal(b"null", JsonValue::Null),
            Some(b'-') | Some(b'0'..=b'9') => self.parse_number(),
            _ => Err(Error::JsonParse(format!("Unexpected byte at {}", self.pos))),
        }
    }
    fn parse_literal(&mut self, lit: &[u8], val: JsonValue) -> Result<JsonValue> {
        if self.bytes[self.pos..].starts_with(lit) { self.pos += lit.len(); Ok(val) }
        else { Err(Error::JsonParse(format!("Invalid literal at {}", self.pos))) }
    }
    fn parse_number(&mut self) -> Result<JsonValue> {
        let start = self.pos;
        if self.peek() == Some(b'-') { self.pos += 1; }
        while matches!(self.peek(), Some(b'0'..=b'9')) { self.pos += 1; }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            while matches!(self.peek(), Some(b'0'..=b'9')) { self.pos += 1; }
        }
        if matches!(self.peek(), Some(b'e')|Some(b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+')|Some(b'-')) { self.pos += 1; }
            while matches!(self.peek(), Some(b'0'..=b'9')) { self.pos += 1; }
        }
        let num = self.src[start..self.pos].parse::<f64>().map_err(|_| Error::JsonParse("Invalid number".into()))?;
        Ok(JsonValue::Number(num))
    }
    fn parse_string(&mut self) -> Result<String> {
        if self.peek() != Some(b'"') { return Err(Error::JsonParse("Expected quote".into())); }
        self.pos += 1;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' { self.pos += 1; return Ok(out); }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self.bytes.get(self.pos).ok_or_else(|| Error::JsonParse("EOF".into()))?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'), b'\\' => out.push('\\'), b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'), b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'), b'r' => out.push('\r'), b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.bytes.get(self.pos..self.pos + 2) == Some(b"\\u") {
                                let saved_pos = self.pos;
                                self.pos += 2;
                                let low = self.parse_hex4()?;
                                if (0xDC00..=0xDFFF).contains(&low) {
                                    let cp = 0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                    out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                                } else {
                                    // Not a valid low surrogate: replace lone high surrogate and let the next escape parse normally.
                                    self.pos = saved_pos;
                                    out.push('\u{FFFD}');
                                }
                            } else {
                                out.push('\u{FFFD}');
                            }
                        } else if (0xDC00..=0xDFFF).contains(&code) {
                            out.push('\u{FFFD}');
                        } else if let Some(ch) = char::from_u32(code as u32) {
                            out.push(ch);
                        } else {
                            out.push('\u{FFFD}');
                        }
                    }
                    _ => return Err(Error::JsonParse("Invalid escape".into())),
                }
            } else {
                let ch = self.src[self.pos..].chars().next().ok_or_else(|| Error::JsonParse("UTF-8".into()))?;
                out.push(ch);
                self.pos += ch.len_utf8();
            }
        }
        Err(Error::JsonParse("Unterminated string".into()))
    }
    fn parse_hex4(&mut self) -> Result<u16> {
        if self.pos + 4 > self.bytes.len() { return Err(Error::JsonParse("Short hex".into())); }
        let hex = &self.src[self.pos..self.pos + 4];
        self.pos += 4;
        u16::from_str_radix(hex, 16).map_err(|_| Error::JsonParse("Bad hex".into()))
    }
    fn parse_array(&mut self) -> Result<JsonValue> {
        if self.depth >= MAX_JSON_DEPTH {
            return Err(Error::JsonParse("JSON nesting limit exceeded".into()));
        }
        self.depth += 1;
        self.pos += 1;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            let item = match self.parse_value() {
                Ok(v) => v,
                Err(e) => {
                    self.depth -= 1;
                    return Err(e);
                }
            };
            items.push(item);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => {
                    self.depth -= 1;
                    return Err(Error::JsonParse("Expected ',' or ']'".into()));
                }
            }
        }
    }
    fn parse_object(&mut self) -> Result<JsonValue> {
        if self.depth >= MAX_JSON_DEPTH {
            return Err(Error::JsonParse("JSON nesting limit exceeded".into()));
        }
        self.depth += 1;
        self.pos += 1;
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            self.depth -= 1;
            return Ok(JsonValue::Object(map));
        }
        loop {
            self.skip_ws();
            let key = match self.parse_string() {
                Ok(k) => k,
                Err(e) => {
                    self.depth -= 1;
                    return Err(e);
                }
            };
            self.skip_ws();
            if self.peek() != Some(b':') {
                self.depth -= 1;
                return Err(Error::JsonParse("Expected ':'".into()));
            }
            self.pos += 1;
            let val = match self.parse_value() {
                Ok(v) => v,
                Err(e) => {
                    self.depth -= 1;
                    return Err(e);
                }
            };
            map.insert(key, val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    self.depth -= 1;
                    return Ok(JsonValue::Object(map));
                }
                _ => {
                    self.depth -= 1;
                    return Err(Error::JsonParse("Expected ',' or '}'".into()));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn test_roundtrip_and_cyrillic() {
        let raw = r#"{"title":{"runs":[{"text":"Привет, "},{"text":"YouTube TV!"}]},"views":123456}"#;
        let v = JsonValue::parse(raw).unwrap();
        assert_eq!(v.get("title").and_then(JsonValue::yt_text).as_deref(), Some("Привет, YouTube TV!"));
        assert_eq!(JsonValue::parse(&v.to_json_string()).unwrap(), v);
    }
}
