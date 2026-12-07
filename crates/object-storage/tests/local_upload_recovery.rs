#![allow(clippy::expect_used)]

use std::{
    collections::BTreeMap,
    process::{Child, Command, Stdio},
    time::Duration,
};

use bytes::Bytes;
use futures_util::{stream, StreamExt};
use object_storage::{LocalStorageClient, ObjectKey, ObjectStorageClient};

const ABANDONED: &str = "tenant/documents/draft/revisions/abandoned/source";
const RETAINED: &str = "tenant/documents/draft/revisions/retained/source";
const CHILD_ROOT: &str = "BP_LOCAL_UPLOAD_RECOVERY_FIXTURE";

struct Writer(Child);

impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
#[ignore = "child fixture invoked by killed_local_writer_is_recoverable with a private test root"]
async fn paused_local_writer_child() {
    let root =
        std::path::PathBuf::from(std::env::var_os(CHILD_ROOT).expect("dedicated test directory"));
    let storage = LocalStorageClient::new(&root)
        .await
        .expect("fixture storage");
    let key = ObjectKey::new(ABANDONED).expect("canonical test key");
    let data = Bytes::from_static(b"first chunk of a midsized upload");
    let length = u64::try_from(data.len()).expect("valid length");
    let stream = stream::iter([Ok(data)]).chain(stream::once(async move {
        tokio::fs::write(root.join("writer-is-paused"), b"ready")
            .await
            .expect("signal that the first write returned");
        std::future::pending().await
    }));
    storage
        .put_stream(
            &key,
            Box::pin(stream),
            length,
            "text/plain",
            &BTreeMap::new(),
        )
        .await
        .expect("the parent terminates this in-progress write");
}

#[tokio::test]
async fn killed_local_writer_is_recoverable() {
    let directory = tempfile::tempdir().expect("dedicated test directory");
    let storage = LocalStorageClient::new(directory.path())
        .await
        .expect("fixture storage");
    let retained = ObjectKey::new(RETAINED).expect("retained key");
    let abandoned = ObjectKey::new(ABANDONED).expect("abandoned key");
    let intact = Bytes::from_static(b"a committed document source");
    storage
        .put_object(&retained, intact.clone(), "text/plain")
        .await
        .expect("commit neighboring revision");
    let mut writer = Writer(
        Command::new(std::env::current_exe().expect("test binary"))
            .args(["--ignored", "--exact", "paused_local_writer_child"])
            .env(CHILD_ROOT, directory.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("start independent interrupted writer"),
    );
    let parent = directory
        .path()
        .join("tenant/documents/draft/revisions/abandoned");
    let temporary = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            assert!(writer.0.try_wait().expect("child status").is_none());
            if directory
                .path()
                .join("writer-is-paused")
                .try_exists()
                .expect("read writer fence")
            {
                let mut entries = tokio::fs::read_dir(&parent)
                    .await
                    .expect("in-progress reservation directory exists");
                if let Some(entry) = entries.next_entry().await.expect("inspect writer file") {
                    break entry.path();
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("writer persisted a partial source");
    drop(writer);
    assert!(temporary
        .try_exists()
        .expect("partial source survives process death"));
    assert!(!storage
        .exists(&abandoned)
        .await
        .expect("no final source before commit"));
    let unrelated = parent.join("do-not-remove.tmp");
    tokio::fs::write(&unrelated, b"other fixture data")
        .await
        .expect("unrelated temp file");
    storage
        .delete_uncommitted_upload(&abandoned)
        .await
        .expect("remove abandoned attempt");
    storage
        .delete_uncommitted_upload(&abandoned)
        .await
        .expect("cleanup is retryable");
    assert!(!temporary.try_exists().expect("partial source reclaimed"));
    assert!(unrelated.try_exists().expect("unrelated temp retained"));
    assert_eq!(
        storage
            .get_object(&retained)
            .await
            .expect("committed bytes"),
        intact
    );
}
