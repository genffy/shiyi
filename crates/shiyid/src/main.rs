mod activity;
mod backup;
mod codex;
mod daemon;
mod gemini;
mod inbox;
mod model;
mod sources;
mod store;
mod sync;
mod transcripts;
mod zcode;

use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand};
use std::{env, path::PathBuf};
#[derive(Parser)]
#[command(version, about = "Native ShiYi session collector")]
struct Cli {
    #[arg(long, global = true, env = "SHIYI_DB")]
    db: Option<PathBuf>,
    /// Home directory containing the agent stores.
    #[arg(long, global = true)]
    source_home: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Import changed local agent sessions.
    Sync {
        #[arg(long)]
        full: bool,
    },
    /// Watch local sessions until stopped.
    Watch {
        #[arg(long, hide = true)]
        parent_stdin: bool,
    },
    /// Query the database's active collector.
    Status,
    /// Read the live activity snapshot.
    Activity,
}
fn main() -> Result<()> {
    let cli = Cli::parse();
    let home = env::home_dir().context("missing home directory")?;
    let db = std::path::absolute(cli.db.unwrap_or_else(|| {
        env::var_os("SHIYI_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".shiyi"))
            .join("shiyi.db")
    }))?;
    let home = cli.source_home.unwrap_or(home).canonicalize()?;
    let dir = daemon::directory(&db)?;
    match cli.command {
        Command::Watch { parent_stdin } => {
            if parent_stdin {
                std::thread::spawn(|| {
                    let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
                    std::process::exit(0)
                });
            }
            daemon::run(&db, &dir, &home)
        }
        cmd @ (Command::Status | Command::Activity) => {
            println!(
                "{}",
                daemon::request(
                    &dir,
                    if matches!(cmd, Command::Activity) {
                        b'm'
                    } else {
                        b'?'
                    }
                )?
                .unwrap_or_else(|| serde_json::json!({"running":false}))
            );
            Ok(())
        }
        Command::Sync { full } => {
            let stats = if let Some(v) = daemon::request(&dir, if full { b'f' } else { b's' })? {
                v
            } else {
                let _lock = daemon::lock(&dir)?;
                serde_json::to_value(sync::run(&mut store::open(&db)?, &home, full, &|_| {})?)?
            };
            println!("{stats}");
            if let Some(errors) = stats["inbox_errors"].as_array() {
                for error in errors.iter().filter_map(|e| e.as_str()) {
                    eprintln!("inbox: {error}");
                }
            }
            ensure!(
                stats["failed"].as_u64() == Some(0),
                "some sources could not be synced"
            );
            Ok(())
        }
    }
}
