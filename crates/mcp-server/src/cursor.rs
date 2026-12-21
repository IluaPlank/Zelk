//! Непрозрачный курсор страницы: версия графа, инструмент, хеш параметров и ключ сортировки.

use base64::Engine;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Cursor {
    pub v: i64,
    pub t: String,
    pub p: String,
    pub k: Value,
}

pub fn params_hash(args: &Value) -> String {
    let mut copy = args.clone();
    if let Some(obj) = copy.as_object_mut() {
        obj.remove("cursor");
        obj.remove("max_output_bytes");
    }
    hex::encode(Sha256::digest(serde_json::to_vec(&copy).unwrap_or_default()))
}

pub fn seal(secret: &[u8], cursor: &Cursor) -> String {
    let payload = serde_json::to_vec(cursor).unwrap_or_else(|_| b"{}".to_vec());
    let mut mac = HmacSha256::new_from_slice(secret).expect("hmac");
    mac.update(&payload);
    let sig = mac.finalize().into_bytes();
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    format!("{}.{}", b64.encode(payload), b64.encode(sig))
}

pub fn open(secret: &[u8], raw: &str) -> Result<Cursor, &'static str> {
    let (payload_b64, sig_b64) = raw.split_once('.').ok_or("cursor_invalid")?;
    let b64 = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let payload = b64.decode(payload_b64).map_err(|_| "cursor_invalid")?;
    let sig = b64.decode(sig_b64).map_err(|_| "cursor_invalid")?;
    let mut mac = HmacSha256::new_from_slice(secret).map_err(|_| "cursor_invalid")?;
    mac.update(&payload);
    mac.verify_slice(&sig).map_err(|_| "cursor_invalid")?;
    serde_json::from_slice(&payload).map_err(|_| "cursor_invalid")
}

/// Курсор другой версии, другого инструмента или других параметров отклоняется.
pub fn expect(secret: &[u8], raw: &str, version: i64, tool: &str, args: &Value) -> Result<Cursor, &'static str> {
    let cursor = open(secret, raw)?;
    if cursor.v != version {
        return Err("cursor_stale");
    }
    if cursor.t != tool || cursor.p != params_hash(args) {
        return Err("cursor_mismatch");
    }
    Ok(cursor)
}

pub fn make(secret: &[u8], version: i64, tool: &str, args: &Value, key: Value) -> String {
    seal(secret, &Cursor { v: version, t: tool.into(), p: params_hash(args), k: key })
}

pub fn key_i64(key: &Value, field: &str) -> Option<i64> {
    key.get(field).and_then(|v| v.as_i64())
}

pub fn key_str(key: &Value, field: &str) -> Option<String> {
    key.get(field).and_then(|v| v.as_str()).map(str::to_string)
}

pub fn cursor_error(lang: i18n::Lang, code: &str) -> String {
    let id = match code {
        "cursor_stale" => "mcp.cursor.stale",
        "cursor_mismatch" => "mcp.cursor.mismatch",
        _ => "mcp.cursor.invalid",
    };
    i18n::t(lang, id)
}

pub fn symbol_key(tier: i32, hits: i32, rank: f32, id: i64) -> Value {
    json!({ "tier": tier, "hits": hits, "rank": rank, "id": id })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_roundtrip_and_tamper() {
        let secret = b"test-secret-key-32-bytes-long!!";
        let args = json!({"query": "скидка", "detail": "summary"});
        let raw = make(secret, 14, "workspace_symbols", &args, symbol_key(0, 2, 0.5, 9));
        let got = expect(secret, &raw, 14, "workspace_symbols", &args).unwrap();
        assert_eq!(got.k["id"], 9);
        assert_eq!(expect(secret, &raw, 15, "workspace_symbols", &args).unwrap_err(), "cursor_stale");
        assert_eq!(expect(secret, &raw, 14, "symbols", &args).unwrap_err(), "cursor_mismatch");
        let budget = json!({"query": "скидка", "detail": "summary", "max_output_bytes": 1024});
        let larger = json!({"query": "скидка", "detail": "summary", "max_output_bytes": 8192});
        assert!(expect(secret, &raw, 14, "workspace_symbols", &budget).is_ok());
        assert!(expect(secret, &raw, 14, "workspace_symbols", &larger).is_ok());
        let other = json!({"query": "другое", "detail": "summary", "max_output_bytes": 8192});
        assert_eq!(expect(secret, &raw, 14, "workspace_symbols", &other).unwrap_err(), "cursor_mismatch");
        let mut broken = raw.clone();
        broken.push('x');
        assert_eq!(open(secret, &broken).unwrap_err(), "cursor_invalid");
    }
}
