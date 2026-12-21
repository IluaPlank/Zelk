//! Нормализация тел (Этап 1, раздел 4.3): `body_hash` (N1) и `fingerprint` (N2) по потоку токенов.

use sha2::{Digest, Sha256};
use std::collections::HashMap;

/// Меньше этого числа токенов `fingerprint` не считается: пустые обработчики совпали бы между собой.
pub const MIN_FINGERPRINT_TOKENS: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    /// Ключевое слово или знак в каноническом виде (`IF_KEYWORD`, `(`).
    Fixed(String),
    Ident(String),
    Str(String),
    Num(String),
    Date(String),
    Bool(String),
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

/// Возвращает (`body_hash`, `fingerprint`). `is_local` решает, заменяется ли имя позиционной меткой.
pub fn body_hashes(tokens: &[Token], is_local: impl Fn(&str) -> bool) -> (String, Option<String>) {
    let mut n1 = Sha256::new();
    let mut n2 = Sha256::new();
    let mut labels: HashMap<&str, usize> = HashMap::new();
    for token in tokens {
        let (a, b): (&str, String) = match token {
            Token::Fixed(t) => (t, t.clone()),
            Token::Ident(t) => {
                let label = if is_local(t) {
                    let next = labels.len() + 1;
                    format!("${}", *labels.entry(t.as_str()).or_insert(next))
                } else {
                    t.clone()
                };
                (t, label)
            }
            Token::Str(t) => (t, "STR".into()),
            Token::Num(t) => (t, "NUM".into()),
            Token::Date(t) => (t, "DATE".into()),
            Token::Bool(t) => (t, "BOOL".into()),
        };
        n1.update(a.as_bytes());
        n1.update([0x1f]);
        n2.update(b.as_bytes());
        n2.update([0x1f]);
    }
    let hex = |d: Sha256| d.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>();
    let fingerprint = (tokens.len() >= MIN_FINGERPRINT_TOKENS).then(|| hex(n2));
    (hex(n1), fingerprint)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(names: &[&str]) -> Vec<Token> {
        let mut out = Vec::new();
        for _ in 0..5 {
            for n in names {
                out.push(Token::Ident(n.to_string()));
                out.push(Token::Fixed("=".into()));
                out.push(Token::Num("1".into()));
            }
        }
        out
    }

    #[test]
    fn renaming_locals_keeps_fingerprint_but_changes_body_hash() {
        let a = body_hashes(&toks(&["а", "б"]), |_| true);
        let b = body_hashes(&toks(&["x", "y"]), |_| true);
        assert_ne!(a.0, b.0);
        assert_eq!(a.1, b.1);
        assert!(a.1.is_some());
    }

    #[test]
    fn short_bodies_have_no_fingerprint() {
        let (_, fp) = body_hashes(&[Token::Fixed("RETURN_KEYWORD".into())], |_| false);
        assert!(fp.is_none());
    }
}
