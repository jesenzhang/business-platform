use std::collections::BTreeMap;
use std::io::{Read, Seek, SeekFrom};
use std::sync::Mutex;

use futures_util::stream;
use object_storage::{ObjectKey, ObjectStorageClient, S3Client, StorageError};
use tracing_subscriber::fmt::format::FmtSpan;

#[tokio::test]
async fn s3_upload_logs_only_safe_metadata() -> Result<(), Box<dyn std::error::Error>> {
    let bucket = "private-bucket-marker";
    let key = ObjectKey::new("tenant/private-object-marker.bin")?;
    let content_type = "application/private-content-type-marker";
    let metadata = BTreeMap::from([(
        "private-metadata-key-marker".to_owned(),
        "private-metadata-value-marker".to_owned(),
    )]);
    let client = S3Client::new("http://127.0.0.1:1", "test", "test", bucket, "us-east-1");
    let mut output = tempfile::tempfile()?;
    let subscriber = tracing_subscriber::fmt()
        .without_time()
        .with_ansi(false)
        .with_max_level(tracing::Level::DEBUG)
        .with_span_events(FmtSpan::NEW)
        .with_writer(Mutex::new(output.try_clone()?))
        .finish();
    let result = {
        let _subscriber = tracing::subscriber::set_default(subscriber);
        // The size is rejected before dispatch. The S3 endpoint needs no listener.
        client
            .put_stream(
                &key,
                Box::pin(stream::empty()),
                u64::MAX,
                content_type,
                &metadata,
            )
            .await
    };
    assert!(matches!(result, Err(StorageError::TooLarge(_))));
    output.seek(SeekFrom::Start(0))?;
    let mut logs = String::new();
    output.read_to_string(&mut logs)?;
    assert!(logs.contains("streaming upload to S3"));
    assert!(logs.contains(&format!("content_length={}", u64::MAX)));
    for private_value in [
        bucket,
        key.as_str(),
        content_type,
        "private-metadata-key-marker",
        "private-metadata-value-marker",
    ] {
        assert!(
            !logs.contains(private_value),
            "upload log included {private_value}"
        );
    }
    Ok(())
}
