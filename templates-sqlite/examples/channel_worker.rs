use std::path::Path;
use std::process::Command;

use serde_json::json;
use templates::minijinja::Environment;
use templates::{Bundle, Contract, Engine, Entry, Key, RenderRequest, Scope, Spec};
use templates_sqlite::{Error, Operation, SnapshotPublisher, SqliteStore, TemplateReader};

const FORMATS: [&str; 2] = ["plain", "richtext"];

fn key(format: &str) -> Key {
    Key::new("live.started", "ko", format)
}

fn register(env: &mut Environment<'_>) {
    env.add_filter("displayline", |title: &str| {
        title.replace(['\r', '\n'], " ")
    });
}

fn contract() -> Result<Contract, Error> {
    let specs = FORMATS.map(|format| {
        let mut spec = Spec::simple(key(format), &["title"]);
        spec.engine = Engine::MiniJinja;
        spec.max_source_bytes = 64 * 1024;
        spec.samples = vec![json!({"title":""}), json!({"title":"방송\n시작"})];
        spec
    });
    Ok(Contract::new("live/v1", specs)?
        .require_channel_variants()
        .with_jinja_filters(register))
}

async fn owner(db: &Path, directory: &Path) -> Result<SqliteStore, Error> {
    let entries = FORMATS.map(|variant| Entry {
        key: key(variant),
        scope: Scope::Base,
        body: "{{ title | displayline }}".into(),
    });
    let bundle = Bundle {
        id: "initial".into(),
        contract_id: "live/v1".into(),
        defaults_ref: "messages/v1".into(),
        entries: entries.into(),
    };
    let op = Operation {
        id: "init".into(),
        expected_generation: 0,
        actor: "example".into(),
        reason: "최초 설치".into(),
    };
    let store = SqliteStore::create(db, contract()?, bundle, op.clone()).await?;
    let publisher = SnapshotPublisher::open(directory).await?;
    let mut events = publisher.subscribe();
    store.attach_publisher(publisher).await?;
    assert_eq!(events.try_recv().unwrap(), 1);
    let mut next = store.snapshot().bundle().clone();
    next.id = "edited".into();
    for (format, body) in [
        ("plain", "알림 {{ title | displayline }}"),
        ("richtext", "**알림** {{ title | displayline }}"),
    ] {
        next.entries.push(Entry {
            key: key(format),
            scope: Scope::Channel("channel-a".into()),
            body: body.into(),
        });
    }
    let edit = Operation {
        id: "edit".into(),
        expected_generation: 1,
        reason: "채널별 표현 변경".into(),
        ..op
    };
    let receipt = store.publish(edit, next).await?;
    assert_eq!(events.try_recv().unwrap(), receipt.generation);
    Ok(store)
}

async fn worker(directory: &Path) -> Result<(), Error> {
    let reader = TemplateReader::open(directory, contract()?).await?;
    let snapshot = reader.snapshot();
    let requests = FORMATS.map(|variant| RenderRequest {
        key: key(variant),
        scope: Scope::Channel("channel-a".into()),
        args: json!({"title":"방송\n시작"}),
    });
    let batch = snapshot.render_batch(&requests);
    assert_eq!(snapshot.generation, 2);
    assert_eq!(batch[0].as_ref().unwrap(), "알림 방송 시작");
    assert_eq!(batch[1].as_ref().unwrap(), "**알림** 방송 시작");
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    if let Some(directory) = std::env::args_os().nth(1) {
        return worker(Path::new(&directory)).await;
    }
    let dir = tempfile::tempdir()?;
    let directory = dir.path().join("snapshots");
    let store = owner(&dir.path().join("private/templates.db"), &directory).await?;
    let status = Command::new(std::env::current_exe()?)
        .arg(&directory)
        .status()?;
    assert!(status.success());
    store.close().await
}
