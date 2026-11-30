use crate::{store, sync};
use anyhow::{Context, Result, bail};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs::{self, DirBuilder, File},
    io::{Read, Write},
    os::unix::{
        fs::DirBuilderExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, SyncSender},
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
    use std::os::unix::fs::MetadataExt;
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
    stream.write_all(&[command])?;
    let response: Value = serde_json::from_reader(stream)?;
    if let Some(error) = response.get("error") {
        bail!("{error}");
    }
    Ok(Some(response))
}

enum Task {
    Changed,
    Request(u8, UnixStream),
}

fn socket(dir: &Path, queue: SyncSender<Task>) -> Result<()> {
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
                .is_ok()
                && client.read_exact(&mut byte).is_ok()
                && queue.send(Task::Request(byte[0], client)).is_err()
            {
                break;
            }
        }
    });
    Ok(())
}

const ROOTS: &[&str] = &[
    ".codex/sessions",
    ".codex/archived_sessions",
    ".claude/projects",
    ".gemini/tmp",
    ".zcode/cli/db",
    ".gemini/antigravity/brain",
    ".gemini/antigravity-ide/brain",
    ".gemini/antigravity-cli/brain",
    ".gemini/antigravity/conversations",
    ".gemini/antigravity-ide/conversations",
    ".gemini/antigravity-cli/conversations",
];

fn register(
    watcher: &mut RecommendedWatcher,
    home: &Path,
    watched: &mut HashSet<PathBuf>,
) -> Result<bool> {
    let mut added = false;
    watched.retain(|p| p.is_dir());
    for root in ROOTS {
        let path = home.join(root);
        if path.is_dir() && !watched.contains(&path) {
            watcher.watch(&path, RecursiveMode::Recursive)?;
            watched.insert(path);
            added = true;
        }
    }
    Ok(added)
}

fn handle(
    task: Task,
    conn: &mut rusqlite::Connection,
    home: &Path,
    last: &mut Value,
) -> Result<bool> {
    match task {
        Task::Changed => Ok(true),
        Task::Request(cmd, client) => {
            let reply = match cmd {
                b's' | b'f' => {
                    sync::run(conn, home, cmd == b'f').and_then(|s| Ok(serde_json::to_value(s)?))
                }
                b'?' => Ok(json!({"running":true,"last_sync":last})),
                _ => Ok(json!({"error":"unknown command"})),
            }
            .unwrap_or_else(|e| json!({"error":e.to_string()}));
            if cmd == b's' || cmd == b'f' {
                *last = reply.clone();
            }
            client.set_write_timeout(Some(Duration::from_secs(2)))?;
            let _ = serde_json::to_writer(client, &reply);
            Ok(false)
        }
    }
}

pub fn run(db: &Path, dir: &Path, home: &Path) -> Result<()> {
    let _owner = lock(dir)?;
    let mut conn = store::open(db)?;
    let (sender, receiver): (SyncSender<Task>, Receiver<Task>) = mpsc::sync_channel(16);
    socket(dir, sender.clone())?;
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
    let mut dirty = true;
    let mut polling = false;
    let mut next_discovery = Instant::now();
    let mut last = json!(null);
    let mut last_sync = Instant::now();
    let mut next_sync = Instant::now();
    loop {
        let now = Instant::now();
        if now >= next_discovery {
            match register(&mut watcher, home, &mut watched) {
                Ok(added) => {
                    dirty |= added;
                    polling = false;
                }
                Err(e) => {
                    if !polling {
                        eprintln!("watch registration failed, polling sources: {e}");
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
            last = match sync::run(&mut conn, home, false) {
                Ok(s) => json!(s),
                Err(e) => json!({"error":e.to_string()}),
            };
            dirty = last.get("error").is_some() || last["failed"].as_u64().unwrap_or(0) > 0;
            last_sync = Instant::now();
            next_sync = last_sync + Duration::from_secs(if dirty { 5 } else { 1 });
        }
        let wake = if dirty {
            next_discovery.min(next_sync)
        } else {
            next_discovery
        };
        if let Ok(task) = receiver.recv_timeout(wake.saturating_duration_since(Instant::now())) {
            dirty |= handle(task, &mut conn, home, &mut last)?;
        }
    }
}
