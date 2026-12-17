//! Bounded static extraction of the literal `export const meta` object.
use serde_json::{Map, Number, Value};

const MAX_DEPTH: usize = 64;

pub(crate) fn extract_meta(source: &str) -> Option<Value> {
    let mut parser = Parser::new(source);
    parser.keyword("export")?;
    parser.keyword("const")?;
    parser.keyword("meta")?;
    parser.character('=')?;
    let value = parser.value(0)?;
    value.is_object().then_some(value)
}

struct Parser<'a> {
    source: &'a str,
    position: usize,
}

impl<'a> Parser<'a> {
    const fn new(source: &'a str) -> Self {
        Self {
            source,
            position: 0,
        }
    }

    fn remaining(&self) -> &'a str {
        self.source.get(self.position..).unwrap_or("")
    }

    fn peek(&self) -> Option<char> {
        self.remaining().chars().next()
    }

    fn advance(&mut self, expected: char) -> bool {
        if self.peek() == Some(expected) {
            self.position += expected.len_utf8();
            true
        } else {
            false
        }
    }

    fn skip_trivia(&mut self) -> Option<()> {
        loop {
            while let Some(ch) = self.peek().filter(|ch| ch.is_whitespace()) {
                self.position += ch.len_utf8();
            }
            if self.remaining().starts_with("//") {
                while let Some(ch) = self.peek() {
                    self.position += ch.len_utf8();
                    if ch == '\n' {
                        break;
                    }
                }
            } else if self.remaining().starts_with("/*") {
                let end = self.remaining().find("*/")?;
                self.position += end + 2;
            } else {
                return Some(());
            }
        }
    }

    fn keyword(&mut self, word: &str) -> Option<()> {
        self.skip_trivia()?;
        let remaining = self.remaining();
        let rest = remaining.strip_prefix(word)?;
        if rest
            .chars()
            .next()
            .is_some_and(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '$'))
        {
            return None;
        }
        self.position += word.len();
        Some(())
    }

    fn character(&mut self, expected: char) -> Option<()> {
        self.skip_trivia()?;
        self.advance(expected).then_some(())
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.skip_trivia()?;
        match self.peek()? {
            '{' => self.object(depth + 1),
            '[' => self.array(depth + 1),
            '\'' | '"' | '`' => self.string().map(Value::String),
            't' => {
                self.keyword("true")?;
                Some(Value::Bool(true))
            }
            'f' => {
                self.keyword("false")?;
                Some(Value::Bool(false))
            }
            'n' => {
                self.keyword("null")?;
                Some(Value::Null)
            }
            '-' | '0'..='9' => self.number(),
            _ => None,
        }
    }

    fn object(&mut self, depth: usize) -> Option<Value> {
        if !self.advance('{') {
            return None;
        }
        let mut object = Map::new();
        loop {
            self.skip_trivia()?;
            if self.advance('}') {
                return Some(Value::Object(object));
            }
            let key = match self.peek()? {
                '\'' | '"' | '`' => self.string()?,
                _ => self.identifier()?,
            };
            self.character(':')?;
            let value = self.value(depth + 1)?;
            object.insert(key, value);
            self.skip_trivia()?;
            if self.advance(',') {
                continue;
            }
            if self.advance('}') {
                return Some(Value::Object(object));
            }
            return None;
        }
    }

    fn array(&mut self, depth: usize) -> Option<Value> {
        if !self.advance('[') {
            return None;
        }
        let mut values = Vec::new();
        loop {
            self.skip_trivia()?;
            if self.advance(']') {
                return Some(Value::Array(values));
            }
            values.push(self.value(depth + 1)?);
            self.skip_trivia()?;
            if self.advance(',') {
                continue;
            }
            if self.advance(']') {
                return Some(Value::Array(values));
            }
            return None;
        }
    }

    fn identifier(&mut self) -> Option<String> {
        self.skip_trivia()?;
        let start = self.position;
        while let Some(ch) = self.peek() {
            if ch.is_alphanumeric() || matches!(ch, '_' | '$' | '-') {
                self.position += ch.len_utf8();
            } else {
                break;
            }
        }
        (self.position > start).then(|| self.source[start..self.position].to_owned())
    }

    fn number(&mut self) -> Option<Value> {
        let start = self.position;
        while let Some(ch) = self.peek() {
            if ch.is_ascii_digit() || matches!(ch, '+' | '-' | '.' | 'e' | 'E') {
                self.position += 1;
            } else {
                break;
            }
        }
        let parsed = self.source.get(start..self.position)?.parse::<f64>().ok()?;
        Number::from_f64(parsed).map(Value::Number)
    }

    fn string(&mut self) -> Option<String> {
        let quote = self.peek()?;
        if !matches!(quote, '\'' | '"' | '`') {
            return None;
        }
        self.position += quote.len_utf8();
        let mut value = String::new();
        loop {
            let ch = self.peek()?;
            self.position += ch.len_utf8();
            if ch == quote {
                return Some(value);
            }
            if ch == '\\' {
                value.push(self.escape()?);
                continue;
            }
            if ch == '$' && quote == '`' && self.remaining().starts_with('{') {
                return None;
            }
            if ch == '\n' && quote != '`' {
                return None;
            }
            value.push(ch);
        }
    }

    fn escape(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.position += ch.len_utf8();
        match ch {
            'n' | '\n' => Some('\n'),
            'r' => Some('\r'),
            't' => Some('\t'),
            'b' => Some('\u{0008}'),
            'f' => Some('\u{000c}'),
            'v' => Some('\u{000b}'),
            '0' => Some('\0'),
            'x' => self.hex_char(2),
            'u' if self.peek() == Some('{') => self.braced_unicode(),
            'u' => self.hex_char(4),
            '\\' | '\'' | '"' | '`' => Some(ch),
            _ => None,
        }
    }

    fn hex_char(&mut self, digits: usize) -> Option<char> {
        let slice = self.source.get(self.position..self.position + digits)?;
        let code = u32::from_str_radix(slice, 16).ok()?;
        self.position += digits;
        char::from_u32(code)
    }

    fn braced_unicode(&mut self) -> Option<char> {
        if !self.advance('{') {
            return None;
        }
        let start = self.position;
        while self.peek()? != '}' {
            let ch = self.peek()?;
            if !ch.is_ascii_hexdigit() || self.position - start > 6 {
                return None;
            }
            self.position += ch.len_utf8();
        }
        let slice = self.source.get(start..self.position)?;
        let code = u32::from_str_radix(slice, 16).ok()?;
        self.position += 1;
        char::from_u32(code)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)] // Literal extraction fixtures only.
mod tests {
    use super::extract_meta;
    use serde_json::json;

    #[test]
    fn extracts_multiline_literal_with_comments_and_trailing_commas() {
        let source = r#"
            // header
            export /* gap */ const meta = {
              name: 'audit',
              description: "Review\npaths",
              sandbox: 'workspace-write',
              tags: ['security',],
              argsSchema: { type: ['object','null'], properties: { target: { type: 'string' } }, },
            } as const;
            throw Error('not evaluated');
        "#;
        let value = extract_meta(source).unwrap();
        assert_eq!(value["name"], "audit");
        assert_eq!(value["description"], "Review\npaths");
        assert_eq!(
            value["argsSchema"]["properties"]["target"]["type"],
            "string"
        );
        assert_eq!(value["tags"], json!(["security"]));
    }

    #[test]
    fn rejects_expressions_and_interpolation() {
        assert!(extract_meta("export const meta = {name: variable};").is_none());
        assert!(extract_meta("export const meta = {name: `a${b}`};").is_none());
        assert!(extract_meta("return 1;").is_none());
    }
}
