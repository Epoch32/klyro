use crate::S3Error;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone)]
pub struct CachedObject {
    pub bytes: Vec<u8>,
    pub etag: String,
    pub content_type: String,
}

#[derive(Debug, Clone)]
struct CacheEntry {
    file_path: PathBuf,
    size: u64,
    etag: String,
    content_type: String,
}

struct CacheInner {
    max_bytes: u64,
    used_bytes: u64,
    entries: BTreeMap<String, CacheEntry>,
    lru: VecDeque<String>,
    hits: u64,
    misses: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct CacheStats {
    pub used_bytes: u64,
    pub max_bytes: u64,
    pub entries: usize,
    pub hits: u64,
    pub misses: u64,
}

/// Disk-backed NVMe LRU object cache enforcing `max_size` eviction.
#[derive(Clone)]
pub struct DiskLruCache {
    root: PathBuf,
    inner: Arc<RwLock<CacheInner>>,
}

impl DiskLruCache {
    pub fn new(root: PathBuf, max_bytes: u64) -> Result<Self, S3Error> {
        fs::create_dir_all(&root)?;
        Ok(Self {
            root,
            inner: Arc::new(RwLock::new(CacheInner {
                max_bytes,
                used_bytes: 0,
                entries: BTreeMap::new(),
                lru: VecDeque::new(),
                hits: 0,
                misses: 0,
            })),
        })
    }

    fn key_filename(&self, cache_key: &str) -> PathBuf {
        let hash = Sha256::digest(cache_key.as_bytes());
        let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        self.root.join(format!("{hex}.obj"))
    }

    pub fn get(&self, cache_key: &str) -> Result<Option<CachedObject>, S3Error> {
        let meta = {
            let mut guard = self.inner.write().expect("cache lock");
            let Some(entry) = guard.entries.get(cache_key).cloned() else {
                guard.misses += 1;
                return Ok(None);
            };
            guard.hits += 1;
            if let Some(pos) = guard.lru.iter().position(|k| k == cache_key) {
                guard.lru.remove(pos);
            }
            guard.lru.push_back(cache_key.to_string());
            entry
        };

        let bytes = fs::read(&meta.file_path)?;
        Ok(Some(CachedObject {
            bytes,
            etag: meta.etag,
            content_type: meta.content_type,
        }))
    }

    pub fn put(
        &self,
        cache_key: &str,
        bytes: &[u8],
        etag: String,
        content_type: String,
    ) -> Result<(), S3Error> {
        let size = bytes.len() as u64;
        let file_path = self.key_filename(cache_key);
        fs::write(&file_path, bytes)?;

        let mut guard = self.inner.write().expect("cache lock");
        if let Some(prev) = guard.entries.remove(cache_key) {
            guard.used_bytes = guard.used_bytes.saturating_sub(prev.size);
            if let Some(pos) = guard.lru.iter().position(|k| k == cache_key) {
                guard.lru.remove(pos);
            }
        }

        while guard.used_bytes + size > guard.max_bytes {
            let Some(evict_key) = guard.lru.pop_front() else {
                break;
            };
            if let Some(evicted) = guard.entries.remove(&evict_key) {
                guard.used_bytes = guard.used_bytes.saturating_sub(evicted.size);
                let _ = fs::remove_file(&evicted.file_path);
            }
        }

        if size <= guard.max_bytes {
            guard.used_bytes += size;
            guard.entries.insert(
                cache_key.to_string(),
                CacheEntry {
                    file_path,
                    size,
                    etag,
                    content_type,
                },
            );
            guard.lru.push_back(cache_key.to_string());
        } else {
            let _ = fs::remove_file(&file_path);
        }
        Ok(())
    }

    pub fn delete(&self, cache_key: &str) {
        let mut guard = self.inner.write().expect("cache lock");
        if let Some(prev) = guard.entries.remove(cache_key) {
            guard.used_bytes = guard.used_bytes.saturating_sub(prev.size);
            let _ = fs::remove_file(&prev.file_path);
        }
        if let Some(pos) = guard.lru.iter().position(|k| k == cache_key) {
            guard.lru.remove(pos);
        }
    }

    pub fn list_prefix(&self, prefix: &str) -> Vec<(String, u64, String)> {
        self.inner
            .read()
            .expect("cache lock")
            .entries
            .iter()
            .filter(|(k, _)| k.starts_with(prefix))
            .map(|(k, v)| (k.clone(), v.size, v.etag.clone()))
            .collect()
    }

    pub fn clear_bucket(&self, bucket: &str) -> usize {
        let prefix = format!("{bucket}/");
        let mut guard = self.inner.write().expect("cache lock");
        let keys: Vec<String> = guard
            .entries
            .keys()
            .filter(|k| k.starts_with(&prefix))
            .cloned()
            .collect();
        let removed = keys.len();
        for k in &keys {
            if let Some(entry) = guard.entries.remove(k) {
                guard.used_bytes = guard.used_bytes.saturating_sub(entry.size);
                let _ = fs::remove_file(&entry.file_path);
            }
        }
        guard.lru.retain(|k| !k.starts_with(&prefix));
        removed
    }

    pub fn stats(&self) -> CacheStats {
        let g = self.inner.read().expect("cache lock");
        CacheStats {
            used_bytes: g.used_bytes,
            max_bytes: g.max_bytes,
            entries: g.entries.len(),
            hits: g.hits,
            misses: g.misses,
        }
    }
}
