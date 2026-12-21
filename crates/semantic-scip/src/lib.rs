//! Импорт `index.scip` ([Этап 7, раздел 3.6](../../../stage_7_language_adapters_and_roadmap.md)).
//! Читается подмножество protobuf: метаданные, документы, вхождения, символы и отношения.
//! Локальные символы (`local …`) остаются в индексе, но граф их не заводит.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Unspecified,
    Utf8,
    Utf16,
    Utf32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Index {
    pub tool_name: String,
    pub tool_version: String,
    pub project_root: String,
    pub documents: Vec<Doc>,
    pub external_symbols: Vec<Sym>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Doc {
    pub language: String,
    pub relative_path: String,
    pub encoding: Encoding,
    pub occurrences: Vec<Occ>,
    pub symbols: Vec<Sym>,
}

/// Координаты SCIP: строки и столбцы с нуля, конец диапазона не включён.
#[derive(Debug, Clone, PartialEq)]
pub struct Occ {
    pub start_line: u32,
    pub start_col: u32,
    pub end_line: u32,
    pub end_col: u32,
    pub symbol: String,
    pub roles: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sym {
    pub symbol: String,
    pub kind: i32,
    pub display_name: String,
    pub relationships: Vec<Rel>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rel {
    pub symbol: String,
    pub is_implementation: bool,
    pub is_type_definition: bool,
}

#[derive(Debug)]
pub struct ParseError(pub String);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ParseError {}

pub fn is_local_symbol(symbol: &str) -> bool {
    symbol.starts_with("local ")
}

/// Идентичность без версии пакета: `scheme manager name descriptors`.
pub fn symbol_identity(symbol: &str) -> String {
    if is_local_symbol(symbol) {
        return symbol.to_string();
    }
    let mut parts = symbol.split(' ');
    let scheme = parts.next().unwrap_or("");
    let manager = parts.next().unwrap_or("");
    let name = parts.next().unwrap_or("");
    let _version = parts.next();
    let rest: Vec<&str> = parts.collect();
    if rest.is_empty() {
        format!("{scheme} {manager} {name}")
    } else {
        format!("{scheme} {manager} {name} {}", rest.join(" "))
    }
}

/// Столбец SCIP (в единицах кодировки документа) → смещение в байтах UTF-8 той же строки.
pub fn utf8_column(line: &[u8], units: u32, encoding: Encoding) -> u32 {
    match encoding {
        Encoding::Utf8 | Encoding::Unspecified => units.min(line.len() as u32),
        Encoding::Utf32 => {
            let text = String::from_utf8_lossy(line);
            let mut bytes = 0u32;
            for (i, ch) in text.chars().enumerate() {
                if i as u32 >= units {
                    return bytes;
                }
                bytes += ch.len_utf8() as u32;
            }
            bytes
        }
        Encoding::Utf16 => {
            let text = String::from_utf8_lossy(line);
            let mut seen = 0u32;
            let mut bytes = 0u32;
            for ch in text.chars() {
                if seen >= units {
                    return bytes;
                }
                seen += ch.len_utf16() as u32;
                bytes += ch.len_utf8() as u32;
            }
            bytes
        }
    }
}

pub fn parse(bytes: &[u8]) -> Result<Index, ParseError> {
    let mut r = Reader::new(bytes);
    let mut index = Index { tool_name: String::new(), tool_version: String::new(), project_root: String::new(), documents: Vec::new(), external_symbols: Vec::new() };
    while r.left() {
        let (field, wire) = r.tag()?;
        match (field, wire) {
            (1, 2) => {
                let meta = parse_meta(r.msg()?)?;
                index.tool_name = meta.0;
                index.tool_version = meta.1;
                index.project_root = meta.2;
            }
            (2, 2) => index.documents.push(parse_doc(r.msg()?)?),
            (3, 2) => index.external_symbols.push(parse_sym(r.msg()?)?),
            _ => r.skip(wire)?,
        }
    }
    Ok(index)
}

fn parse_meta(bytes: &[u8]) -> Result<(String, String, String), ParseError> {
    let mut r = Reader::new(bytes);
    let mut name = String::new();
    let mut version = String::new();
    let mut root = String::new();
    while r.left() {
        let (field, wire) = r.tag()?;
        match (field, wire) {
            (2, 2) => {
                let tool = parse_tool(r.msg()?)?;
                name = tool.0;
                version = tool.1;
            }
            (3, 2) => root = r.str()?,
            _ => r.skip(wire)?,
        }
    }
    Ok((name, version, root))
}

fn parse_tool(bytes: &[u8]) -> Result<(String, String), ParseError> {
    let mut r = Reader::new(bytes);
    let mut name = String::new();
    let mut version = String::new();
    while r.left() {
        let (field, wire) = r.tag()?;
        match (field, wire) {
            (1, 2) => name = r.str()?,
            (2, 2) => version = r.str()?,
            _ => r.skip(wire)?,
        }
    }
    Ok((name, version))
}

fn parse_doc(bytes: &[u8]) -> Result<Doc, ParseError> {
    let mut r = Reader::new(bytes);
    let mut doc = Doc { language: String::new(), relative_path: String::new(), encoding: Encoding::Unspecified, occurrences: Vec::new(), symbols: Vec::new() };
    while r.left() {
        let (field, wire) = r.tag()?;
        match (field, wire) {
            (1, 2) => doc.relative_path = r.str()?.replace('\\', "/"),
            (2, 2) => {
                if let Some(occ) = parse_occ(r.msg()?)? {
                    doc.occurrences.push(occ);
                }
            }
            (3, 2) => doc.symbols.push(parse_sym(r.msg()?)?),
            (4, 2) => doc.language = r.str()?,
            (6, 0) => {
                doc.encoding = match r.varint()? {
                    1 => Encoding::Utf8,
                    2 => Encoding::Utf16,
                    3 => Encoding::Utf32,
                    _ => Encoding::Unspecified,
                }
            }
            _ => r.skip(wire)?,
        }
    }
    Ok(doc)
}

fn parse_occ(bytes: &[u8]) -> Result<Option<Occ>, ParseError> {
    let mut r = Reader::new(bytes);
    let mut nums = Vec::new();
    let mut symbol = String::new();
    let mut roles = 0i32;
    while r.left() {
        let (field, wire) = r.tag()?;
        match (field, wire) {
            (1, 0) => nums.push(r.varint()? as i32),
            (1, 2) => {
                let packed = r.msg()?;
                let mut inner = Reader::new(packed);
                while inner.left() {
                    nums.push(inner.varint()? as i32);
                }
            }
            (2, 2) => symbol = r.str()?,
            (3, 0) => roles = r.varint()? as i32,
            _ => r.skip(wire)?,
        }
    }
    let (start_line, start_col, end_line, end_col) = match nums.as_slice() {
        [a, b, c] => (*a, *b, *a, *c),
        [a, b, c, d] => (*a, *b, *c, *d),
        _ => return Ok(None),
    };
    if symbol.is_empty() || start_line < 0 || start_col < 0 || end_line < 0 || end_col < 0 {
        return Ok(None);
    }
    Ok(Some(Occ {
        start_line: start_line as u32,
        start_col: start_col as u32,
        end_line: end_line as u32,
        end_col: end_col as u32,
        symbol,
        roles,
    }))
}

fn parse_sym(bytes: &[u8]) -> Result<Sym, ParseError> {
    let mut r = Reader::new(bytes);
    let mut sym = Sym { symbol: String::new(), kind: 0, display_name: String::new(), relationships: Vec::new() };
    while r.left() {
        let (field, wire) = r.tag()?;
        match (field, wire) {
            (1, 2) => sym.symbol = r.str()?,
            (4, 2) => sym.relationships.push(parse_rel(r.msg()?)?),
            (5, 0) => sym.kind = r.varint()? as i32,
            (6, 2) => sym.display_name = r.str()?,
            _ => r.skip(wire)?,
        }
    }
    Ok(sym)
}

fn parse_rel(bytes: &[u8]) -> Result<Rel, ParseError> {
    let mut r = Reader::new(bytes);
    let mut rel = Rel { symbol: String::new(), is_implementation: false, is_type_definition: false };
    while r.left() {
        let (field, wire) = r.tag()?;
        match (field, wire) {
            (1, 2) => rel.symbol = r.str()?,
            (3, 0) => rel.is_implementation = r.varint()? != 0,
            (4, 0) => rel.is_type_definition = r.varint()? != 0,
            _ => r.skip(wire)?,
        }
    }
    Ok(rel)
}

struct Reader<'a> {
    data: &'a [u8],
    i: usize,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, i: 0 }
    }

    fn left(&self) -> bool {
        self.i < self.data.len()
    }

    fn u8(&mut self) -> Result<u8, ParseError> {
        let b = *self.data.get(self.i).ok_or_else(|| ParseError("индекс SCIP обрезан".into()))?;
        self.i += 1;
        Ok(b)
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], ParseError> {
        let end = self.i.checked_add(n).ok_or_else(|| ParseError("слишком длинное поле".into()))?;
        if end > self.data.len() {
            return Err(ParseError("индекс SCIP обрезан".into()));
        }
        let slice = &self.data[self.i..end];
        self.i = end;
        Ok(slice)
    }

    fn varint(&mut self) -> Result<u64, ParseError> {
        let mut n = 0u64;
        let mut shift = 0;
        for _ in 0..10 {
            let b = self.u8()?;
            n |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(n);
            }
            shift += 7;
        }
        Err(ParseError("слишком длинный varint".into()))
    }

    fn tag(&mut self) -> Result<(u32, u32), ParseError> {
        let key = self.varint()?;
        Ok(((key >> 3) as u32, (key & 7) as u32))
    }

    fn msg(&mut self) -> Result<&'a [u8], ParseError> {
        let n = self.varint()? as usize;
        self.take(n)
    }

    fn str(&mut self) -> Result<String, ParseError> {
        let bytes = self.msg()?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }

    fn skip(&mut self, wire: u32) -> Result<(), ParseError> {
        match wire {
            0 => {
                self.varint()?;
            }
            1 => {
                self.take(8)?;
            }
            2 => {
                let n = self.varint()? as usize;
                self.take(n)?;
            }
            5 => {
                self.take(4)?;
            }
            _ => return Err(ParseError(format!("неизвестный тип поля {wire}"))),
        }
        Ok(())
    }
}

/// Сборка небольшого индекса для тестов. Полевые номера совпадают с `scip.proto`.
pub fn encode_index(index: &Index) -> Vec<u8> {
    let mut out = Vec::new();
    let mut meta = Vec::new();
    let mut tool = Vec::new();
    write_str(&mut tool, 1, &index.tool_name);
    write_str(&mut tool, 2, &index.tool_version);
    write_msg(&mut meta, 2, &tool);
    write_str(&mut meta, 3, &index.project_root);
    write_msg(&mut out, 1, &meta);
    for doc in &index.documents {
        let mut body = Vec::new();
        write_str(&mut body, 1, &doc.relative_path);
        for occ in &doc.occurrences {
            let mut o = Vec::new();
            write_packed(&mut o, 1, &[occ.start_line, occ.start_col, occ.end_line, occ.end_col]);
            write_str(&mut o, 2, &occ.symbol);
            if occ.roles != 0 {
                write_var(&mut o, 3, occ.roles as u64);
            }
            write_msg(&mut body, 2, &o);
        }
        for sym in &doc.symbols {
            write_msg(&mut body, 3, &encode_sym(sym));
        }
        if !doc.language.is_empty() {
            write_str(&mut body, 4, &doc.language);
        }
        let enc = match doc.encoding {
            Encoding::Unspecified => 0,
            Encoding::Utf8 => 1,
            Encoding::Utf16 => 2,
            Encoding::Utf32 => 3,
        };
        if enc != 0 {
            write_var(&mut body, 6, enc);
        }
        write_msg(&mut out, 2, &body);
    }
    for sym in &index.external_symbols {
        write_msg(&mut out, 3, &encode_sym(sym));
    }
    out
}

fn encode_sym(sym: &Sym) -> Vec<u8> {
    let mut body = Vec::new();
    write_str(&mut body, 1, &sym.symbol);
    for rel in &sym.relationships {
        let mut r = Vec::new();
        write_str(&mut r, 1, &rel.symbol);
        if rel.is_implementation {
            write_var(&mut r, 3, 1);
        }
        if rel.is_type_definition {
            write_var(&mut r, 4, 1);
        }
        write_msg(&mut body, 4, &r);
    }
    if sym.kind != 0 {
        write_var(&mut body, 5, sym.kind as u64);
    }
    if !sym.display_name.is_empty() {
        write_str(&mut body, 6, &sym.display_name);
    }
    body
}

fn write_varint(out: &mut Vec<u8>, mut n: u64) {
    loop {
        let mut b = (n & 0x7f) as u8;
        n >>= 7;
        if n != 0 {
            b |= 0x80;
        }
        out.push(b);
        if n == 0 {
            break;
        }
    }
}

fn write_var(out: &mut Vec<u8>, field: u32, n: u64) {
    write_varint(out, (u64::from(field) << 3) | 0);
    write_varint(out, n);
}

fn write_msg(out: &mut Vec<u8>, field: u32, body: &[u8]) {
    write_varint(out, (u64::from(field) << 3) | 2);
    write_varint(out, body.len() as u64);
    out.extend_from_slice(body);
}

fn write_str(out: &mut Vec<u8>, field: u32, text: &str) {
    write_msg(out, field, text.as_bytes());
}

fn write_packed(out: &mut Vec<u8>, field: u32, nums: &[u32]) {
    let mut body = Vec::new();
    for n in nums {
        write_varint(&mut body, u64::from(*n));
    }
    write_msg(out, field, &body);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_keeps_roles_and_relationships() {
        let index = Index {
            tool_name: "scip-python".into(),
            tool_version: "0.6.8".into(),
            project_root: "file:///proj".into(),
            documents: vec![Doc {
                language: "python".into(),
                relative_path: "shop/models.py".into(),
                encoding: Encoding::Utf32,
                occurrences: vec![Occ {
                    start_line: 1,
                    start_col: 4,
                    end_line: 1,
                    end_col: 9,
                    symbol: "scip-python python shop 1 shop/models/Order#".into(),
                    roles: 1,
                }],
                symbols: vec![Sym {
                    symbol: "scip-python python shop 1 shop/models/SpecialOrder#".into(),
                    kind: 7,
                    display_name: "SpecialOrder".into(),
                    relationships: vec![Rel {
                        symbol: "scip-python python shop 1 shop/models/Order#".into(),
                        is_implementation: true,
                        is_type_definition: false,
                    }],
                }],
            }],
            external_symbols: vec![Sym {
                symbol: "scip-python python requests 2 requests/post().".into(),
                kind: 17,
                display_name: "post".into(),
                relationships: Vec::new(),
            }],
        };
        let parsed = parse(&encode_index(&index)).unwrap();
        assert_eq!(parsed, index);
        assert_eq!(
            symbol_identity("scip-python python requests 2.31 requests/post()."),
            "scip-python python requests requests/post()."
        );
        assert!(is_local_symbol("local 3"));
    }

    #[test]
    fn utf16_column_skips_cyrillic_as_one_unit() {
        let line = "ёW".as_bytes();
        assert_eq!(utf8_column(line, 1, Encoding::Utf16), 2);
        assert_eq!(utf8_column(line, 1, Encoding::Utf32), 2);
        assert_eq!(utf8_column(line, 2, Encoding::Utf8), 2);
    }
}
