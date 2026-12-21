//! In-memory contract fixture only. No runtime configuration selects this client.
use std::collections::{BTreeMap, HashMap};

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::{stream, StreamExt};
use object_storage::{
    ObjectKey, ObjectMetadata, ObjectStorageClient, ObjectStream, StorageError, StoredObject,
};
use tokio::sync::RwLock;

#[derive(Clone)]
struct Entry {
    chunks: Vec<Bytes>,
    metadata: ObjectMetadata,
}

#[derive(Default)]
pub(super) struct MemoryStorage {
    objects: RwLock<HashMap<ObjectKey, Entry>>,
}

#[async_trait]
impl ObjectStorageClient for MemoryStorage {
    async fn put_stream(
        &self,
        key: &ObjectKey,
        mut body: ObjectStream,
        content_length: u64,
        content_type: &str,
        metadata: &BTreeMap<String, String>,
    ) -> Result<(), StorageError> {
        let mut remaining = content_length;
        let mut chunks = Vec::new();
        while let Some(part) = body.next().await {
            let part = part?;
            remaining = remaining
                .checked_sub(part.len() as u64)
                .ok_or_else(|| StorageError::Io("upload exceeds declared length".to_owned()))?;
            chunks.push(part);
        }
        if remaining != 0 {
            return Err(StorageError::Io("incomplete upload".to_owned()));
        }
        let entry = Entry {
            chunks,
            metadata: ObjectMetadata {
                content_length,
                content_type: Some(content_type.to_owned()),
                metadata: metadata.clone(),
                etag: None,
            },
        };
        self.objects.write().await.insert(key.clone(), entry);
        Ok(())
    }

    async fn open_stream(&self, key: &ObjectKey) -> Result<StoredObject, StorageError> {
        let entry = self
            .objects
            .read()
            .await
            .get(key)
            .cloned()
            .ok_or_else(|| StorageError::NotFound(key.to_string()))?;
        Ok(StoredObject {
            body: Box::pin(stream::iter(entry.chunks.into_iter().map(Ok))),
            metadata: entry.metadata,
        })
    }

    async fn head(&self, key: &ObjectKey) -> Result<ObjectMetadata, StorageError> {
        self.objects
            .read()
            .await
            .get(key)
            .map(|entry| entry.metadata.clone())
            .ok_or_else(|| StorageError::NotFound(key.to_string()))
    }

    async fn delete(&self, key: &ObjectKey) -> Result<(), StorageError> {
        self.objects.write().await.remove(key);
        Ok(())
    }

    async fn exists(&self, key: &ObjectKey) -> Result<bool, StorageError> {
        Ok(self.objects.read().await.contains_key(key))
    }

    async fn presign(&self, _: &ObjectKey, _: u64) -> Result<String, StorageError> {
        Err(StorageError::Presign(
            "memory fixtures have no public endpoint".to_owned(),
        ))
    }
}
