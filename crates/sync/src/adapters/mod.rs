mod arbeitnow;
mod ats;
mod util;

use crate::http::Http;
use anyhow::{Context, Result, bail};
use chrono::Utc;
use std::path::Path;
use werkright_core::config::Source;
use werkright_core::job::Snapshot;

pub struct Run<'a> {
    pub http: &'a Http,
    pub config_dir: &'a Path,
    pub limit_scopes: Option<usize>,
}

pub async fn fetch(src: &Source, run: &Run<'_>, mut emit: impl AsyncFnMut(Snapshot) -> Result<()>) -> Result<()> {
    let now = Utc::now;
    match src.kind.as_str() {
        "arbeitnow" => {
            let pages = src.params.get("max_pages").and_then(|v| v.as_u64()).unwrap_or(200) as u32;
            let jobs = arbeitnow::fetch(run.http, pages).await?;
            emit(Snapshot { source: src.meta(), scope: "all".into(), fetched_at: now(), gone: false, jobs }).await
        }
        kind if kind.starts_with("ats-") => {
            let ats_name = &kind[4..];
            for t in tenants(src, run.config_dir, ats_name)?.into_iter().take(run.limit_scopes.unwrap_or(usize::MAX)) {
                match ats::fetch(ats_name, run.http, &t).await {
                    Ok(Some(jobs)) => emit(Snapshot { source: src.meta(), scope: t.slug.clone(), fetched_at: now(), gone: false, jobs }).await?,
                    Ok(None) => emit(Snapshot { source: src.meta(), scope: t.slug.clone(), fetched_at: now(), gone: true, jobs: vec![] }).await?,
                    Err(e) => tracing::warn!(source = %src.id, tenant = %t.slug, "fetch failed: {e:#}"),
                }
            }
            Ok(())
        }
        other => bail!("unknown adapter type {other} for source {}", src.id),
    }
}

/// Tenants come from the company index file named in the source (`tenants: companies.json`).
fn tenants(src: &Source, dir: &Path, ats_name: &str) -> Result<Vec<ats::Tenant>> {
    let file = src.param_str("tenants").unwrap_or("companies.json");
    let path = dir.join(file);
    let data: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).with_context(|| path.display().to_string())?)?;
    let countries: Vec<String> = src.params.get("countries").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
    Ok(data["companies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["ats"] == ats_name)
        .filter(|c| countries.is_empty() || c["country"].as_str().is_some_and(|x| countries.iter().any(|k| k == x)))
        .filter_map(|c| Some(ats::Tenant { slug: c["slug"].as_str()?.to_string(), name: c["name"].as_str().unwrap_or("").to_string() }))
        .collect())
}
