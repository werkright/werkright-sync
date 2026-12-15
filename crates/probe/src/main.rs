//! Checks how each hard target answers plain reqwest, wreq with a Chrome TLS fingerprint, and wr-browser.
use anyhow::Result;
use clap::Parser;
use serde::Deserialize;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Parser)]
struct Cli {
    #[arg(long, default_value = "config/private/probe-targets.yml")]
    targets: PathBuf,
    /// reqwest, wreq, chrome (comma separated)
    #[arg(long, default_value = "reqwest,wreq,chrome")]
    modes: String,
    /// Page dumps and the browser profile go here.
    #[arg(long, default_value = "probe-out")]
    out: PathBuf,
    /// HTTP proxy for every mode, e.g. a VPN container.
    #[arg(long)]
    proxy: Option<String>,
}

#[derive(Deserialize)]
struct Target {
    name: String,
    url: String,
    #[serde(default)]
    expect: Option<String>,
}

#[derive(Deserialize)]
struct Targets {
    targets: Vec<Target>,
    #[serde(default)]
    detectors: Vec<Target>,
}

const WALLS: &[(&str, &str)] = &[
    ("_cf_chl_opt", "cloudflare challenge"),
    ("geo-ip-blockage", "cloudflare geo block"),
    ("cf-error-details", "cloudflare block"),
    ("captcha-delivery.com", "datadome"),
    ("px-captcha", "perimeterx"),
    ("_Incapsula_Resource", "imperva"),
    ("awswaf", "aws waf"),
    ("Access Denied", "akamai or waf"),
];

fn verdict(status: u16, body: &str, expect: Option<&str>) -> String {
    if let Some((_, wall)) = WALLS.iter().find(|(m, _)| body.contains(m)) {
        return format!("BLOCKED {status} {wall}");
    }
    if status >= 400 {
        return format!("BLOCKED {status}");
    }
    match expect {
        Some(e) if !body.contains(e) => format!("UNSURE {status} expected text missing, {} bytes", body.len()),
        _ => format!("OK {status}, {} bytes", body.len()),
    }
}

const UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/149.0.0.0 Safari/537.36";

async fn by_reqwest(t: &Target, proxy: Option<&str>) -> String {
    let mut b = reqwest::Client::builder().user_agent(UA).timeout(Duration::from_secs(30));
    if let Some(p) = proxy.and_then(|p| reqwest::Proxy::all(p).ok()) {
        b = b.proxy(p);
    }
    let Ok(c) = b.build() else { return "ERROR client".into() };
    match c.get(&t.url).header("accept-language", "de-DE,de;q=0.9,en;q=0.8").send().await {
        Ok(r) => {
            let s = r.status().as_u16();
            verdict(s, &r.text().await.unwrap_or_default(), t.expect.as_deref())
        }
        Err(e) => format!("ERROR {e}"),
    }
}

async fn by_wreq(t: &Target, proxy: Option<&str>) -> String {
    let mut b = wreq::Client::builder().emulation(wreq_util::Profile::Chrome149).timeout(Duration::from_secs(30));
    if let Some(p) = proxy.and_then(|p| wreq::Proxy::all(p).ok()) {
        b = b.proxy(p);
    }
    let Ok(c) = b.build() else { return "ERROR client".into() };
    match c.get(&t.url).header("accept-language", "de-DE,de;q=0.9,en;q=0.8").send().await {
        Ok(r) => {
            let s = r.status().as_u16();
            verdict(s, &r.text().await.unwrap_or_default(), t.expect.as_deref())
        }
        Err(e) => format!("ERROR {e}"),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let t: Targets = serde_yaml_ng::from_str(&std::fs::read_to_string(&cli.targets)?)?;
    std::fs::create_dir_all(&cli.out)?;
    let modes: Vec<&str> = cli.modes.split(',').map(str::trim).collect();
    let proxy = cli.proxy.as_deref();

    for target in &t.targets {
        if modes.contains(&"reqwest") {
            println!("{:<20} reqwest  {}", target.name, by_reqwest(target, proxy).await);
        }
        if modes.contains(&"wreq") {
            println!("{:<20} wreq     {}", target.name, by_wreq(target, proxy).await);
        }
    }

    if modes.contains(&"chrome") {
        let cfg = wr_browser::Config { profile_dir: cli.out.join("profile"), proxy: cli.proxy.clone(), ..Default::default() };
        let browser = wr_browser::Browser::launch(&cfg).await?;
        for target in t.targets.iter().chain(t.detectors.iter()) {
            match browser.visit(&target.url, Duration::from_secs(90)).await {
                Ok(v) => {
                    std::fs::write(cli.out.join(format!("{}.html", target.name)), &v.html)?;
                    let ok = target.expect.as_deref().is_none_or(|e| v.html.contains(e));
                    println!("{:<20} chrome   {:?} ok={ok} {}s title={:?}", target.name, v.gate, v.secs, v.title.chars().take(50).collect::<String>());
                }
                Err(e) => println!("{:<20} chrome   ERROR {e:#}", target.name),
            }
        }
        browser.close().await?;
    }
    Ok(())
}
