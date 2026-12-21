//! Скобочный формат 1С: `{1,"строка",{вложенный,список}}`. Строки в кавычках, кавычка внутри удваивается.

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    List(Vec<Value>),
    Str(String),
    Atom(String),
}

impl Value {
    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Value::List(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) | Value::Atom(s) => Some(s),
            Value::List(_) => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Atom(s) => s.trim().parse().ok(),
            _ => None,
        }
    }
}

pub fn parse(text: &str) -> Option<Value> {
    let text = text.trim_start_matches('\u{feff}');
    let mut parser = Parser { chars: text.as_bytes(), text, pos: 0 };
    parser.skip_ws();
    parser.value()
}

struct Parser<'a> {
    chars: &'a [u8],
    text: &'a str,
    pos: usize,
}

impl Parser<'_> {
    fn skip_ws(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_ascii_whitespace() {
            self.pos += 1;
        }
    }

    fn value(&mut self) -> Option<Value> {
        self.skip_ws();
        match *self.chars.get(self.pos)? {
            b'{' => {
                self.pos += 1;
                let mut items = Vec::new();
                loop {
                    self.skip_ws();
                    match *self.chars.get(self.pos)? {
                        b'}' => {
                            self.pos += 1;
                            return Some(Value::List(items));
                        }
                        b',' => {
                            self.pos += 1;
                        }
                        _ => items.push(self.value()?),
                    }
                }
            }
            b'"' => {
                self.pos += 1;
                let mut out = String::new();
                let mut start = self.pos;
                loop {
                    let c = *self.chars.get(self.pos)?;
                    if c == b'"' {
                        out.push_str(&self.text[start..self.pos]);
                        if self.chars.get(self.pos + 1) == Some(&b'"') {
                            out.push('"');
                            self.pos += 2;
                            start = self.pos;
                        } else {
                            self.pos += 1;
                            return Some(Value::Str(out));
                        }
                    } else {
                        self.pos += 1;
                    }
                }
            }
            _ => {
                let start = self.pos;
                while self.pos < self.chars.len() && !matches!(self.chars[self.pos], b',' | b'}' | b'{') {
                    self.pos += 1;
                }
                Some(Value::Atom(self.text[start..self.pos].trim().to_string()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_lists_and_quoted_strings() {
        let v = parse("\u{feff}{2,\n{\"ru\",\"Имя \"\"в кавычках\"\"\"},x-1}").unwrap();
        let items = v.as_list().unwrap();
        assert_eq!(items[0].as_i64(), Some(2));
        let inner = items[1].as_list().unwrap();
        assert_eq!(inner[1].as_str(), Some("Имя \"в кавычках\""));
        assert_eq!(items[2].as_str(), Some("x-1"));
    }
}
