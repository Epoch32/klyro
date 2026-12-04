pub mod block;
pub mod chunk;
pub mod vfs;

pub use block::TieredBlockVolume;
pub use chunk::{ChunkStore, TieredStoreConfig};
pub use vfs::TieredFileStore;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum StorageError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("S3 backend error: {0}")]
    S3(#[from] nexus_engine_s3::S3Error),

    #[error("vault error: {0}")]
    Vault(#[from] nexus_vault::VaultError),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("block I/O request out of volume bounds")]
    OutOfBounds,
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_core::manifest::{Compression, WriteMode};
    use nexus_engine_s3::{DiskLruCache, MemoryObjectBackend};
    use nexus_vault::{MasterKey, Vault};
    use std::sync::Arc;

    #[tokio::test]
    async fn tiered_block_volume_exceeds_local_cache_with_encrypted_cloud_fault_in() {
        let dir = std::env::temp_dir().join("nexus_storage_block_test");
        let _ = std::fs::remove_dir_all(&dir);

        // 64 KiB logical disk backed by a tiny 12 KiB local NVMe cache (4 KiB chunks)
        let cache = DiskLruCache::new(dir.clone(), 12 * 1024).unwrap();
        let vault = Arc::new(Vault::new(MasterKey::generate()));
        let cloud = Arc::new(MemoryObjectBackend::default());

        let chunks = ChunkStore::new(
            TieredStoreConfig {
                volume_id: "vm-archive".into(),
                cloud_bucket: "nexus-tier".into(),
                chunk_size: 4096,
                compression: Compression::Zstd,
                client_encryption: true,
                write_mode: WriteMode::WriteBack,
            },
            cache,
            vault,
            cloud.clone(),
        );
        let vol = TieredBlockVolume::new(64 * 1024, chunks);

        // Write 20 KiB across 5+ chunk boundaries (non-aligned offset 512)
        let payload: Vec<u8> = (0..20_480).map(|i| ((i * 31) % 251) as u8).collect();
        vol.write_at(512, &payload).await.unwrap();
        assert!(vol.chunks().dirty_count() >= 5);

        // Flush dirty WAL encrypted to cloud + snapshot
        let flushed = vol.chunks().flush_dirty().await.unwrap();
        assert!(flushed >= 5);
        assert_eq!(vol.chunks().dirty_count(), 0);
        assert!(vol.chunks().create_snapshot("snap-001").await.unwrap() >= 5);

        // Verify cloud only stores encrypted ciphertext (not plaintext pattern)
        let raw = cloud
            .raw_object("nexus-tier", "volumes/vm-archive/chunks/blk-000000000001")
            .unwrap();
        assert!(!raw.bytes.windows(16).any(|w| w == &payload[3584..3600]));

        // Evict chunk 0 & 1 locally -> read_at faults cold chunks transparently from cloud!
        vol.chunks().evict_local_chunk("blk-000000000000");
        vol.chunks().evict_local_chunk("blk-000000000001");
        let read_back = vol.read_at(512, payload.len()).await.unwrap();
        assert_eq!(read_back, payload);

        // Unwritten sparse region reads as zeroes
        assert_eq!(vol.read_at(60 * 1024, 64).await.unwrap(), vec![0u8; 64]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn tiered_file_store_write_evict_and_read() {
        let dir = std::env::temp_dir().join("nexus_storage_vfs_test");
        let _ = std::fs::remove_dir_all(&dir);

        let cache = DiskLruCache::new(dir.clone(), 64 * 1024).unwrap();
        let vault = Arc::new(Vault::new(MasterKey::generate()));
        let cloud = Arc::new(MemoryObjectBackend::default());

        let chunks = ChunkStore::new(
            TieredStoreConfig {
                volume_id: "media-fs".into(),
                cloud_bucket: "nexus-tier".into(),
                chunk_size: 1024,
                compression: Compression::Zstd,
                client_encryption: true,
                write_mode: WriteMode::WriteThrough,
            },
            cache,
            vault,
            cloud,
        );
        let vfs = TieredFileStore::new(chunks);

        let content = b"4K movie metadata and stream manifest".repeat(100);
        vfs.write_file("/movies/demo.mkv", &content).await.unwrap();
        assert_eq!(vfs.list_files("/movies").len(), 1);

        // Evict first chunk locally -> read faults it back seamlessly
        vfs.chunks().evict_local_chunk("file-movies_demo.mkv-000000");
        assert_eq!(vfs.read_file("/movies/demo.mkv").await.unwrap().unwrap(), content);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
