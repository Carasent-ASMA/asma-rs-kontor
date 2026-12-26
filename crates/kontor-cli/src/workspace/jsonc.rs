//! Minimal JSONC parser with byte spans, used by `workspace doctor`.
//!
//! It accepts `//` and `/* */` comments and trailing commas, and remembers the
//! exact byte range of every array element and comma so `--fix` can remove only
//! duplicate folder entries without reformatting anything else.

use serde_json::{Map, Number, Value};

const MAX_DEPTH: usize = 128;

#[derive(Debug, Clone)]
pub(crate) struct Span {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ArraySpans {
    pub elements: Vec<Span>,
    /// Comma tokens in order. Index `i` is the comma after element `i` when it
    /// exists (possibly the trailing comma after the last element).
    pub commas: Vec<Span>,
}

#[derive(Debug, Clone)]
pub(crate) struct Node {
    pub value: Value,
    pub span: Span,
    pub members: Option<Vec<(String, Node)>>,
    pub array: Option<ArraySpans>,
}

impl Node {
    pub(crate) fn member(&self, name: &str) -> Option<&Node> {
        self.members
            .as_ref()?
            .iter()
            .rev()
            .find(|(key, _)| key == name)
            .map(|(_, node)| node)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct JsoncError {
    pub message: String,
    pub offset: usize,
}

impl JsoncError {
    pub(crate) fn line_column(&self, text: &str) -> (usize, usize) {
        let prefix = &text[..self.offset.min(text.len())];
        let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
        let column = prefix
            .rsplit('\n')
            .next()
            .map(|part| part.chars().count() + 1)
            .unwrap_or(1);
        (line, column)
    }
}

pub(crate) fn parse(text: &str) -> Result<Node, JsoncError> {
    let mut parser = Parser {
        bytes: text.as_bytes(),
        pos: 0,
        depth: 0,
    };
    parser.skip_space()?;
    let root = parser.parse_value()?;
    parser.skip_space()?;
    if parser.pos != parser.bytes.len() {
        return Err(parser.error("trailing characters after JSON value"));
    }
    Ok(root)
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

impl Parser<'_> {
    fn error(&self, message: &str) -> JsoncError {
        JsoncError {
            message: message.to_owned(),
            offset: self.pos.min(self.bytes.len()),
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_space(&mut self) -> Result<(), JsoncError> {
        loop {
            while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
                self.pos += 1;
            }
            if self.bytes[self.pos..].starts_with(b"//") {
                self.pos += 2;
                while let Some(byte) = self.peek() {
                    self.pos += 1;
                    if byte == b'\n' {
                        break;
                    }
                }
                continue;
            }
            if self.bytes[self.pos..].starts_with(b"/*") {
                let start = self.pos;
                self.pos += 2;
                match self.bytes[self.pos..]
                    .windows(2)
                    .position(|pair| pair == b"*/")
                {
                    Some(offset) => self.pos += offset + 2,
                    None => {
                        self.pos = self.bytes.len();
                        return Err(JsoncError {
                            message: "unterminated block comment".to_owned(),
                            offset: start,
                        });
                    }
                }
                continue;
            }
            break;
        }
        Ok(())
    }

    fn parse_value(&mut self) -> Result<Node, JsoncError> {
        self.skip_space()?;
        let start = self.pos;
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => {
                let value = self.parse_string()?;
                Ok(Node {
                    value: Value::String(value),
                    span: Span {
                        start,
                        end: self.pos,
                    },
                    members: None,
                    array: None,
                })
            }
            Some(b't') => self.parse_literal("true", Value::Bool(true), start),
            Some(b'f') => self.parse_literal("false", Value::Bool(false), start),
            Some(b'n') => self.parse_literal("null", Value::Null, start),
            Some(b'-' | b'0'..=b'9') => self.parse_number(start),
            Some(_) => Err(self.error("expected a JSON value")),
            None => Err(self.error("unexpected end of input")),
        }
    }

    fn parse_literal(
        &mut self,
        literal: &str,
        value: Value,
        start: usize,
    ) -> Result<Node, JsoncError> {
        if self.bytes[self.pos..].starts_with(literal.as_bytes()) {
            self.pos += literal.len();
            Ok(Node {
                value,
                span: Span {
                    start,
                    end: self.pos,
                },
                members: None,
                array: None,
            })
        } else {
            Err(self.error("invalid JSON literal"))
        }
    }

    fn parse_number(&mut self, start: usize) -> Result<Node, JsoncError> {
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek() {
            Some(b'0') => self.pos += 1,
            Some(b'1'..=b'9') => {
                while matches!(self.peek(), Some(b'0'..=b'9')) {
                    self.pos += 1;
                }
            }
            _ => return Err(self.error("invalid JSON number")),
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.error("invalid JSON number"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !matches!(self.peek(), Some(b'0'..=b'9')) {
                return Err(self.error("invalid JSON number"));
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let raw = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| self.error("invalid JSON number"))?;
        let integer = !raw.contains(['.', 'e', 'E']);
        let value = if integer
            && let Some(number) = raw
                .parse::<i64>()
                .ok()
                .map(|number| Value::Number(number.into()))
                .or_else(|| {
                    raw.parse::<u64>()
                        .ok()
                        .map(|number| Value::Number(number.into()))
                }) {
            number
        } else {
            let number = raw
                .parse::<f64>()
                .ok()
                .and_then(Number::from_f64)
                .unwrap_or_else(|| Number::from_f64(0.0).expect("zero is a finite JSON number"));
            Value::Number(number)
        };
        Ok(Node {
            value,
            span: Span {
                start,
                end: self.pos,
            },
            members: None,
            array: None,
        })
    }

    fn parse_string(&mut self) -> Result<String, JsoncError> {
        if self.peek() != Some(b'"') {
            return Err(self.error("expected a string"));
        }
        self.pos += 1;
        let mut bytes = Vec::new();
        loop {
            let Some(byte) = self.peek() else {
                return Err(self.error("unterminated string"));
            };
            self.pos += 1;
            match byte {
                b'"' => break,
                b'\\' => {
                    let Some(escape) = self.peek() else {
                        return Err(self.error("unterminated string escape"));
                    };
                    self.pos += 1;
                    match escape {
                        b'"' => bytes.push(b'"'),
                        b'\\' => bytes.push(b'\\'),
                        b'/' => bytes.push(b'/'),
                        b'b' => bytes.push(0x08),
                        b'f' => bytes.push(0x0c),
                        b'n' => bytes.push(b'\n'),
                        b'r' => bytes.push(b'\r'),
                        b't' => bytes.push(b'\t'),
                        b'u' => {
                            let code = self.parse_hex4()?;
                            let scalar = if (0xd800..=0xdbff).contains(&code) {
                                if self.peek() != Some(b'\\') {
                                    return Err(self.error("invalid string escape"));
                                }
                                self.pos += 1;
                                if self.peek() != Some(b'u') {
                                    return Err(self.error("invalid string escape"));
                                }
                                self.pos += 1;
                                let low = self.parse_hex4()?;
                                if !(0xdc00..=0xdfff).contains(&low) {
                                    return Err(self.error("invalid string escape"));
                                }
                                0x10000
                                    + ((u32::from(code) - 0xd800) << 10)
                                    + (u32::from(low) - 0xdc00)
                            } else {
                                u32::from(code)
                            };
                            let Some(character) = char::from_u32(scalar) else {
                                return Err(self.error("invalid string escape"));
                            };
                            let mut buffer = [0u8; 4];
                            bytes.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
                        }
                        _ => return Err(self.error("invalid string escape")),
                    }
                }
                0x00..=0x1f => return Err(self.error("control character in string")),
                other => bytes.push(other),
            }
        }
        String::from_utf8(bytes).map_err(|_| self.error("invalid UTF-8 in string"))
    }

    fn parse_hex4(&mut self) -> Result<u16, JsoncError> {
        if self.pos + 4 > self.bytes.len() {
            return Err(self.error("invalid string escape"));
        }
        let mut value: u16 = 0;
        for index in 0..4 {
            let byte = self.bytes[self.pos + index];
            let digit = match byte {
                b'0'..=b'9' => u16::from(byte - b'0'),
                b'a'..=b'f' => u16::from(byte - b'a') + 10,
                b'A'..=b'F' => u16::from(byte - b'A') + 10,
                _ => return Err(self.error("invalid string escape")),
            };
            value = (value << 4) | digit;
        }
        self.pos += 4;
        Ok(value)
    }

    fn parse_object(&mut self) -> Result<Node, JsoncError> {
        if self.depth >= MAX_DEPTH {
            return Err(self.error("JSON nesting is too deep"));
        }
        self.depth += 1;
        let result = self.parse_object_body();
        self.depth -= 1;
        result
    }

    fn parse_object_body(&mut self) -> Result<Node, JsoncError> {
        let start = self.pos;
        self.pos += 1;
        let mut map = Map::new();
        let mut members = Vec::new();
        self.skip_space()?;
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Node {
                value: Value::Object(map),
                span: Span {
                    start,
                    end: self.pos,
                },
                members: Some(members),
                array: None,
            });
        }
        loop {
            self.skip_space()?;
            let key = self.parse_string()?;
            self.skip_space()?;
            if self.peek() != Some(b':') {
                return Err(self.error("expected ':' after object key"));
            }
            self.pos += 1;
            let value = self.parse_value()?;
            map.insert(key.clone(), value.value.clone());
            members.push((key, value));
            self.skip_space()?;
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                    self.skip_space()?;
                    if self.peek() == Some(b'}') {
                        self.pos += 1;
                        break;
                    }
                }
                Some(b'}') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(self.error("expected ',' or '}' in object")),
            }
        }
        Ok(Node {
            value: Value::Object(map),
            span: Span {
                start,
                end: self.pos,
            },
            members: Some(members),
            array: None,
        })
    }

    fn parse_array(&mut self) -> Result<Node, JsoncError> {
        if self.depth >= MAX_DEPTH {
            return Err(self.error("JSON nesting is too deep"));
        }
        self.depth += 1;
        let result = self.parse_array_body();
        self.depth -= 1;
        result
    }

    fn parse_array_body(&mut self) -> Result<Node, JsoncError> {
        let start = self.pos;
        self.pos += 1;
        let mut values = Vec::new();
        let mut spans = ArraySpans::default();
        self.skip_space()?;
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Node {
                value: Value::Array(values),
                span: Span {
                    start,
                    end: self.pos,
                },
                members: None,
                array: Some(spans),
            });
        }
        loop {
            let element = self.parse_value()?;
            spans.elements.push(element.span.clone());
            values.push(element.value);
            self.skip_space()?;
            match self.peek() {
                Some(b',') => {
                    let comma_start = self.pos;
                    self.pos += 1;
                    spans.commas.push(Span {
                        start: comma_start,
                        end: self.pos,
                    });
                    self.skip_space()?;
                    if self.peek() == Some(b']') {
                        self.pos += 1;
                        break;
                    }
                }
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                _ => return Err(self.error("expected ',' or ']' in array")),
            }
        }
        Ok(Node {
            value: Value::Array(values),
            span: Span {
                start,
                end: self.pos,
            },
            members: None,
            array: Some(spans),
        })
    }
}
