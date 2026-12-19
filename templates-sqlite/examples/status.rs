use serde::Serialize;
use serde_json::json;
use templates::{Bundle, Contract, Entry, Key, Message, Scope, Spec};
use templates_sqlite::{Error, Operation, SqliteStore};

#[derive(Serialize)]
struct StatusEntry<'a> {
    number: u8,
    question: &'a str,
    answer: &'a str,
}

impl Message for StatusEntry<'_> {
    const KEY: &'static str = "status.entry";
}

fn operation(id: &str, expected_generation: i64) -> Operation {
    Operation {
        id: id.into(),
        expected_generation,
        actor: "example".into(),
        reason: "현황 문구 검토".into(),
    }
}

fn defaults() -> (Contract, Bundle) {
    let key = Key::new(StatusEntry::KEY, "ko", "plain");
    let mut spec = Spec::simple(key.clone(), &["number", "question", "answer"]);
    spec.samples
        .push(json!({"number":1, "question":"장소인가요?", "answer":"예"}));
    let contract = Contract::new("game/v1", [spec]).expect("valid status spec");
    let base = Entry {
        key,
        scope: Scope::Base,
        body: "Q{number} {question} → {answer}".into(),
    };
    let initial = Bundle {
        id: "v1".into(),
        contract_id: "game/v1".into(),
        defaults_ref: "messages/v1".into(),
        entries: vec![base],
    };
    (contract, initial)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Error> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("private").join("templates.db");
    let (contract, initial) = defaults();
    let store = SqliteStore::create(&path, contract, initial, operation("seed", 0)).await?;
    let original = store.snapshot();
    let message = StatusEntry {
        number: 7,
        question: "{guess}인가요?",
        answer: "예",
    };
    let mut next = original.bundle().clone();
    next.id = "v2".into();
    next.entries.push(Entry {
        key: Key::new(StatusEntry::KEY, "ko", "plain"),
        scope: Scope::Room("room-a".into()),
        body: "Q{number}. {question} → {answer}".into(),
    });
    let preview = store.preview(next.clone())?;
    let expected = preview.for_room("room-a", "ko", "plain").render(&message)?;
    let saved = store
        .publish(operation("edit", original.generation), next)
        .await?;
    let current = store.snapshot();
    assert_eq!(
        current.for_room("room-a", "ko", "plain").render(&message)?,
        expected
    );
    assert_eq!(
        original
            .for_room("room-a", "ko", "plain")
            .render(&message)?,
        "Q7 {guess}인가요? → 예"
    );
    let restored = store
        .rollback(operation("undo", saved.generation), original.generation)
        .await?;
    assert_eq!(restored.generation, 3);
    assert_eq!(store.snapshot().bundle(), original.bundle());
    store.close().await
}
