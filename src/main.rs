mod grammar;
mod indexer;
mod memory;
mod runtime;

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(version, about = "Offline, citation-locked code lookup")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Build a repository's SQLite and Tantivy indexes.
    Index { repo_path: PathBuf },
    /// Ask a question using a local GGUF model and an existing index.
    Ask {
        question: String,
        #[arg(long, value_name = "GGUF_PATH")]
        model: PathBuf,
        #[arg(long, value_name = "PATH", default_value = ".")]
        repo: PathBuf,
    },
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Index { repo_path } => {
            let count = indexer::index_repo(&repo_path)?;
            println!("Indexed {count} symbols");
        }
        Command::Ask {
            question,
            model,
            repo,
        } => {
            let memory = memory::Memory::open(&repo)?;
            let answer = runtime::ask(&memory, &question, &model)?;
            println!("{}", answer.text);
            let durations = answer
                .lookup_times
                .iter()
                .map(|time| time.as_secs_f64() * 1000.0);
            let count = answer.lookup_times.len();
            let total = durations.clone().sum::<f64>();
            let max = durations.fold(0.0, f64::max);
            eprintln!("lookups={count} total_ms={total:.3} max_ms={max:.3}");
        }
    }
    Ok(())
}
