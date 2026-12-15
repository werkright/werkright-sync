use anyhow::{Result, bail};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const UA: &str = "werkright-sync/0.1 (+https://github.com/werkright/werkright-sync)";
const GAP: Duration = Duration::from_millis(1500);

/// One shared client. Requests to the same host family keep a polite gap, different families run in parallel.
#[derive(Clone)]
pub struct Http {
    client: reqwest::Client,
    next: Arc<Mutex<HashMap<String, Instant>>>,
}

pub enum Body {
    Gone,
    Text(String),
}

/// Personio, Recruitee and Teamtailor throttle across all tenant subdomains, so the gap applies per ATS, not per host.
fn family(host: &str) -> String {
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() >= 2 {
        let tail = &parts[parts.len() - 2..];
        if tail[0] == "personio" {
            return "personio".into();
        }
        return tail.join(".");
    }
    host.to_string()
}

impl Http {
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(UA)
            .timeout(Duration::from_secs(30))
            .gzip(true)
            .build()?;
        Ok(Self { client, next: Arc::new(Mutex::new(HashMap::new())) })
    }

    async fn wait_turn(&self, url: &str) {
        let host = reqwest::Url::parse(url).ok().and_then(|u| u.host_str().map(family)).unwrap_or_default();
        let wait = {
            let mut next = self.next.lock().await;
            let now = Instant::now();
            let at = next.get(&host).copied().unwrap_or(now).max(now);
            next.insert(host, at + GAP);
            at - now
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }

    /// 404 and 410 mean the board does not exist any more, which is not an error.
    pub async fn get(&self, url: &str) -> Result<Body> {
        for attempt in 0..4u64 {
            self.wait_turn(url).await;
            let r = self.client.get(url).header("accept-language", "de,en").send().await?;
            let status = r.status().as_u16();
            if status == 404 || status == 410 {
                return Ok(Body::Gone);
            }
            if status == 429 {
                let after = r.headers().get("retry-after").and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
                tokio::time::sleep(Duration::from_secs(after.unwrap_or(15 * (attempt + 1)).min(120))).await;
                continue;
            }
            if !r.status().is_success() {
                bail!("{status} {url}");
            }
            return Ok(Body::Text(r.text().await?));
        }
        bail!("429 kept coming {url}")
    }

    pub async fn json(&self, url: &str) -> Result<Option<serde_json::Value>> {
        match self.get(url).await? {
            Body::Gone => Ok(None),
            Body::Text(t) => {
                let t = t.trim_start();
                if !t.starts_with('{') && !t.starts_with('[') {
                    return Ok(None);
                }
                Ok(Some(serde_json::from_str(t)?))
            }
        }
    }

    pub async fn text(&self, url: &str) -> Result<Option<String>> {
        Ok(match self.get(url).await? {
            Body::Gone => None,
            Body::Text(t) => Some(t),
        })
    }
}
