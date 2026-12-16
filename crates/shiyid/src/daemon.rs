use crate::{store, sync};
use anyhow::{Context, Result, bail};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, DirBuilder, File},
    io::{Read, Write},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, SyncSender, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};

pub fn directory(db: &Path) -> Result<PathBuf> {
    let parent = db.parent().context("database has no parent")?;
    fs::create_dir_all(parent)?;
    let db = if db.exists() {
        db.canonicalize()?
    } else {
        parent
            .canonicalize()?
            .join(db.file_name().context("missing database name")?)
    };
    let mut name = db.into_os_string();
    name.push(".service");
    let mut dir = PathBuf::from(name);
    // Darwin limits sockaddr_un.sun_path to 104 bytes, including its terminator.
    if dir.join("control.sock").as_os_str().len() >= 104 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        dir.hash(&mut hash);
        let owner = rustix::process::getuid().as_raw();
        dir = PathBuf::from(format!("/tmp/shiyid-{owner}-{:016x}", hash.finish()));
    }
    DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
    let meta = fs::symlink_metadata(&dir)?;
    anyhow::ensure!(
        meta.is_dir()
            && meta.mode() & 0o077 == 0
            && meta.uid() == rustix::process::getuid().as_raw(),
        "invalid private service directory"
    );
    Ok(dir)
}

pub fn lock(dir: &Path) -> Result<File> {
    let f = File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("lock"))?;
    f.try_lock()
        .context("another collector already owns this database")?;
    Ok(f)
}

pub fn request(dir: &Path, command: u8) -> Result<Option<Value>> {
    let mut stream = match UnixStream::connect(dir.join("control.sock")) {
        Ok(stream) => stream,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None);
        }
        Err(e) => return Err(e.into()),
    };
    if matches!(command, b'?' | b'm') {
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    }
    stream.write_all(&[command])?;
    let response: Value =
        serde_json::from_reader(stream).context("collector did not return a complete reply")?;
    if let Some(error) = response.get("error") {
        bail!("{error}");
    }
    Ok(Some(response))
}

enum Task {
    Changed,
    Request(u8, UnixStream),
}

#[derive(Default)]
struct Status {
    activity: crate::activity::Activity,
    syncing: bool,
    last_sync: Value,
}

type SharedStatus = Arc<Mutex<Status>>;

fn reply(client: UnixStream, value: &Value) {
    // A user may interrupt a CLI request while a sync is still running.
    if client
        .set_write_timeout(Some(Duration::from_secs(2)))
        .is_ok()
    {
        let _ = serde_json::to_writer(client, value);
    }
}

fn socket(dir: &Path, queue: SyncSender<Task>, status: SharedStatus) -> Result<()> {
    let path = dir.join("control.sock");
    if path.exists() {
        fs::remove_file(&path)?;
    }
    let server = UnixListener::bind(&path)?;
    thread::spawn(move || {
        for mut client in server.incoming().flatten() {
            let mut byte = [0];
            if client
                .set_read_timeout(Some(Duration::from_secs(2)))
                .is_err()
                || client.read_exact(&mut byte).is_err()
            {
                continue;
            }
            if matches!(byte[0], b'?' | b'm') {
                let snapshot = {
                    let s = status.lock().expect("collector status");
                    if byte[0] == b'm' {
                        json!({"running":true,"syncing":s.syncing,"activity":s.activity,"last_sync":s.last_sync})
                    } else {
                        json!({"running":true, "syncing":s.syncing, "last_sync":s.last_sync})
                    }
                };
                reply(client, &snapshot);
                continue;
            }
            match queue.try_send(Task::Request(byte[0], client)) {
                Ok(()) => (),
                Err(TrySendError::Full(Task::Request(_, client))) => reply(
                    client,
                    &json!({"error":"sync queue is busy; retry shortly"}),
                ),
                Err(TrySendError::Disconnected(_)) => break,
                Err(TrySendError::Full(Task::Changed)) => unreachable!(),
            }
        }
    });
    Ok(())
}

// Compare source metadata even when the OS watcher reports successful registration.
#[derive(Default)]
struct SourceFiles {
    files: HashMap<PathBuf, (u64, u64, u64, i64, i64)>,
}

impl SourceFiles {
    fn changed(&mut self, home: &Path, data_home: &Path, inbox: &Path) -> Result<bool> {
        let disabled = sync::disabled_sources(data_home)?;
        let mut next = HashMap::new();
        let mut record = |path: PathBuf, meta: fs::Metadata| {
            next.insert(
                path,
                (
                    meta.dev(),
                    meta.ino(),
                    meta.len(),
                    meta.mtime(),
                    meta.mtime_nsec(),
                ),
            );
        };
        for path in crate::inbox::files(inbox)?
            .into_iter()
            .chain(crate::inbox::files(&inbox.join(".processing"))?)
        {
            match fs::symlink_metadata(&path) {
                Ok(meta) => record(path, meta),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                Err(e) => return Err(e.into()),
            }
        }
        let config = data_home.join("sync.json");
        if let Ok(meta) = fs::metadata(&config) {
            record(config, meta);
        }
        for &(source, relative, depth, _) in crate::sources::TRANSCRIPTS {
            let root = home.join(relative);
            if disabled.contains(source) || !root.try_exists()? {
                continue;
            }
            for entry in crate::sources::transcripts(&root, source, depth) {
                let entry = entry?;
                let meta = entry.metadata()?;
                record(entry.into_path(), meta);
            }
        }
        if !disabled.contains("antigravity") {
            for install in crate::sources::ANTIGRAVITY_INSTALLS {
                let dir = home.join(".gemini").join(install).join("conversations");
                if !dir.try_exists()? {
                    continue;
                }
                for entry in crate::sources::legacy_archives(&dir)? {
                    let entry = entry?;
                    record(entry.path(), entry.metadata()?);
                }
            }
        }
        if !disabled.contains("zcode") {
            for name in ["db.sqlite", "db.sqlite-wal"] {
                let path = home.join(crate::sources::ZCODE_DIR).join(name);
                match fs::metadata(&path) {
                    Ok(meta) => record(path, meta),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                    Err(e) => return Err(e.into()),
                }
            }
        }
        let changed = self.files != next;
        self.files = next;
        Ok(changed)
    }
}

fn register(
    watcher: &mut RecommendedWatcher,
    home: &Path,
    watched: &mut HashSet<PathBuf>,
) -> Result<bool> {
    let mut added = false;
    watched.retain(|p| p.is_dir());
    let transcripts = crate::sources::TRANSCRIPTS
        .iter()
        .map(|(_, root, _, _)| home.join(root));
    let archives = crate::sources::ANTIGRAVITY_INSTALLS
        .iter()
        .map(|name| home.join(".gemini").join(name).join("conversations"));
    for path in transcripts
        .chain(archives)
        .chain([home.join(crate::sources::ZCODE_DIR)])
    {
        if path.is_dir() && !watched.contains(&path) {
            watcher.watch(&path, RecursiveMode::Recursive)?;
            watched.insert(path);
            added = true;
        }
    }
    Ok(added)
}

fn collect(
    conn: &mut rusqlite::Connection,
    home: &Path,
    full: bool,
    status: &SharedStatus,
) -> Value {
    status.lock().expect("collector status").syncing = true;
    let result = match sync::run(conn, home, full, &|event| {
        status
            .lock()
            .expect("collector status")
            .activity
            .record(event)
    }) {
        Ok(stats) => json!(stats),
        Err(error) => json!({"error": format!("sync failed ({})", sync::failure_kind(&error))}),
    };
    let mut status = status.lock().expect("collector status");
    status.syncing = false;
    status.activity.current = None;
    status.last_sync = result.clone();
    result
}

pub fn run(db: &Path, dir: &Path, home: &Path) -> Result<()> {
    let _owner = lock(dir)?;
    let (sender, receiver): (SyncSender<Task>, Receiver<Task>) = mpsc::sync_channel(16);
    let status = Arc::new(Mutex::new(Status {
        syncing: true,
        ..Default::default()
    }));
    socket(dir, sender.clone(), status.clone())?;
    let mut conn = store::open(db)?;
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if event.is_err()
            || event.is_ok_and(|e| {
                !e.kind.is_access() && e.paths.iter().any(|p| !p.ends_with("db.sqlite-shm"))
            })
        {
            let _ = sender.try_send(Task::Changed);
        }
    })?;
    let mut watched = HashSet::new();
    let mut source_files = SourceFiles::default();
    let data_home = std::env::var_os("SHIYI_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".shiyi"));
    let inbox = crate::inbox::directory(&data_home);
    fs::create_dir_all(&inbox)?;
    let mut next_source_check = Instant::now();
    let mut dirty = true;
    let mut polling = false;
    let mut next_discovery = Instant::now();
    let mut last_sync = Instant::now();
    let mut next_sync = Instant::now();
    loop {
        let now = Instant::now();
        if now >= next_source_check {
            // Keep the previous snapshot on transient enumeration errors and retry next tick.
            dirty |= source_files
                .changed(home, &data_home, &inbox)
                .unwrap_or(true);
            next_source_check = now + Duration::from_secs(2);
        }
        if now >= next_discovery {
            match register(&mut watcher, home, &mut watched) {
                Ok(added) => {
                    dirty |= added;
                    polling = false;
                }
                Err(_) => {
                    if !polling {
                        eprintln!("watch registration failed, polling sources");
                    }
                    polling = true;
                    dirty = true;
                }
            }
            next_discovery = now + Duration::from_secs(if polling { 2 } else { 5 });
        }
        if now.duration_since(last_sync) >= Duration::from_secs(600) {
            dirty = true;
        }
        if dirty && now >= next_sync {
            let last = collect(&mut conn, home, false, &status);
            // Invalid inbox files are retried on replacement or the periodic reconciliation.
            let inbox_failures = last["inbox_errors"].as_array().map_or(0, Vec::len) as u64;
            dirty = last.get("error").is_some()
                || last["failed"].as_u64().unwrap_or(0) > inbox_failures;
            last_sync = Instant::now();
            next_sync = last_sync + Duration::from_secs(if dirty { 5 } else { 1 });
        }
        let wake = if dirty {
            next_discovery.min(next_sync)
        } else {
            next_discovery
        };
        if let Ok(task) = receiver.recv_timeout(
            wake.min(next_source_check)
                .saturating_duration_since(Instant::now()),
        ) {
            match task {
                Task::Changed => dirty = true,
                Task::Request(cmd, client) => {
                    let result = match cmd {
                        b's' | b'f' => collect(&mut conn, home, cmd == b'f', &status),
                        _ => json!({"error":"unknown command"}),
                    };
                    reply(client, &result);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_two_open_codex_logs_appending_without_notifications() -> Result<()> {
        let home = tempfile::tempdir()?;
        let active = home.path().join(".codex/sessions/2026/11/30");
        let archive = home.path().join(".codex/archived_sessions");
        let inbox = home.path().join("inbox");
        fs::create_dir_all(&active)?;
        fs::create_dir(&archive)?;
        let mut a = File::create(active.join("a.jsonl"))?;
        let mut b = File::create(active.join("b.jsonl"))?;
        let mut files = SourceFiles::default();
        assert!(files.changed(home.path(), home.path(), &inbox)?);
        assert!(!files.changed(home.path(), home.path(), &inbox)?);
        a.write_all(b"first")?;
        assert!(files.changed(home.path(), home.path(), &inbox)?);
        b.write_all(b"second")?;
        assert!(files.changed(home.path(), home.path(), &inbox)?);
        fs::rename(active.join("a.jsonl"), archive.join("a.jsonl"))?;
        assert!(files.changed(home.path(), home.path(), &inbox)?);
        assert!(!files.changed(home.path(), home.path(), &inbox)?);
        Ok(())
    }

    #[test]
    fn metadata_checks_each_source_independently_without_watch_events() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let inbox = home.join("inbox");
        let mut files = SourceFiles::default();
        for relative in [
            ".codex/sessions/2026/11/30/a.jsonl",
            ".codex/archived_sessions/a.jsonl",
            ".claude/projects/p/a.jsonl",
            ".gemini/tmp/p/chats/session-a.json",
            ".gemini/antigravity/brain/a/.system_generated/logs/transcript.jsonl",
            ".gemini/antigravity-cli/brain/a/.system_generated/logs/transcript_full.jsonl",
            ".gemini/antigravity-ide/conversations/a.pb",
            ".zcode/cli/db/db.sqlite",
            ".zcode/cli/db/db.sqlite-wal",
        ] {
            let path = home.join(relative);
            fs::create_dir_all(path.parent().unwrap())?;
            let mut file = File::create(&path)?;
            assert!(files.changed(home, home, &inbox)?, "new {relative}");
            file.write_all(b"update")?;
            assert!(files.changed(home, home, &inbox)?, "append {relative}");
            assert!(!files.changed(home, home, &inbox)?, "unchanged {relative}");
            fs::remove_file(path)?;
            assert!(files.changed(home, home, &inbox)?, "removed {relative}");
        }
        fs::write(home.join("sync.json"), r#"{"disabled_sources":["zcode"]}"#)?;
        assert!(files.changed(home, home, &inbox)?);
        fs::write(home.join(".zcode/cli/db/db.sqlite-wal"), "paused")?;
        fs::write(
            home.join(".zcode/cli/db/db.sqlite-shm"),
            "reader bookkeeping",
        )?;
        assert!(!files.changed(home, home, &inbox)?);
        Ok(())
    }

    #[test]
    fn status_replies_during_sync_even_when_worker_queue_is_full() -> Result<()> {
        let dir = tempfile::tempdir_in("/tmp")?;
        let (sender, _receiver) = mpsc::sync_channel(1);
        sender.send(Task::Changed)?;
        let status = Arc::new(Mutex::new(Status {
            syncing: true,
            ..Default::default()
        }));
        socket(dir.path(), sender, status)?;
        let value = request(dir.path(), b'?')?.expect("daemon is running");
        assert_eq!(
            value,
            json!({"running":true,"syncing":true,"last_sync":null})
        );
        Ok(())
    }
}
