use crate::StorageError;
use crate::chunk::ChunkStore;

/// Cloud-tiered virtual block device backing Linux `ublk` (io_uring) or NBD targets.
/// Logical capacity may safely exceed local NVMe cache size; cold blocks fault in from cloud.
#[derive(Clone)]
pub struct TieredBlockVolume {
    logical_size: u64,
    chunks: ChunkStore,
}

impl TieredBlockVolume {
    pub fn new(logical_size: u64, chunks: ChunkStore) -> Self {
        Self {
            logical_size,
            chunks,
        }
    }

    pub fn logical_size(&self) -> u64 {
        self.logical_size
    }

    pub fn chunks(&self) -> &ChunkStore {
        &self.chunks
    }

    pub async fn write_at(&self, offset: u64, data: &[u8]) -> Result<(), StorageError> {
        let end = offset
            .checked_add(data.len() as u64)
            .ok_or(StorageError::OutOfBounds)?;
        if end > self.logical_size {
            return Err(StorageError::OutOfBounds);
        }

        let cs = self.chunks.chunk_size() as u64;
        let mut cursor = offset;
        let mut written = 0usize;

        while written < data.len() {
            let chunk_idx = cursor / cs;
            let in_chunk = (cursor % cs) as usize;
            let take = ((cs - (in_chunk as u64)) as usize).min(data.len() - written);
            let chunk_id = format!("blk-{chunk_idx:012}");

            let mut buf = if in_chunk == 0 && take == cs as usize {
                vec![0u8; cs as usize]
            } else {
                self.chunks
                    .get_chunk(&chunk_id)
                    .await?
                    .unwrap_or_else(|| vec![0u8; cs as usize])
            };
            buf[in_chunk..in_chunk + take].copy_from_slice(&data[written..written + take]);
            self.chunks.put_chunk(&chunk_id, &buf).await?;

            cursor += take as u64;
            written += take;
        }
        Ok(())
    }

    pub async fn read_at(&self, offset: u64, len: usize) -> Result<Vec<u8>, StorageError> {
        let end = offset
            .checked_add(len as u64)
            .ok_or(StorageError::OutOfBounds)?;
        if end > self.logical_size {
            return Err(StorageError::OutOfBounds);
        }

        let cs = self.chunks.chunk_size() as u64;
        let mut out = vec![0u8; len];
        let mut cursor = offset;
        let mut read = 0usize;

        while read < len {
            let chunk_idx = cursor / cs;
            let in_chunk = (cursor % cs) as usize;
            let take = ((cs - (in_chunk as u64)) as usize).min(len - read);
            let chunk_id = format!("blk-{chunk_idx:012}");

            if let Some(buf) = self.chunks.get_chunk(&chunk_id).await? {
                out[read..read + take].copy_from_slice(&buf[in_chunk..in_chunk + take]);
            }
            cursor += take as u64;
            read += take;
        }
        Ok(out)
    }
}
