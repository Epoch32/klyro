use crate::StorageError;
use nexus_core::manifest::{Compression, WriteMode};
use nexus_engine_s3::{DiskLruCache, ObjectBackend, StoredObject};
use nexus_vault::{SealedSecret, Vault};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone)]
pub struct TieredStoreConfig {
    pub volume_id: String,
    pub cloud_bucket: String,
    pub chunk_size: usize,
    pub compression: Compression,
    pub client_encryption: bool,
    pub write_mode: WriteMode,
}

/// Manages compressed, client-side encrypted chunks across a hot local LRU slab and cloud object store.
#[derive(Clone)]
pub struct ChunkStore {
    cfg: TieredStoreConfig,
    cache: DiskLruCache,
    vault: Arc<Vault>,
    cloud: Arc<dyn ObjectBackend>,
    /// Dirty chunks committed to local WAL waiting for async flush in `write_back` mode.
    dirty: Arc<RwLock<BTreeMap<String, Vec<u8>>>>,
    known_chunks: Arc<RwLock<BTreeSet<String>>>,
}

impl ChunkStore {
    pub fn new(
        cfg: TieredStoreConfig,
        cache: DiskLruCache,
        vault: Arc<Vault>,
        cloud: Arc<dyn ObjectBackend>,
    ) -> Self {
        Self {
            cfg,
            cache,
            vault,
            cloud,
            dirty: Arc::new(RwLock::new(BTreeMap::new())),
            known_chunks: Arc::new(RwLock::new(BTreeSet::new())),
        }
    }

    pub fn chunk_size(&self) -> usize {
        self.cfg.chunk_size
    }

    fn object_key(&self, chunk_id: &str) -> String {
        format!("volumes/{}/chunks/{chunk_id}", self.cfg.volume_id)
    }

    fn aad(&self, chunk_id: &str) -> String {
        format!("storage/{}/{}", self.cfg.volume_id, chunk_id)
    }

    fn encode_chunk(&self, chunk_id: &str, plaintext: &[u8]) -> Result<Vec<u8>, StorageError> {
        let compressed = match self.cfg.compression {
            Compression::Zstd => zstd::encode_all(plaintext, 3)?,
            Compression::Lz4 | Compression::None => plaintext.to_vec(),
        };
        if self.cfg.client_encryption {
            let sealed = self.vault.seal(&self.aad(chunk_id), &compressed)?;
            Ok(serde_json::to_vec(&sealed)?)
        } else {
            Ok(compressed)
        }
    }

    fn decode_chunk(&self, chunk_id: &str, raw: &[u8]) -> Result<Vec<u8>, StorageError> {
        let compressed = if self.cfg.client_encryption {
            let sealed: SealedSecret = serde_json::from_slice(raw)?;
            self.vault.unseal(&self.aad(chunk_id), &sealed)?
        } else {
            raw.to_vec()
        };
        match self.cfg.compression {
            Compression::Zstd => Ok(zstd::decode_all(compressed.as_slice())?),
            Compression::Lz4 | Compression::None => Ok(compressed),
        }
    }

    pub async fn put_chunk(&self, chunk_id: &str, data: &[u8]) -> Result<(), StorageError> {
        let cache_key = self.object_key(chunk_id);
        self.cache.put(
            &cache_key,
            data,
            chunk_id.to_string(),
            "application/octet-stream".into(),
        )?;
        self.known_chunks
            .write()
            .expect("known chunks lock")
            .insert(chunk_id.to_string());

        match self.cfg.write_mode {
            WriteMode::WriteThrough => {
                let encoded = self.encode_chunk(chunk_id, data)?;
                self.cloud
                    .put(
                        &self.cfg.cloud_bucket,
                        &cache_key,
                        StoredObject {
                            bytes: encoded,
                            content_type: "application/octet-stream".into(),
                            etag: chunk_id.to_string(),
                        },
                    )
                    .await?;
            }
            WriteMode::WriteBack => {
                self.dirty
                    .write()
                    .expect("dirty wal lock")
                    .insert(chunk_id.to_string(), data.to_vec());
            }
        }
        Ok(())
    }

    pub async fn get_chunk(&self, chunk_id: &str) -> Result<Option<Vec<u8>>, StorageError> {
        // 1. Check uncommitted local write-back WAL first
        if let Some(bytes) = self.dirty.read().expect("dirty wal lock").get(chunk_id).cloned() {
            return Ok(Some(bytes));
        }

        // 2. Check hot NVMe LRU cache
        let cache_key = self.object_key(chunk_id);
        if let Some(hit) = self.cache.get(&cache_key)? {
            return Ok(Some(hit.bytes));
        }

        // 3. Fault cold chunk transparently from cloud object storage
        let Some(remote) = self.cloud.get(&self.cfg.cloud_bucket, &cache_key).await? else {
            return Ok(None);
        };
        let plaintext = self.decode_chunk(chunk_id, &remote.bytes)?;
        let _ = self.cache.put(
            &cache_key,
            &plaintext,
            chunk_id.to_string(),
            "application/octet-stream".into(),
        );
        Ok(Some(plaintext))
    }

    /// Flushes all pending `write_back` dirty chunks encrypted to cloud object storage.
    pub async fn flush_dirty(&self) -> Result<usize, StorageError> {
        let pending: Vec<(String, Vec<u8>)> = self
            .dirty
            .read()
            .expect("dirty wal lock")
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        let mut flushed = 0;
        for (chunk_id, data) in pending {
            let encoded = self.encode_chunk(&chunk_id, &data)?;
            let key = self.object_key(&chunk_id);
            self.cloud
                .put(
                    &self.cfg.cloud_bucket,
                    &key,
                    StoredObject {
                        bytes: encoded,
                        content_type: "application/octet-stream".into(),
                        etag: chunk_id.clone(),
                    },
                )
                .await?;
            self.dirty.write().expect("dirty wal lock").remove(&chunk_id);
            flushed += 1;
        }
        Ok(flushed)
    }

    pub fn dirty_count(&self) -> usize {
        self.dirty.read().expect("dirty wal lock").len()
    }

    pub fn evict_local_chunk(&self, chunk_id: &str) {
        self.cache.delete(&self.object_key(chunk_id));
    }

    pub async fn create_snapshot(&self, snapshot_id: &str) -> Result<usize, StorageError> {
        self.flush_dirty().await?;
        let chunks: Vec<String> = self
            .known_chunks
            .read()
            .expect("known chunks lock")
            .iter()
            .cloned()
            .collect();
        let manifest = serde_json::to_vec(&chunks)?;
        let snap_key = format!("volumes/{}/snapshots/{snapshot_id}.json", self.cfg.volume_id);
        self.cloud
            .put(
                &self.cfg.cloud_bucket,
                &snap_key,
                StoredObject {
                    bytes: manifest,
                    content_type: "application/json".into(),
                    etag: snapshot_id.to_string(),
                },
            )
            .await?;
        Ok(chunks.len())
    }
}
