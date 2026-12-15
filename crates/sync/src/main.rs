mod adapters;
mod http;
mod push;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::io::Write;
use std::path::PathBuf;
use wr_core::config::Registry;

#[derive(Parser)]
#[command(about = "Keeps the werkright job database in sync with every source")]
struct Cli {
    /// Public registry config, `private/` below it is read too.
    #[arg(long, env = "WR_CONFIG", default_value = "config")]
    config: PathBuf,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Print the registry as loaded.
    List,
    /// Fetch sources once. Snapshots go to the API when WR_API_URL is set, else to NDJSON.
    Run {
        /// Only these source ids.
        #[arg(long)]
        only: Vec<String>,
        /// Stop after this many scopes (tenants) per source, for trial runs.
        #[arg(long)]
        limit_scopes: Option<usize>,
        /// NDJSON output file, stdout when missing.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).with_writer(std::io::stderr).init();
    let cli = Cli::parse();
    let private = cli.config.join("private");
    let reg = Registry::load(&[cli.config.as_path(), private.as_path()])?;
    match cli.cmd {
        Cmd::List => {
            println!("{} regions, {} groups, {} markets, {} sources", reg.regions.len(), reg.groups.len(), reg.markets.len(), reg.sources.len());
            for s in &reg.sources {
                println!("{:<28} {:<18} legal {:<6} every {:>4} min  {}", s.id, s.kind, s.legal, s.interval_minutes, if s.is_enabled() { "" } else { "disabled" });
            }
        }
        Cmd::Run { only, limit_scopes, out } => {
            let http = http::Http::new()?;
            let push = push::Push::from_env().transpose()?;
            let mut sink: Box<dyn Write> = match (&out, &push) {
                (Some(p), _) => Box::new(std::io::BufWriter::new(std::fs::File::create(p)?)),
                (None, Some(_)) => Box::new(std::io::sink()),
                (None, None) => Box::new(std::io::stdout().lock()),
            };
            let run = adapters::Run { http: &http, config_dir: &cli.config, limit_scopes };
            for src in reg.sources.iter().filter(|s| s.is_enabled() && (only.is_empty() || only.contains(&s.id))) {
                let started = std::time::Instant::now();
                let (mut scopes, mut jobs) = (0usize, 0usize);
                let res = adapters::fetch(src, &run, async |snap| {
                    scopes += 1;
                    jobs += snap.jobs.len();
                    if let Some(p) = &push {
                        let r = p.send(&snap).await?;
                        match &r.rejected {
                            Some(why) => tracing::warn!(source = %src.id, scope = %snap.scope, "rejected: {why}"),
                            None => tracing::debug!(source = %src.id, scope = %snap.scope, created = r.created, changed = r.changed, closed = r.closed, "ingested"),
                        }
                    }
                    if out.is_some() || push.is_none() {
                        serde_json::to_writer(&mut sink, &snap)?;
                        sink.write_all(b"\n")?;
                    }
                    Ok(())
                })
                .await;
                match res {
                    Ok(()) => tracing::info!(source = %src.id, scopes, jobs, secs = started.elapsed().as_secs(), "done"),
                    Err(e) => tracing::error!(source = %src.id, "failed: {e:#}"),
                }
            }
            sink.flush()?;
        }
    }
    Ok(())
}
