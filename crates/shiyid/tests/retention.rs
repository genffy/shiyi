use rusqlite::Connection;
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

fn sync(home: &Path, db: &Path, full: bool) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_shiyid"));
    cmd.arg("sync")
        .arg("--db")
        .arg(db)
        .arg("--source-home")
        .arg(home)
        .env("SHIYI_HOME", home.join("shiyi"))
        .env("SHIYI_INBOX", home.join("shiyi/inbox"));
    if full {
        cmd.arg("--full");
    }
    cmd.output().unwrap()
}

#[test]
fn archive_remove_restore_and_truncation_keep_content() {
    let dir = tempdir().unwrap();
    let home = dir.path();
    let db = home.join("sqlite");
    let active = home.join(".codex/sessions");
    let archive = home.join(".codex/archived_sessions");
    fs::create_dir_all(&active).unwrap();
    fs::create_dir_all(&archive).unwrap();
    let file = active.join("session.jsonl");
    let archived = archive.join("session.jsonl");
    let first = r#"{"type":"event_msg","timestamp":"2026-01-01T00:00:00Z","payload":{"type":"user_message","message":"searchable question"}}"#;
    let response = r#"{"type":"response_item","timestamp":"2026-01-01T00:00:01Z","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"searchable reply"}]}}"#;
    let both = format!("{first}\n{response}\n");
    fs::write(&file, &both).unwrap();
    assert!(sync(home, &db, false).status.success());
    let conn = Connection::open(&db).unwrap();
    let scalar = |sql: &str| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(scalar("SELECT count(*) FROM messages"), 2);
    assert!(
        String::from_utf8(sync(home, &db, false).stdout)
            .unwrap()
            .contains("\"imported\":0")
    );
    fs::rename(&file, &archived).unwrap();
    assert!(sync(home, &db, false).status.success());
    assert_eq!(
        scalar("SELECT count(*) FROM session_source_status WHERE origin_status='archived'"),
        1
    );
    fs::remove_file(&archived).unwrap();
    assert!(sync(home, &db, true).status.success());
    conn.execute(
        "UPDATE session_origins SET missing_since=unixepoch()-61",
        [],
    )
    .unwrap();
    assert!(sync(home, &db, true).status.success());
    assert_eq!(
        scalar("SELECT count(*) FROM session_source_status WHERE origin_status='removed'"),
        1
    );
    assert_eq!(
        scalar("SELECT count(*) FROM sessions_fts WHERE sessions_fts MATCH 'reply'"),
        1
    );
    fs::write(&file, &both).unwrap();
    assert!(sync(home, &db, false).status.success());
    fs::write(&file, format!("{first}\n{{")).unwrap();
    assert!(!sync(home, &db, false).status.success());
    assert_eq!(scalar("SELECT count(*) FROM messages"), 2);
    fs::write(&file, first).unwrap();
    assert!(sync(home, &db, true).status.success());
    assert_eq!(
        scalar("SELECT count(*) FROM session_revisions WHERE messages LIKE '%searchable reply%'"),
        1
    );
    assert_eq!(
        scalar("SELECT count(*) FROM session_source_status WHERE origin_status='present'"),
        1
    );
}

#[test]
fn legacy_backup_and_disabled_source_survive_full_sync() {
    let dir = tempdir().unwrap();
    let home = dir.path();
    let db = home.join("output.sqlite");
    let legacy = home.join(".gemini/antigravity-ide/conversations/native.pb");
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    fs::write(&legacy, b"legacy bytes").unwrap();
    assert!(sync(home, &db, false).status.success());
    let snapshots = home.join("shiyi/backups/antigravity/antigravity-ide/native");
    let saved = fs::read_dir(&snapshots)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    fs::write(
        home.join("shiyi/sync.json"),
        r#"{"disabled_sources":["antigravity"]}"#,
    )
    .unwrap();
    fs::write(&legacy, b"changed bytes").unwrap();
    assert!(sync(home, &db, true).status.success());
    fs::remove_file(legacy).unwrap();
    assert_eq!(fs::read_dir(snapshots).unwrap().count(), 1);
    assert_eq!(fs::read(saved).unwrap(), b"legacy bytes");
}

#[test]
fn inbox_recovers_claims_updates_search_and_keeps_invalid_deliveries() {
    let root = tempdir().unwrap();
    let home = root.path();
    let db = home.join("out.sqlite");
    let inbox = home.join("shiyi/inbox");
    let pending = inbox.join(".processing");
    fs::create_dir_all(&pending).unwrap();
    let name = "example.shiyi.json";
    let old = serde_json::json!({"source":"custom", "id":"a/%25", "messages":[{"role":"user","content":"old wording"}]});
    let mut latest = old.clone();
    latest["messages"][0]["content"] = "searchable replacement".into();
    fs::write(pending.join(name), old.to_string()).unwrap();
    fs::write(inbox.join(name), latest.to_string()).unwrap();
    let initial = sync(home, &db, false);
    assert!(
        initial.status.success(),
        "{}",
        String::from_utf8_lossy(&initial.stderr)
    );
    let conn = Connection::open(&db).unwrap();
    let scalar = |sql| conn.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
    assert_eq!(
        scalar("SELECT count(*) FROM sessions WHERE id='custom:a/%25'"),
        1
    );
    assert_eq!(
        scalar("SELECT count(*) FROM sessions_fts WHERE sessions_fts MATCH 'replacement'"),
        1
    );
    assert_eq!(fs::read_dir(inbox.join("imported")).unwrap().count(), 2);
    let mut invalid = latest.clone();
    invalid["messages"][0]["role"] = "unexpected".into();
    fs::write(inbox.join(name), invalid.to_string()).unwrap();
    let failure = sync(home, &db, false);
    assert!(!failure.status.success());
    assert!(
        String::from_utf8_lossy(&failure.stderr).contains("example.shiyi.json: messages[0].role")
    );
    assert!(inbox.join(name).exists());
    fs::write(inbox.join(name), latest.to_string()).unwrap();
    assert!(sync(home, &db, false).status.success());
    assert_eq!(scalar("SELECT count(*) FROM messages"), 1);
    assert_eq!(scalar("SELECT count(*) FROM session_revisions"), 1);
}
