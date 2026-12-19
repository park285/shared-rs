#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;
    use std::time::Duration;

    use serde_json::json;
    use tempfile::TempDir;
    use templates::{Bundle, Contract, Entry, Key, RenderRequest, Scope, Spec};
    use templates_sqlite::{Operation, Snapshot, SnapshotPublisher, SqliteStore, TemplateReader};
    use tokio::time::{sleep, timeout};

    const CHILD_DIR: &str = "IRIS_TEMPLATE_READER_TEST_DIR";

    fn key() -> Key {
        Key::new("notification", "ko", "plain")
    }

    fn contract() -> Contract {
        Contract::new("alerts/v1", [Spec::simple(key(), &["entry"])]).unwrap()
    }

    fn bundle(id: &str) -> Bundle {
        Bundle {
            id: id.into(),
            contract_id: "alerts/v1".into(),
            defaults_ref: "v1".into(),
            entries: vec![
                Entry {
                    key: key(),
                    scope: Scope::Base,
                    body: "base {entry}".into(),
                },
                Entry {
                    key: key(),
                    scope: Scope::Room("a".into()),
                    body: format!("{id} room {{entry}}"),
                },
            ],
        }
    }

    fn op(id: &str, expected_generation: i64) -> Operation {
        Operation {
            id: id.into(),
            expected_generation,
            actor: "test".into(),
            reason: id.into(),
        }
    }

    fn render(snapshot: &Snapshot) -> String {
        snapshot
            .for_room("a", "ko", "plain")
            .render_key("notification", &json!({"entry":"{x}"}))
            .unwrap()
    }

    async fn wait_for_file(path: &Path) {
        timeout(Duration::from_secs(10), async {
            while !path.exists() {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    fn check_second(second: &Snapshot) {
        let request =
            RenderRequest::new(key(), Scope::Channel("a".into()), &json!({"entry":"!"})).unwrap();
        let batch = second.render_batch(&[request]);
        assert_eq!(batch[0].as_ref().unwrap(), "news !");
        assert_eq!(render(second), "next room {x}");
    }

    async fn worker(control: &Path) {
        let reader = TemplateReader::open(&control.join("public"), contract())
            .await
            .unwrap();
        let original = reader.snapshot();
        assert_eq!(original.generation, 1);
        await_edit(control, &reader).await;
        let second = reader.snapshot();
        check_second(&second);
        finish_worker(control, &reader).await;
        assert_eq!(reader.snapshot().bundle(), original.bundle());
        assert_eq!(render(&second), "next room {x}");
    }

    async fn await_edit(control: &Path, reader: &TemplateReader) {
        fs::write(control.join("ready"), []).unwrap();
        wait_for_file(&control.join("edited")).await;
        assert_eq!(reader.refresh().await.unwrap(), 2);
    }

    async fn finish_worker(control: &Path, reader: &TemplateReader) {
        fs::write(control.join("applied"), []).unwrap();
        wait_for_file(&control.join("restored")).await;
        assert_eq!(reader.refresh().await.unwrap(), 3);
    }

    #[tokio::test]
    async fn separate_process_follows_publish_and_rollback() {
        if let Some(control) = std::env::var_os(CHILD_DIR) {
            worker(Path::new(&control)).await;
            return;
        }
        let dir = TempDir::new().unwrap();
        let control = dir.path();
        let path = control.join("private/templates.db");
        let store = SqliteStore::create(&path, contract(), bundle("first"), op("seed", 0))
            .await
            .unwrap();
        let publisher = SnapshotPublisher::open(&control.join("public"))
            .await
            .unwrap();
        let mut events = publisher.subscribe();
        store.attach_publisher(publisher).await.unwrap();
        assert_eq!(events.try_recv().unwrap(), 1);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::separate_process_follows_publish_and_rollback",
            ])
            .env(CHILD_DIR, control)
            .spawn()
            .unwrap();
        wait_for_file(&control.join("ready")).await;
        let mut next = bundle("next");
        next.entries.push(Entry {
            key: key(),
            scope: Scope::Channel("a".into()),
            body: "news {entry}".into(),
        });
        store.publish(op("edit", 1), next.clone()).await.unwrap();
        assert_eq!(events.try_recv().unwrap(), 2);
        fs::write(control.join("edited"), []).unwrap();
        wait_for_file(&control.join("applied")).await;
        store.rollback(op("restore", 2), 1).await.unwrap();
        assert_eq!(events.try_recv().unwrap(), 3);
        store.publish(op("edit", 1), next).await.unwrap();
        assert!(events.try_recv().is_err());
        fs::write(control.join("restored"), []).unwrap();
        assert!(child.wait().unwrap().success());
        assert_eq!(store.status().await.unwrap().exported_generation, Some(3));
    }
}
