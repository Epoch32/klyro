use crate::S3Error;
use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, RwLock};

#[derive(Debug, Clone)]
pub struct StoredObject {
    pub bytes: Vec<u8>,
    pub content_type: String,
    pub etag: String,
}

#[derive(Debug, Clone)]
pub struct ObjectSummary {
    pub key: String,
    pub size: u64,
    pub etag: String,
}

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Pluggable upstream object store interface (R2/S3/B2 HTTP client or in-memory test backend).
pub trait ObjectBackend: Send + Sync {
    fn put(&self, bucket: &str, key: &str, obj: StoredObject) -> BoxFuture<'_, Result<(), S3Error>>;
    fn get(&self, bucket: &str, key: &str) -> BoxFuture<'_, Result<Option<StoredObject>, S3Error>>;
    fn delete(&self, bucket: &str, key: &str) -> BoxFuture<'_, Result<(), S3Error>>;
    fn list(
        &self,
        bucket: &str,
        prefix: &str,
    ) -> BoxFuture<'_, Result<Vec<ObjectSummary>, S3Error>>;
}

/// In-memory object backend useful for local-only buckets and deterministic integration tests.
#[derive(Clone, Default)]
pub struct MemoryObjectBackend {
    objects: Arc<RwLock<BTreeMap<(String, String), StoredObject>>>,
}

impl MemoryObjectBackend {
    pub fn raw_object(&self, bucket: &str, key: &str) -> Option<StoredObject> {
        self.objects
            .read()
            .expect("mem backend lock")
            .get(&(bucket.to_string(), key.to_string()))
            .cloned()
    }
}

impl ObjectBackend for MemoryObjectBackend {
    fn put(&self, bucket: &str, key: &str, obj: StoredObject) -> BoxFuture<'_, Result<(), S3Error>> {
        let bucket = bucket.to_string();
        let key = key.to_string();
        let store = self.objects.clone();
        Box::pin(async move {
            store
                .write()
                .expect("mem backend lock")
                .insert((bucket, key), obj);
            Ok(())
        })
    }

    fn get(&self, bucket: &str, key: &str) -> BoxFuture<'_, Result<Option<StoredObject>, S3Error>> {
        let bucket = bucket.to_string();
        let key = key.to_string();
        let store = self.objects.clone();
        Box::pin(async move {
            Ok(store
                .read()
                .expect("mem backend lock")
                .get(&(bucket, key))
                .cloned())
        })
    }

    fn delete(&self, bucket: &str, key: &str) -> BoxFuture<'_, Result<(), S3Error>> {
        let bucket = bucket.to_string();
        let key = key.to_string();
        let store = self.objects.clone();
        Box::pin(async move {
            store
                .write()
                .expect("mem backend lock")
                .remove(&(bucket, key));
            Ok(())
        })
    }

    fn list(
        &self,
        bucket: &str,
        prefix: &str,
    ) -> BoxFuture<'_, Result<Vec<ObjectSummary>, S3Error>> {
        let bucket = bucket.to_string();
        let prefix = prefix.to_string();
        let store = self.objects.clone();
        Box::pin(async move {
            let guard = store.read().expect("mem backend lock");
            let items = guard
                .iter()
                .filter(|((b, k), _)| b == &bucket && k.starts_with(&prefix))
                .map(|((_, k), obj)| ObjectSummary {
                    key: k.clone(),
                    size: obj.bytes.len() as u64,
                    etag: obj.etag.clone(),
                })
                .collect();
            Ok(items)
        })
    }
}
