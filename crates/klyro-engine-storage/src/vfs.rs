use crate::StorageError;
use crate::chunk::ChunkStore;
use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone)]
struct FileMeta {
    size: u64,
    chunk_ids: Vec<String>,
}

/// Cloud-tiered POSIX file store backing FUSE / `virtio-fs` mounts.
#[derive(Clone)]
pub struct TieredFileStore {
    chunks: ChunkStore,
    files: Arc<RwLock<BTreeMap<String, FileMeta>>>,
}

impl TieredFileStore {
    pub fn new(chunks: ChunkStore) -> Self {
        Self {
            chunks,
            files: Arc::new(RwLock::new(BTreeMap::new())),
        }
    }

    pub fn chunks(&self) -> &ChunkStore {
        &self.chunks
    }

    pub async fn write_file(&self, path: &str, data: &[u8]) -> Result<(), StorageError> {
        let norm = path.trim_start_matches('/').to_string();
        let cs = self.chunks.chunk_size();
        let mut chunk_ids = Vec::new();
        for (idx, slice) in data.chunks(cs).enumerate() {
            let cid = format!("file-{}-{idx:06}", norm.replace('/', "_"));
            self.chunks.put_chunk(&cid, slice).await?;
            chunk_ids.push(cid);
        }
        self.files.write().expect("vfs lock").insert(
            norm,
            FileMeta {
                size: data.len() as u64,
                chunk_ids,
            },
        );
        Ok(())
    }

    pub async fn read_file(&self, path: &str) -> Result<Option<Vec<u8>>, StorageError> {
        let norm = path.trim_start_matches('/');
        let Some(meta) = self.files.read().expect("vfs lock").get(norm).cloned() else {
            return Ok(None);
        };
        let mut out = Vec::with_capacity(meta.size as usize);
        for cid in &meta.chunk_ids {
            if let Some(chunk) = self.chunks.get_chunk(cid).await? {
                out.extend_from_slice(&chunk);
            }
        }
        Ok(Some(out))
    }

    pub fn list_files(&self, prefix: &str) -> Vec<(String, u64)> {
        let norm = prefix.trim_start_matches('/');
        self.files
            .read()
            .expect("vfs lock")
            .iter()
            .filter(|(k, _)| k.starts_with(norm))
            .map(|(k, m)| (k.clone(), m.size))
            .collect()
    }

    pub fn remove_file(&self, path: &str) -> bool {
        let norm = path.trim_start_matches('/');
        self.files.write().expect("vfs lock").remove(norm).is_some()
    }
}
