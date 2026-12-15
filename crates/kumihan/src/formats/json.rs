//! A minimal JSON reader for OPDS 2.0 and Readium manifests.

/// Bounded JSON value for catalogue/manifest documents. Depth
/// and node count are capped so hostile documents cannot blow
/// the stack or memory; duplicate keys keep the first value.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub(crate) fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(pairs) => pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    pub(crate) fn as_arr(&self) -> &[Json] {
        match self {
            Json::Arr(items) => items,
            _ => &[],
        }
    }
    /// String, or the `name`/`title` of an object, or the first
    /// string of an array — the shapes Readium metadata uses for
    /// contributors and titles.
    pub(crate) fn as_text(&self) -> Option<String> {
        match self {
            Json::Str(s) if !s.trim().is_empty() => Some(s.clone()),
            Json::Obj(_) => self
                .get("name")
                .or_else(|| self.get("title"))
                .and_then(|v| v.as_text()),
            Json::Arr(items) => items.iter().find_map(|v| v.as_text()),
            _ => None,
        }
    }
    pub(crate) fn as_texts(&self) -> Vec<String> {
        match self {
            Json::Arr(items) => items.iter().filter_map(|v| v.as_text()).collect(),
            _ => self.as_text().into_iter().collect(),
        }
    }
}

pub(crate) fn parse_json(bytes: &[u8]) -> std::result::Result<Json, String> {
    struct Parser<'a> {
        bytes: &'a [u8],
        pos: usize,
        nodes: usize,
    }
    impl Parser<'_> {
        fn ws(&mut self) {
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_whitespace() {
                self.pos += 1;
            }
        }
        fn peek(&self) -> Option<u8> {
            self.bytes.get(self.pos).copied()
        }
        fn value(&mut self, depth: usize) -> std::result::Result<Json, String> {
            if depth > 64 {
                return Err("json nesting too deep".to_string());
            }
            self.nodes += 1;
            if self.nodes > 1_000_000 {
                return Err("json node count".to_string());
            }
            self.ws();
            match self.peek().ok_or("json eof")? {
                b'{' => {
                    self.pos += 1;
                    let mut pairs = Vec::new();
                    self.ws();
                    if self.peek() == Some(b'}') {
                        self.pos += 1;
                        return Ok(Json::Obj(pairs));
                    }
                    loop {
                        self.ws();
                        let key = match self.value(depth + 1)? {
                            Json::Str(s) => s,
                            _ => return Err("json object key".to_string()),
                        };
                        self.ws();
                        if self.peek() != Some(b':') {
                            return Err("json object colon".to_string());
                        }
                        self.pos += 1;
                        let value = self.value(depth + 1)?;
                        if pairs.len() < 10_000 && !pairs.iter().any(|(k, _)| *k == key) {
                            pairs.push((key, value));
                        }
                        self.ws();
                        match self.peek() {
                            Some(b',') => self.pos += 1,
                            Some(b'}') => {
                                self.pos += 1;
                                return Ok(Json::Obj(pairs));
                            }
                            _ => return Err("json object separator".to_string()),
                        }
                    }
                }
                b'[' => {
                    self.pos += 1;
                    let mut items = Vec::new();
                    self.ws();
                    if self.peek() == Some(b']') {
                        self.pos += 1;
                        return Ok(Json::Arr(items));
                    }
                    loop {
                        let value = self.value(depth + 1)?;
                        if items.len() < 100_000 {
                            items.push(value);
                        }
                        self.ws();
                        match self.peek() {
                            Some(b',') => self.pos += 1,
                            Some(b']') => {
                                self.pos += 1;
                                return Ok(Json::Arr(items));
                            }
                            _ => return Err("json array separator".to_string()),
                        }
                    }
                }
                b'"' => Ok(Json::Str(self.string()?)),
                b't' => self.literal("true", Json::Bool(true)),
                b'f' => self.literal("false", Json::Bool(false)),
                b'n' => self.literal("null", Json::Null),
                _ => self.number(),
            }
        }
        fn literal(&mut self, word: &str, value: Json) -> std::result::Result<Json, String> {
            if self.bytes[self.pos..].starts_with(word.as_bytes()) {
                self.pos += word.len();
                Ok(value)
            } else {
                Err("json literal".to_string())
            }
        }
        fn number(&mut self) -> std::result::Result<Json, String> {
            let start = self.pos;
            while self.pos < self.bytes.len()
                && matches!(
                    self.bytes[self.pos],
                    b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
                )
            {
                self.pos += 1;
            }
            if start == self.pos {
                return Err("json value".to_string());
            }
            let text = std::str::from_utf8(&self.bytes[start..self.pos])
                .map_err(|_| "json number".to_string())?;
            text.parse::<f64>()
                .map(Json::Num)
                .map_err(|_| "json number".to_string())
        }
        fn hex4(&mut self) -> std::result::Result<u32, String> {
            let slice = self
                .bytes
                .get(self.pos..self.pos + 4)
                .ok_or("json unicode escape")?;
            let text = std::str::from_utf8(slice).map_err(|_| "json unicode escape")?;
            self.pos += 4;
            u32::from_str_radix(text, 16).map_err(|_| "json unicode escape".to_string())
        }
        fn string(&mut self) -> std::result::Result<String, String> {
            // Opening quote at self.pos.
            self.pos += 1;
            let mut out = String::new();
            loop {
                let b = self.peek().ok_or("json string eof")?;
                self.pos += 1;
                match b {
                    b'"' => return Ok(out),
                    b'\\' => {
                        let esc = self.peek().ok_or("json escape eof")?;
                        self.pos += 1;
                        match esc {
                            b'"' => out.push('"'),
                            b'\\' => out.push('\\'),
                            b'/' => out.push('/'),
                            b'b' => out.push('\u{0008}'),
                            b'f' => out.push('\u{000c}'),
                            b'n' => out.push('\n'),
                            b'r' => out.push('\r'),
                            b't' => out.push('\t'),
                            b'u' => {
                                let first = self.hex4()?;
                                if (0xD800..0xDC00).contains(&first) {
                                    // Surrogate pair, when present.
                                    if self.bytes[self.pos..].starts_with(b"\\u") {
                                        self.pos += 2;
                                        let second = self.hex4()?;
                                        let c = 0x10000
                                            + ((first - 0xD800) << 10)
                                            + second.saturating_sub(0xDC00);
                                        out.push(char::from_u32(c).unwrap_or('\u{fffd}'));
                                    } else {
                                        out.push('\u{fffd}');
                                    }
                                } else {
                                    out.push(char::from_u32(first).unwrap_or('\u{fffd}'));
                                }
                            }
                            _ => return Err("json escape".to_string()),
                        }
                    }
                    _ => {
                        // Copy the full UTF-8 sequence for this byte.
                        let start = self.pos - 1;
                        let extra = if b >= 0xF0 {
                            3
                        } else if b >= 0xE0 {
                            2
                        } else if b >= 0xC0 {
                            1
                        } else {
                            0
                        };
                        let end = (start + 1 + extra).min(self.bytes.len());
                        out.push_str(&String::from_utf8_lossy(&self.bytes[start..end]));
                        self.pos = end;
                    }
                }
                if out.len() > 16 * 1024 * 1024 {
                    return Err("json string too long".to_string());
                }
            }
        }
    }
    let mut parser = Parser {
        bytes,
        pos: 0,
        nodes: 0,
    };
    let value = parser.value(0)?;
    parser.ws();
    if parser.pos != bytes.len() {
        return Err("json trailing data".to_string());
    }
    Ok(value)
}
