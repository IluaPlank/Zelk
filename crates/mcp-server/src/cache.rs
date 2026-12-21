//! Кэш ответов по неизменяемой опубликованной версии.

use serde_json::Value;
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Clone, Hash, Eq, PartialEq)]
struct Key {
    ws: Uuid,
    version: i64,
    tool: String,
    params: String,
}

#[derive(Clone)]
pub struct Hit {
    pub value: Value,
    pub text: String,
    pub items: i32,
    pub truncated: bool,
}

pub struct ResponseCache {
    map: HashMap<Key, Hit>,
    order: Vec<Key>,
}

impl ResponseCache {
    pub fn new() -> Self {
        Self { map: HashMap::new(), order: Vec::new() }
    }

    pub fn get(&self, ws: Uuid, version: Option<i64>, tool: &str, params: &str) -> Option<Hit> {
        let version = version?;
        self.map.get(&Key { ws, version, tool: tool.into(), params: params.into() }).cloned()
    }

    pub fn put(&mut self, ws: Uuid, version: Option<i64>, tool: &str, params: &str, hit: Hit) {
        let Some(version) = version else { return };
        self.order.retain(|k| !(k.ws == ws && k.version != version));
        self.map.retain(|k, _| !(k.ws == ws && k.version != version));
        let key = Key { ws, version, tool: tool.into(), params: params.into() };
        if self.map.insert(key.clone(), hit).is_none() {
            self.order.push(key);
        }
        while self.order.len() > 128 {
            if let Some(old) = self.order.first().cloned() {
                self.order.remove(0);
                self.map.remove(&old);
            }
        }
    }
}

impl Default for ResponseCache {
    fn default() -> Self {
        Self::new()
    }
}
