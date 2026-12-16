mod adapters;
mod flow;
mod http;
mod push;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::io::Write;
use std::path::PathBuf;
use werkright_core::config::Registry;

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
    /// Run one site flow from werkright-sites with werkright's job rules, records as NDJSON.
    Flow {
        /// The site manifest, for example ../werkright-sites/sites/greenhouse.io/site.yml.
        site: PathBuf,
        #[arg(long, default_value = "collect")]
        flow: String,
        /// Tenants file instead of the manifest's.
        #[arg(long)]
        tenants: Option<PathBuf>,
        /// Only the first N tenants.
        #[arg(long)]
        limit: Option<usize>,
        /// Inputs as JSON, for example {"max_pages":2,"since":"2026-12-16T00:00:00Z"}.
        #[arg(long)]
        input: Option<String>,
        /// Records of an earlier run, their ids count as stored.
        #[arg(long)]
        known: Option<PathBuf>,
        #[arg(long)]
        out: Option<PathBuf>,
        /// One journal per run goes here.
        #[arg(long)]
        journal: Option<PathBuf>,
        /// Replay a journal offline.
        #[arg(long)]
        replay: Option<PathBuf>,
    },
    /// Run forever: every source on its own task, re-run after its `interval_minutes`. Needs WR_API_URL.
    Daemon,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info,chromey=error".into())).with_writer(std::io::stderr).init();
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
        Cmd::Daemon => daemon(reg, cli.config).await?,
        Cmd::Flow { site, flow, tenants, limit, input, known, out, journal, replay } => {
            let opts = sitedriver::runner::RunOptions { site, flow, tenants, limit, input, known, out, journal, replay };
            let browser: std::rc::Rc<dyn sitedriver::runtime::Browser> = std::rc::Rc::new(sitedriver::chrome::Chrome::default());
            let summary = sitedriver::runner::run(&opts, std::rc::Rc::new(flow::JobRules), Some(browser)).await?;
            if summary.failed > 0 {
                std::process::exit(1);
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

/// Each source runs in its own task, so a slow ATS sweep never delays a fast board. The work is I/O bound,
/// so all tasks share one thread in a LocalSet, which also spares the snapshot callback a `Send` bound.
async fn daemon(reg: Registry, config_dir: PathBuf) -> Result<()> {
    let push = std::rc::Rc::new(push::Push::from_env().ok_or_else(|| anyhow::anyhow!("daemon needs WR_API_URL"))??);
    let http = http::Http::new()?;
    let config_dir = std::rc::Rc::new(config_dir);
    let local = tokio::task::LocalSet::new();
    for src in reg.sources.into_iter().filter(|s| s.is_enabled()) {
        let (push, http, config_dir) = (push.clone(), http.clone(), config_dir.clone());
        local.spawn_local(async move {
            loop {
                let started = std::time::Instant::now();
                let run = adapters::Run { http: &http, config_dir: &config_dir, limit_scopes: None };
                let (mut scopes, mut jobs, mut rejected) = (0usize, 0usize, 0usize);
                let res = adapters::fetch(&src, &run, async |snap| {
                    scopes += 1;
                    jobs += snap.jobs.len();
                    match push.send(&snap).await {
                        Ok(r) if r.rejected.is_some() => rejected += 1,
                        Ok(_) => {}
                        Err(e) => tracing::warn!(source = %src.id, scope = %snap.scope, "push failed: {e:#}"),
                    }
                    Ok(())
                })
                .await;
                match res {
                    Ok(()) => tracing::info!(source = %src.id, scopes, jobs, rejected, secs = started.elapsed().as_secs(), "done"),
                    Err(e) => tracing::error!(source = %src.id, "failed: {e:#}"),
                }
                let wait = std::time::Duration::from_secs(src.interval_minutes as u64 * 60).saturating_sub(started.elapsed());
                tokio::time::sleep(wait.max(std::time::Duration::from_secs(60))).await;
            }
        });
    }
    local.await;
    Ok(())
}
