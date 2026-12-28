use crate::config::{atomic_write_private, Config};
use serde_json::Value;
use std::collections::VecDeque;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const MAX_PENDING_SCANS: usize = 40;
const MAX_PENDING_FILE_BYTES: u64 = 64 * 1024 * 1024;
const MAX_PENDING_IMAGE_BYTES: usize = 5_000_000;

fn normalize_pending_item(body: &mut Value) {
    if let Some(obj) = body.as_object_mut() {
        obj.insert("auto".to_string(), Value::Bool(false));
        let oversized_image = obj
            .get("image")
            .and_then(Value::as_str)
            .is_some_and(|s| s.len() >= MAX_PENDING_IMAGE_BYTES);
        if oversized_image {
            obj.remove("image");
        }
    }
}

fn quarantine_corrupt_file(path: &Path) {
    let bak = path.with_extension("json.bak");
    if fs::rename(path, &bak).is_err() && fs::copy(path, &bak).is_ok() {
        let _ = fs::remove_file(path);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let euid = unsafe { libc::geteuid() };
        if let Ok(meta) = fs::symlink_metadata(&bak) {
            if meta.file_type().is_file() && meta.uid() == euid {
                let _ = fs::set_permissions(&bak, fs::Permissions::from_mode(0o600));
            }
        }
    }
}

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
        #[cfg(unix)]
        let can_read = crate::config::verify_unix_config_path_for_read(&path);
        #[cfg(not(unix))]
        let can_read = true;
        // Close the file handle before attempting rename/quarantine on Windows.
        let read_res = if can_read {
            match fs::File::open(&path) {
                Ok(file) => {
                    let mut buf = Vec::new();
                    Some(
                        file.take(MAX_PENDING_FILE_BYTES + 1)
                            .read_to_end(&mut buf)
                            .map(|_| buf),
                    )
                }
                Err(_) => None,
            }
        } else {
            None
        };
        if let Some(res) = read_res {
            let parsed = res
                .ok()
                .filter(|buf| (buf.len() as u64) <= MAX_PENDING_FILE_BYTES)
                .and_then(|buf| String::from_utf8(buf).ok())
                .and_then(|raw| {
                    serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')).ok()
                });
            match parsed {
                Some(Value::Array(arr)) => {
                    for mut v in arr {
                        if v.is_object() {
                            normalize_pending_item(&mut v);
                            items.push_back(v);
                        }
                    }
                    while items.len() > MAX_PENDING_SCANS {
                        items.pop_front();
                    }
                }
                _ => {
                    quarantine_corrupt_file(&path);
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

    /// Enqueues a manual scan body (forcing `auto: false` per v1.14 invariant and stripping
    /// oversized images), enforcing FIFO cap 40, and returns the persistence result.
    pub fn try_enqueue(&mut self, mut body: Value) -> std::io::Result<()> {
        normalize_pending_item(&mut body);
        self.items.push_back(body);
        while self.items.len() > MAX_PENDING_SCANS {
            self.items.pop_front();
        }
        self.persist()
    }

    /// Enqueues a manual scan body (forcing `auto: false` per v1.14 invariant), enforcing FIFO cap 40.
    pub fn enqueue(&mut self, body: Value) {
        let _ = self.try_enqueue(body);
    }

    fn set_front_pair_in_memory(&mut self, pair_code: &str) -> bool {
        if let Some(Value::Object(obj)) = self.items.front_mut() {
            let cur = obj.get("pair").and_then(|v| v.as_str()).unwrap_or("");
            if cur != pair_code {
                obj.insert("pair".to_string(), Value::String(pair_code.to_string()));
                return true;
            }
        }
        false
    }

    /// Updates `pair` code on the front item in memory without forcing an extra disk sync.
    pub fn rewrite_front_pair_in_memory(&mut self, pair_code: &str) {
        let _ = self.set_front_pair_in_memory(pair_code);
    }

    /// Updates `pair` code on the front item if the user re-paired before flushing.
    pub fn rewrite_front_pair(&mut self, pair_code: &str) {
        if self.set_front_pair_in_memory(pair_code) {
            let _ = self.persist();
        }
    }

    pub fn try_pop_front(&mut self) -> (Option<Value>, std::io::Result<()>) {
        let popped = self.items.pop_front();
        let res = if popped.is_some() {
            self.persist()
        } else {
            Ok(())
        };
        (popped, res)
    }

    pub fn pop_front(&mut self) -> Option<Value> {
        self.try_pop_front().0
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
            #[cfg(unix)]
            if let Some(parent) = self.path.parent().filter(|p| !p.as_os_str().is_empty()) {
                match crate::config::verify_and_harden_unix_dir(parent, false) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                    Err(e) => return Err(e),
                }
            }
            match fs::remove_file(&self.path) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(_) => return atomic_write_private(&self.path, b"[]"),
            }
        }
        if let Some(parent) = self.path.parent().filter(|p| !p.as_os_str().is_empty()) {
            #[cfg(unix)]
            crate::config::verify_and_harden_unix_dir(parent, true)?;
            #[cfg(not(unix))]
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

    fn test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cd_pending_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn enforces_fifo_cap_and_deletes_when_empty() {
        let dir = test_dir("fifo");
        let path = dir.join("pending.json");
        let mut q = PendingQueue::load_from(path.clone());
        for i in 0..45 {
            q.try_enqueue(serde_json::json!({ "pair": "OLD123456789", "auto": true, "seq": i }))
                .expect("enqueue");
        }
        assert_eq!(q.len(), MAX_PENDING_SCANS);
        assert_eq!(q.peek().unwrap()["seq"], 5);
        assert_eq!(q.peek().unwrap()["auto"], false);

        q.rewrite_front_pair_in_memory("TMP234567892");
        assert_eq!(q.peek().unwrap()["pair"], "TMP234567892");
        // In-memory rewrite must not overwrite disk file on its own.
        let disk_before = PendingQueue::load_from(path.clone());
        assert_eq!(disk_before.peek().unwrap()["pair"], "OLD123456789");

        q.rewrite_front_pair("NEW234567892");
        assert_eq!(q.peek().unwrap()["pair"], "NEW234567892");

        let q2 = PendingQueue::load_from(path.clone());
        assert_eq!(q2.len(), MAX_PENDING_SCANS);
        assert_eq!(q2.peek().unwrap()["pair"], "NEW234567892");

        let (popped, pop_res) = q.try_pop_front();
        assert!(popped.is_some());
        assert!(pop_res.is_ok());
        assert_eq!(q.len(), MAX_PENDING_SCANS - 1);

        q.clear();
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_quarantines_corrupt_non_array_invalid_utf8_and_normalizes_loaded_items() {
        let dir = test_dir("corrupt");
        fs::create_dir_all(&dir).expect("mkdir");

        // Non-array root JSON -> quarantined to .bak, original removed
        let p_obj = dir.join("obj.json");
        fs::write(&p_obj, br#"{"not":"array"}"#).expect("write");
        let q_obj = PendingQueue::load_from(p_obj.clone());
        assert!(q_obj.is_empty());
        assert!(!p_obj.exists());
        let bak_obj = p_obj.with_extension("json.bak");
        assert!(bak_obj.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&bak_obj).expect("meta").permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        // Invalid UTF-8 -> quarantined to .bak
        let p_utf8 = dir.join("utf8.json");
        fs::write(&p_utf8, [0xFFu8, 0xFE, 0xFD]).expect("write");
        let q_utf8 = PendingQueue::load_from(p_utf8.clone());
        assert!(q_utf8.is_empty());
        assert!(!p_utf8.exists());
        assert!(p_utf8.with_extension("json.bak").exists());

        // Loaded items normalize auto=false and strip >= 5_000_000 byte image strings
        let p_norm = dir.join("norm.json");
        let big_img = "A".repeat(MAX_PENDING_IMAGE_BYTES);
        let small_img = "B".repeat(128);
        let raw = serde_json::json!([
            { "pair": "ABCD23456789", "auto": true, "image": big_img, "seq": 1 },
            { "pair": "ABCD23456789", "image": small_img, "seq": 2 }
        ]);
        fs::write(&p_norm, serde_json::to_vec(&raw).expect("ser")).expect("write");
        let mut q_norm = PendingQueue::load_from(p_norm.clone());
        assert_eq!(q_norm.len(), 2);
        let first = q_norm.pop_front().expect("first");
        assert_eq!(first["auto"], false);
        assert!(first.get("image").is_none());
        let second = q_norm.pop_front().expect("second");
        assert_eq!(second["auto"], false);
        assert_eq!(second["image"].as_str().map(str::len), Some(128));

        // Enqueue also strips >= 5_000_000 byte image strings
        q_norm.enqueue(serde_json::json!({
            "pair": "ABCD23456789",
            "auto": true,
            "image": "X".repeat(MAX_PENDING_IMAGE_BYTES)
        }));
        assert!(q_norm.peek().unwrap().get("image").is_none());
        assert_eq!(q_norm.peek().unwrap()["auto"], false);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_strips_utf8_bom_and_unix_rejects_symlink_dir() {
        let dir = test_dir("bom");
        fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("pending.json");
        fs::write(
            &path,
            "\u{feff}[{\"pair\":\"ABCD23456789\",\"auto\":true,\"seq\":42}]",
        )
        .expect("write bom");
        let q = PendingQueue::load_from(path.clone());
        assert_eq!(q.len(), 1);
        assert_eq!(q.peek().unwrap()["seq"], 42);
        assert_eq!(q.peek().unwrap()["auto"], false);
        assert!(!path.with_extension("json.bak").exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            let link_dir = dir.join("symdir");
            let target_dir = dir.join("real");
            fs::create_dir_all(&target_dir).expect("mkdir target");
            fs::write(
                target_dir.join("pending.json"),
                r#"[{"pair":"ABCD23456789","seq":7}]"#,
            )
            .expect("write target");
            symlink(&target_dir, &link_dir).expect("symlink");

            let mut q_sym = PendingQueue::load_from(link_dir.join("pending.json"));
            assert!(q_sym.is_empty());
            let err = q_sym
                .try_enqueue(serde_json::json!({"pair":"ABCD23456789","seq":8}))
                .unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
