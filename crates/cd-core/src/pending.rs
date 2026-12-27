use crate::config::{atomic_write_private, Config};
use serde_json::Value;
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};

pub const MAX_PENDING_SCANS: usize = 40;

#[derive(Debug, Clone)]
pub struct PendingQueue {
    path: PathBuf,
    items: VecDeque<Value>,
}

impl PendingQueue {
    pub fn load_default() -> Self {
        Self::load_from(Config::pending_path())
    }

    pub fn load_from(path: PathBuf) -> Self {
        let mut items = VecDeque::new();
        if let Ok(raw) = fs::read_to_string(&path) {
            match serde_json::from_str::<Value>(&raw) {
                Ok(Value::Array(arr)) => {
                    for v in arr {
                        if v.is_object() {
                            items.push_back(v);
                        }
                    }
                    while items.len() > MAX_PENDING_SCANS {
                        items.pop_front();
                    }
                }
                _ => {
                    let bak = path.with_extension("json.bak");
                    let _ = fs::copy(&path, bak);
                }
            }
        }
        Self { path, items }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn peek(&self) -> Option<&Value> {
        self.items.front()
    }

    /// Enqueues a manual scan body (forcing `auto: false` per v1.14 invariant), enforcing FIFO cap 40.
    pub fn enqueue(&mut self, mut body: Value) {
        if let Some(obj) = body.as_object_mut() {
            obj.insert("auto".to_string(), Value::Bool(false));
        }
        self.items.push_back(body);
        while self.items.len() > MAX_PENDING_SCANS {
            self.items.pop_front();
        }
        let _ = self.persist();
    }

    /// Updates `pair` code on the front item if the user re-paired before flushing.
    pub fn rewrite_front_pair(&mut self, pair_code: &str) {
        let changed = if let Some(Value::Object(obj)) = self.items.front_mut() {
            let cur = obj.get("pair").and_then(|v| v.as_str()).unwrap_or("");
            if cur != pair_code {
                obj.insert("pair".to_string(), Value::String(pair_code.to_string()));
                true
            } else {
                false
            }
        } else {
            false
        };
        if changed {
            let _ = self.persist();
        }
    }

    pub fn pop_front(&mut self) -> Option<Value> {
        let popped = self.items.pop_front();
        let _ = self.persist();
        popped
    }

    pub fn clear(&mut self) {
        self.items.clear();
        let _ = self.persist();
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn persist(&self) -> std::io::Result<()> {
        if self.items.is_empty() {
            if self.path.exists() {
                let _ = fs::remove_file(&self.path);
            }
            return Ok(());
        }
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let arr: Vec<&Value> = self.items.iter().collect();
        let bytes = serde_json::to_vec(&arr).map_err(std::io::Error::other)?;
        atomic_write_private(&self.path, &bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_fifo_cap_and_deletes_when_empty() {
        let dir = std::env::temp_dir().join(format!("cd_pending_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("pending.json");
        let mut q = PendingQueue::load_from(path.clone());
        for i in 0..45 {
            q.enqueue(serde_json::json!({ "pair": "OLD123456789", "auto": true, "seq": i }));
        }
        assert_eq!(q.len(), MAX_PENDING_SCANS);
        assert_eq!(q.peek().unwrap()["seq"], 5);
        assert_eq!(q.peek().unwrap()["auto"], false);

        q.rewrite_front_pair("NEW234567892");
        assert_eq!(q.peek().unwrap()["pair"], "NEW234567892");

        let q2 = PendingQueue::load_from(path.clone());
        assert_eq!(q2.len(), MAX_PENDING_SCANS);
        assert_eq!(q2.peek().unwrap()["pair"], "NEW234567892");

        q.clear();
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
