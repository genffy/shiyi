use anyhow::{Context, Result, ensure};
use std::{
    fs, io,
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::Path,
    time::UNIX_EPOCH,
};
use tempfile::NamedTempFile;

pub fn legacy(home: &Path, destination: &Path) -> Result<usize> {
    let mut copied = 0;
    for install in ["antigravity", "antigravity-cli", "antigravity-ide"] {
        let dir = home.join(".gemini").join(install).join("conversations");
        if !dir.try_exists()? {
            continue;
        }
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if !entry.file_type()?.is_file() || path.extension().is_none_or(|s| s != "pb") {
                continue;
            }
            let mut source = fs::File::open(&path)?;
            let before = source.metadata()?;
            if before.len() == 0 {
                continue;
            }
            let dir = destination
                .join(install)
                .join(path.file_stem().context("missing session id")?);
            let nanos = before.modified()?.duration_since(UNIX_EPOCH)?.as_nanos();
            let dest = dir.join(format!("{nanos}-{}.pb", before.len()));
            if dest.try_exists()? {
                continue;
            }
            fs::DirBuilder::new()
                .mode(0o700)
                .recursive(true)
                .create(&dir)?;
            let mut temp = NamedTempFile::new_in(&dir)?;
            let len = io::copy(&mut source, temp.as_file_mut())?;
            let after = fs::metadata(&path)?;
            ensure!(
                len == before.len()
                    && before.ino() == after.ino()
                    && before.modified()? == after.modified()?,
                "archive changed during copy"
            );
            temp.as_file().sync_all()?;
            temp.persist(dest)?;
            copied += 1;
        }
    }
    Ok(copied)
}
