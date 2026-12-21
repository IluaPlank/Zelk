//! `outputSchema` инструментов. Успешный `structuredContent` обязан ей соответствовать.

use serde_json::{Value, json};

fn unresolved_sample() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["name", "file", "line"],
        "properties": {
            "name": { "type": "string" },
            "file": { "type": "string" },
            "line": { "type": "integer" }
        }
    })
}

fn claim_item() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["path", "symbol_fqn", "holder", "note"],
        "properties": {
            "path": { "type": "string" },
            "symbol_fqn": { "type": ["string", "null"] },
            "holder": { "type": "string" },
            "note": { "type": "string" }
        }
    })
}

fn ty_str() -> Value {
    json!({ "type": "string" })
}
fn ty_bool() -> Value {
    json!({ "type": "boolean" })
}
fn nullable(t: &str) -> Value {
    json!({ "type": [t, "null"] })
}

fn envelope(extra: serde_json::Map<String, Value>, required_extra: &[&str], with_cursor: bool) -> Value {
    let mut props = serde_json::Map::new();
    props.insert("schema_version".into(), json!({ "type": "integer", "const": 1 }));
    props.insert("graph_version".into(), nullable("integer"));
    props.insert("truncated".into(), ty_bool());
    props.insert("truncation_reason".into(), nullable("string"));
    props.insert("semantic_partial".into(), ty_bool());
    props.insert("partial_cu".into(), json!({ "type": "array", "items": { "type": "string" } }));
    props.insert("empty_reason".into(), nullable("string"));
    props.insert("omitted".into(), nullable("integer"));
    props.insert("continue_with".into(), json!({ "type": ["object", "null"] }));
    if with_cursor {
        props.insert("next_cursor".into(), nullable("string"));
    }
    let mut required = vec![
        "schema_version",
        "graph_version",
        "truncated",
        "truncation_reason",
        "semantic_partial",
        "partial_cu",
    ];
    if with_cursor {
        required.push("next_cursor");
    }
    for name in required_extra {
        required.push(name);
    }
    for (k, v) in extra {
        props.insert(k, v);
    }
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": props,
        "required": required
    })
}

fn edge_item() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["file", "fqn", "symbol_id", "core_kind", "edge_kind", "confidence", "resolution_kind", "rule_code", "line", "start_line", "end_line", "snippet", "call_file", "candidates", "freshness", "symbol_binding"],
        "properties": {
            "file": { "type": "string" },
            "call_file": { "type": "string" },
            "fqn": { "type": "string" },
            "symbol_id": { "type": "integer" },
            "core_kind": { "type": "string" },
            "edge_kind": { "type": "string" },
            "confidence": { "type": "number" },
            "resolution_kind": { "type": "string" },
            "rule_code": { "type": "string" },
            "line": { "type": "integer" },
            "start_line": { "type": "integer" },
            "end_line": { "type": "integer" },
            "snippet": { "type": ["string", "null"] },
            "candidates": { "type": "array", "items": { "type": "string" } },
            "evidence": { "type": ["object", "null"] },
            "freshness": { "type": "string", "enum": ["match", "stale"] },
            "symbol_binding": { "type": "string", "enum": ["confirmed", "unconfirmed", "none"] }
        }
    })
}

pub fn output(name: &str) -> Value {
    match name {
        "status" => envelope(
            props(&[
                ("status", json!({ "type": "string", "enum": ["ready", "indexing", "empty"] })),
                ("version_number", nullable("integer")),
                ("display_name", ty_str()),
                ("slug", ty_str()),
                ("primary_stack", ty_str()),
                ("stacks", json!({ "type": "array", "items": { "type": "string" } })),
                ("commit_hash", nullable("string")),
                ("dirty", nullable("boolean")),
                ("files", nullable("integer")),
                ("symbols", nullable("integer")),
                ("edges", nullable("integer")),
                ("unresolved", nullable("integer")),
                ("indexing", ty_bool()),
                ("layer_kind", nullable("string")),
                ("overlay_base_version", nullable("integer")),
                ("overlay_base_commit", nullable("string")),
                ("own_groups", nullable("integer")),
                ("base_groups", nullable("integer")),
                ("workspace_kind", ty_str()),
                ("root_path", ty_str()),
                ("calls_profile", ty_str()),
                ("unresolved_samples", json!({ "type": "array", "items": unresolved_sample() })),
                ("languages", json!({
                    "type": "array",
                    "items": {
                        "type": "object",
                        "additionalProperties": false,
                        "required": ["language", "semantic_status"],
                        "properties": {
                            "language": { "type": "string" },
                            "semantic_status": { "type": "string" }
                        }
                    }
                })),
                ("units", json!({ "type": "array", "items": unit() })),
            ]),
            &[
                "status", "version_number", "display_name", "slug", "primary_stack", "stacks", "commit_hash", "dirty",
                "files", "symbols", "edges", "unresolved", "indexing", "layer_kind", "overlay_base_version",
                "overlay_base_commit", "own_groups", "base_groups", "workspace_kind", "root_path", "calls_profile",
                "unresolved_samples", "languages", "units",
            ],
            false,
        ),
        "workspace_symbols" => envelope(
            props(&[
                ("items", json!({ "type": "array", "items": symbol_item() })),
                ("groups", json!({ "type": "array", "items": search_group() })),
            ]),
            &["items"],
            true,
        ),
        "symbols" => envelope(
            props(&[("items", json!({ "type": "array", "items": symbol_item() }))]),
            &["items"],
            true,
        ),
        "brief" => envelope(
            props(&[
                ("target", nullable("string")),
                ("ambiguous", ty_bool()),
                ("calls", ty_str()),
                ("semantic_status", ty_str()),
                ("sections", json!({ "type": "array", "items": { "type": "string" } })),
                ("sdk_note", nullable("string")),
                ("candidates", json!({ "type": "array", "items": symbol_item() })),
                ("dossier", json!({ "type": "array", "items": dossier_item() })),
                ("materialized", json!({ "type": ["object", "null"] })),
                ("callers", json!({ "type": "array", "items": edge_item() })),
                ("callees", json!({ "type": "array", "items": edge_item() })),
                ("impact", json!({ "type": "array", "items": impact_item() })),
                ("sdk", json!({ "type": "array", "items": sdk_item() })),
            ]),
            &[
                "target", "ambiguous", "calls", "semantic_status", "sections", "sdk_note",
                "candidates", "dossier", "materialized", "callers", "callees", "impact", "sdk",
            ],
            false,
        ),
        "code" => envelope(
            props(&[
                ("result", json!({})),
                ("logs", json!({ "type": "array", "items": { "type": "string" } })),
                ("calls", json!({ "type": "integer" })),
                ("error", nullable("string")),
                ("execution", json!({ "type": "string", "enum": ["completed", "program_error", "timeout", "memory", "worker_stopped"] })),
                ("call_budget", ty_bool()),
            ]),
            &["result", "logs", "calls", "error", "execution", "call_budget"],
            false,
        ),
        "source" => envelope(
            props(&[
                ("ambiguous", ty_bool()),
                ("candidates", json!({ "type": "array", "items": symbol_item() })),
                ("path", nullable("string")),
                ("start_line", nullable("integer")),
                ("end_line", nullable("integer")),
                ("text", nullable("string")),
                ("freshness", nullable("string")),
                ("index_hash", nullable("string")),
                ("disk_hash", nullable("string")),
                ("line_offset", nullable("integer")),
                ("next_line", nullable("integer")),
            ]),
            &["ambiguous", "candidates", "path", "start_line", "end_line", "text", "freshness", "index_hash", "disk_hash", "line_offset", "next_line", "empty_reason"],
            false,
        ),
        "claims" => envelope(
            props(&[
                ("action", ty_str()),
                ("taken", nullable("boolean")),
                ("released", nullable("boolean")),
                ("secret", nullable("string")),
                ("items", json!({ "type": "array", "items": claim_item() })),
            ]),
            &["action", "taken", "released", "secret", "items"],
            false,
        ),
        "definition" => envelope(
            props(&[
                ("ambiguous", ty_bool()),
                ("candidates", json!({ "type": "array", "items": symbol_item() })),
                ("items", json!({ "type": "array", "items": dossier_item() })),
            ]),
            &["ambiguous", "candidates", "items"],
            false,
        ),
        "references" | "incoming_calls" | "outgoing_calls" => {
            envelope(
                props(&[
                    ("target", nullable("string")),
                    ("ambiguous", ty_bool()),
                    ("candidates", json!({ "type": "array", "items": symbol_item() })),
                    ("items", json!({ "type": "array", "items": edge_item() })),
                ]),
                &["target", "items"],
                true,
            )
        }
        "search_text" => envelope(
            props(&[("items", json!({ "type": "array", "items": text_hit() }))]),
            &["items"],
            true,
        ),
        "call_graph" => envelope(
            props(&[
                ("target", nullable("string")),
                ("ambiguous", ty_bool()),
                ("candidates", json!({ "type": "array", "items": symbol_item() })),
                ("direction", ty_str()),
                ("depth", json!({ "type": "integer" })),
                ("items", json!({ "type": "array", "items": hop_item() })),
            ]),
            &["target", "direction", "depth", "items"],
            false,
        ),
        "symbol_impact" => envelope(
            props(&[
                ("target", nullable("string")),
                ("ambiguous", ty_bool()),
                ("candidates", json!({ "type": "array", "items": symbol_item() })),
                ("depth_reached", json!({ "type": "integer" })),
                ("items", json!({ "type": "array", "items": impact_item() })),
            ]),
            &["target", "depth_reached", "items"],
            false,
        ),
        "integrity_audit" => envelope(
            props(&[
                ("comparable", ty_bool()),
                ("message", nullable("string")),
                ("section", ty_str()),
                ("previous_version", nullable("integer")),
                ("items", json!({ "type": "array" })),
            ]),
            &["comparable", "message", "section", "previous_version", "items"],
            true,
        ),
        "sdk_search" | "sdk_members" => {
            envelope(props(&[("items", json!({ "type": "array", "items": sdk_item() }))]), &["items"], true)
        }
        "sdk_info" => envelope(
            props(&[("found", ty_bool()), ("items", json!({ "type": "array", "items": sdk_item() }))]),
            &["found", "items"],
            false,
        ),
        "diagnostics" => envelope(
            props(&[
                ("path", ty_str()),
                ("items", json!({ "type": "array", "items": diagnostic_item() })),
            ]),
            &["path", "items"],
            false,
        ),
        "hover" => envelope(
            props(&[
                ("path", ty_str()),
                ("line", json!({ "type": "integer" })),
                ("character", json!({ "type": "integer" })),
                ("text", ty_str()),
            ]),
            &["path", "line", "character", "text"],
            false,
        ),
        "code_actions" => envelope(
            props(&[
                ("path", ty_str()),
                ("line", json!({ "type": "integer" })),
                ("character", json!({ "type": "integer" })),
                ("items", json!({ "type": "array", "items": action_item() })),
            ]),
            &["path", "line", "character", "items"],
            false,
        ),
        "signature_help" => envelope(
            props(&[
                ("path", ty_str()),
                ("line", json!({ "type": "integer" })),
                ("character", json!({ "type": "integer" })),
                ("active", nullable("integer")),
                ("signatures", json!({ "type": "array", "items": signature_item() })),
            ]),
            &["path", "line", "character", "active", "signatures"],
            false,
        ),
        _ => envelope(props(&[]), &[], false),
    }
}

fn props(pairs: &[(&str, Value)]) -> serde_json::Map<String, Value> {
    pairs.iter().map(|(k, v)| ((*k).to_string(), v.clone())).collect()
}

fn unit() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["cu_key", "language", "semantic_provider", "semantic_tool", "semantic_status", "capabilities", "user_action"],
        "properties": {
            "cu_key": { "type": "string" },
            "language": { "type": "string" },
            "semantic_provider": { "type": ["string", "null"] },
            "semantic_tool": { "type": ["string", "null"] },
            "semantic_status": { "type": "string" },
            "capabilities": { "type": "object" },
            "user_action": { "type": ["string", "null"] }
        }
    })
}

fn search_group() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["query", "has_more", "items"],
        "properties": {
            "query": { "type": "string" },
            "has_more": { "type": "boolean" },
            "items": { "type": "array", "items": symbol_item() }
        }
    })
}

fn symbol_item() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["symbol_id", "name", "fqn", "kind", "subkind", "cu_key", "file", "start_line", "end_line", "signature", "is_exported", "freshness", "symbol_binding"],
        "properties": {
            "symbol_id": { "type": "integer" },
            "name": { "type": "string" },
            "fqn": { "type": "string" },
            "kind": { "type": "string" },
            "subkind": { "type": "string" },
            "cu_key": { "type": "string" },
            "file": { "type": "string" },
            "start_line": { "type": "integer" },
            "end_line": { "type": "integer" },
            "signature": { "type": ["string", "null"] },
            "is_exported": { "type": "boolean" },
            "freshness": { "type": "string", "enum": ["match", "stale"] },
            "symbol_binding": { "type": "string", "enum": ["confirmed", "unconfirmed", "none"] }
        }
    })
}

fn dossier_item() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["role", "symbol_id", "fqn", "kind", "file", "start_line", "end_line", "signature", "edge_kind", "resolution_kind", "freshness", "symbol_binding"],
        "properties": {
            "role": { "type": "string" },
            "symbol_id": { "type": "integer" },
            "fqn": { "type": "string" },
            "kind": { "type": "string" },
            "file": { "type": ["string", "null"] },
            "start_line": { "type": "integer" },
            "end_line": { "type": "integer" },
            "signature": { "type": ["string", "null"] },
            "edge_kind": { "type": ["string", "null"] },
            "resolution_kind": { "type": ["string", "null"] },
            "freshness": { "type": "string", "enum": ["match", "stale"] },
            "symbol_binding": { "type": "string", "enum": ["confirmed", "unconfirmed", "none"] }
        }
    })
}

fn hop_item() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["symbol_id", "fqn", "file", "start_line", "end_line", "cu_key", "depth", "direction", "core_kind", "edge_kind", "confidence", "resolution_kind", "freshness", "symbol_binding"],
        "properties": {
            "symbol_id": { "type": "integer" },
            "fqn": { "type": "string" },
            "file": { "type": "string" },
            "start_line": { "type": "integer" },
            "end_line": { "type": "integer" },
            "cu_key": { "type": "string" },
            "depth": { "type": "integer" },
            "direction": { "type": "string" },
            "core_kind": { "type": "string" },
            "edge_kind": { "type": "string" },
            "confidence": { "type": "number" },
            "resolution_kind": { "type": "string" },
            "freshness": { "type": "string", "enum": ["match", "stale"] },
            "symbol_binding": { "type": "string", "enum": ["confirmed", "unconfirmed", "none"] }
        }
    })
}

fn impact_item() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["symbol_id", "fqn", "file", "depth", "via", "confidence", "freshness", "symbol_binding"],
        "properties": {
            "symbol_id": { "type": "integer" },
            "fqn": { "type": "string" },
            "file": { "type": "string" },
            "depth": { "type": "integer" },
            "via": { "type": ["integer", "null"] },
            "confidence": { "type": "number" },
            "freshness": { "type": "string", "enum": ["match", "stale"] },
            "symbol_binding": { "type": "string", "enum": ["confirmed", "unconfirmed", "none"] }
        }
    })
}

fn diagnostic_item() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["severity", "line", "character", "end_line", "end_character", "message", "code"],
        "properties": {
            "severity": { "type": "string" },
            "line": { "type": "integer" },
            "character": { "type": "integer" },
            "end_line": { "type": "integer" },
            "end_character": { "type": "integer" },
            "message": { "type": "string" },
            "code": { "type": ["string", "null"] }
        }
    })
}

fn action_item() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["title", "kind"],
        "properties": {
            "title": { "type": "string" },
            "kind": { "type": ["string", "null"] }
        }
    })
}

fn signature_item() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["label", "documentation"],
        "properties": {
            "label": { "type": "string" },
            "documentation": { "type": ["string", "null"] }
        }
    })
}

fn sdk_item() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["id", "platform_version", "category", "name_ru", "name_en", "owner", "signature", "contexts"],
        "properties": {
            "id": { "type": "integer" },
            "platform_version": { "type": "string" },
            "category": { "type": "string" },
            "name_ru": { "type": "string" },
            "name_en": { "type": ["string", "null"] },
            "owner": { "type": ["string", "null"] },
            "signature": { "type": ["string", "null"] },
            "contexts": { "type": "array", "items": { "type": "string" } }
        }
    })
}

pub fn validate(name: &str, value: &Value) -> Result<(), String> {
    check(&output(name), value, "$")
}

fn check(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    if let Some(expected) = schema.get("const") {
        if expected != value {
            return Err(format!("{path}: ожидалось {expected}, пришло {value}"));
        }
    }
    if let Some(variants) = schema.get("enum").and_then(|v| v.as_array()) {
        if !variants.contains(value) {
            return Err(format!("{path}: значение {value} вне перечисления"));
        }
    }
    if let Some(kind) = schema.get("type") {
        let ok = match kind {
            Value::String(name) => type_ok(name, value),
            Value::Array(list) => list.iter().any(|item| item.as_str().is_some_and(|name| type_ok(name, value))),
            _ => true,
        };
        if !ok {
            return Err(format!("{path}: тип не совпал со схемой"));
        }
    }
    if let Some(obj) = value.as_object() {
        let props = schema.get("properties").and_then(|v| v.as_object());
        if schema.get("additionalProperties").and_then(|v| v.as_bool()) == Some(false) {
            if let Some(props) = props {
                for key in obj.keys() {
                    if !props.contains_key(key) {
                        return Err(format!("{path}.{key}: лишнее поле"));
                    }
                }
            }
        }
        if let Some(required) = schema.get("required").and_then(|v| v.as_array()) {
            for name in required {
                let Some(name) = name.as_str() else { continue };
                if !obj.contains_key(name) {
                    return Err(format!("{path}.{name}: нет обязательного поля"));
                }
            }
        }
        if let Some(props) = props {
            for (key, item) in obj {
                if let Some(sub) = props.get(key) {
                    check(sub, item, &format!("{path}.{key}"))?;
                }
            }
        }
    }
    if let Some(items) = value.as_array() {
        if let Some(item_schema) = schema.get("items") {
            for (i, item) in items.iter().enumerate() {
                check(item_schema, item, &format!("{path}[{i}]"))?;
            }
        }
    }
    Ok(())
}

fn type_ok(name: &str, value: &Value) -> bool {
    match name {
        "object" => value.is_object(),
        "array" => value.is_array(),
        "string" => value.is_string(),
        "boolean" => value.is_boolean(),
        "integer" => value.as_i64().is_some(),
        "number" => value.is_number(),
        "null" => value.is_null(),
        _ => false,
    }
}

pub fn input_empty() -> Value {
    json!({ "type": "object", "additionalProperties": false, "properties": {} })
}

pub fn input_search(lang: i18n::Lang) -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "query": { "type": "string", "description": i18n::t(lang, "mcp.param.query") },
            "queries": {
                "type": "array",
                "maxItems": 8,
                "items": { "type": "string" },
                "description": i18n::t(lang, "mcp.param.queries")
            },
            "kind": { "type": "string" },
            "subkind": { "type": "string" },
            "cursor": { "type": "string" },
            "detail": { "type": "string", "enum": ["summary", "full"] },
            "max_output_bytes": { "type": "integer" }
        }
    })
}

pub fn input_bsl_file() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["file_path"],
        "properties": { "file_path": { "type": "string" } }
    })
}

pub fn input_bsl_position() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["file_path", "line", "character"],
        "properties": {
            "file_path": { "type": "string" },
            "line": { "type": "integer" },
            "character": { "type": "integer" }
        }
    })
}

pub fn input_file(lang: i18n::Lang) -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["file_path"],
        "properties": {
            "file_path": { "type": "string" },
            "name_contains": { "type": "string", "description": i18n::t(lang, "mcp.param.name-contains-file") },
            "kind": { "type": "string", "description": i18n::t(lang, "mcp.param.kind") },
            "cursor": { "type": "string" },
            "detail": { "type": "string", "enum": ["summary", "full"] },
            "max_output_bytes": { "type": "integer" }
        }
    })
}

fn text_hit() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["path", "line", "context", "freshness", "index_hash", "disk_hash", "symbol", "symbol_binding"],
        "properties": {
            "path": { "type": "string" },
            "line": { "type": "integer" },
            "context": { "type": "string" },
            "freshness": { "type": "string" },
            "symbol_binding": { "type": "string", "enum": ["confirmed", "unconfirmed", "none"] },
            "index_hash": { "type": ["string", "null"] },
            "disk_hash": { "type": ["string", "null"] },
            "symbol": {
                "type": ["object", "null"],
                "additionalProperties": false,
                "required": ["symbol_id", "fqn", "name", "start_line", "end_line"],
                "properties": {
                    "symbol_id": { "type": "integer" },
                    "fqn": { "type": "string" },
                    "name": { "type": "string" },
                    "start_line": { "type": "integer" },
                    "end_line": { "type": "integer" }
                }
            }
        }
    })
}

pub fn input_symbol(lang: i18n::Lang, extra: &[(&str, Value)]) -> Value {
    let mut properties = serde_json::Map::new();
    properties.insert("fqn".into(), json!({ "type": "string" }));
    properties.insert("symbol_id".into(), json!({ "type": "integer" }));
    properties.insert("line_offset".into(), json!({ "type": "integer", "description": i18n::t(lang, "mcp.param.line-offset") }));
    properties.insert("max_output_bytes".into(), json!({ "type": "integer", "description": i18n::t(lang, "mcp.param.max-bytes") }));
    for (k, v) in extra {
        properties.insert((*k).into(), v.clone());
    }
    json!({ "type": "object", "additionalProperties": false, "properties": properties })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_pages_match_their_schemas() {
        for name in ["workspace_symbols", "symbols", "references", "incoming_calls", "outgoing_calls", "sdk_search", "sdk_members"] {
            let value = json!({
                "schema_version": 1,
                "graph_version": null,
                "truncated": false,
                "truncation_reason": null,
                "semantic_partial": false,
                "partial_cu": [],
                "next_cursor": null,
                "items": []
            });
            let mut value = value;
            if matches!(name, "references" | "incoming_calls" | "outgoing_calls") {
                value["target"] = Value::Null;
            }
            validate(name, &value).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
    }

    fn live_base() -> Value {
        json!({
            "schema_version": 1,
            "graph_version": null,
            "truncated": false,
            "truncation_reason": null,
            "semantic_partial": false,
            "partial_cu": []
        })
    }

    #[test]
    fn live_text_envelopes_match() {
        let mut diagnostics = live_base();
        diagnostics["path"] = json!("a.bsl");
        diagnostics["items"] = json!([{
            "severity": "error", "line": 1, "character": 1, "end_line": 1, "end_character": 2,
            "message": "x", "code": null
        }]);
        validate("diagnostics", &diagnostics).unwrap();
        let mut hover = live_base();
        hover["path"] = json!("a.bsl");
        hover["line"] = json!(1);
        hover["character"] = json!(1);
        hover["text"] = json!("СтрДлина");
        validate("hover", &hover).unwrap();
        let mut actions = live_base();
        actions["path"] = json!("a.bsl");
        actions["line"] = json!(1);
        actions["character"] = json!(1);
        actions["items"] = json!([{"title": "Удалить", "kind": "quickfix"}]);
        validate("code_actions", &actions).unwrap();
        actions["items"][0]["edit"] = json!({});
        assert!(validate("code_actions", &actions).is_err());
        let mut signatures = live_base();
        signatures["path"] = json!("a.bsl");
        signatures["line"] = json!(1);
        signatures["character"] = json!(1);
        signatures["active"] = json!(0);
        signatures["signatures"] = json!([{"label": "СтрДлина(Строка)", "documentation": null}]);
        validate("signature_help", &signatures).unwrap();
    }

    #[test]
    fn source_candidate_needs_freshness() {
        let mut value = live_base();
        value["ambiguous"] = json!(false);
        value["path"] = json!("a.bsl");
        value["start_line"] = json!(5);
        value["end_line"] = json!(62);
        value["text"] = json!("Процедура ПриСозданииНаСервере()\n");
        value["freshness"] = json!("match");
        value["index_hash"] = json!("aaa");
        value["disk_hash"] = json!("aaa");
        value["line_offset"] = json!(0);
        value["next_line"] = Value::Null;
        value["empty_reason"] = Value::Null;
        value["candidates"] = json!([{
            "symbol_id": 1, "name": "ПриСозданииНаСервере", "fqn": "ГруппыДоступа.ПриСозданииНаСервере",
            "kind": "procedure", "subkind": "", "cu_key": "1c", "file": "a.bsl",
            "start_line": 5, "end_line": 62, "signature": null, "is_exported": false
        }]);
        assert!(validate("source", &value).is_err());
        value["candidates"][0]["freshness"] = json!("match");
        value["candidates"][0]["symbol_binding"] = json!("confirmed");
        validate("source", &value).unwrap();
    }
}
