use chrono::{DateTime, Utc};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;
use werkright_core::job::Pay;

pub fn s(v: &Value) -> Option<String> {
    match v {
        Value::String(x) if !x.trim().is_empty() => Some(x.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub fn at<'a>(v: &'a Value, path: &[&str]) -> &'a Value {
    let mut cur = v;
    for p in path {
        cur = cur.get(*p).unwrap_or(&Value::Null);
    }
    cur
}

pub fn date(v: &Value) -> Option<DateTime<Utc>> {
    match v {
        Value::Number(n) => {
            let x = n.as_i64()?;
            // Lever sends milliseconds, Arbeitnow seconds.
            if x > 10_000_000_000 { DateTime::from_timestamp_millis(x) } else { DateTime::from_timestamp(x, 0) }
        }
        Value::String(x) => DateTime::parse_from_rfc3339(x)
            .or_else(|_| DateTime::parse_from_rfc2822(x))
            .map(|d| d.with_timezone(&Utc))
            .ok()
            .or_else(|| chrono::NaiveDate::parse_from_str(x.get(..10)?, "%Y-%m-%d").ok()?.and_hms_opt(0, 0, 0).map(|d| d.and_utc())),
        _ => None,
    }
}

static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)<[^>]*>").unwrap());
static WS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());

pub fn decode(x: &str) -> String {
    x.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&nbsp;", " ")
}

/// Descriptions often arrive entity encoded html, so decode before and after stripping tags.
pub fn plain(html: &str) -> String {
    let once = decode(html);
    WS.replace_all(&decode(&TAG.replace_all(&once, " ")), " ").trim().to_string()
}

/// First `<name>` element of an xml fragment, CDATA unwrapped.
pub fn tag(xml: &str, name: &str) -> String {
    let open = format!("<{name}>");
    let close = format!("</{name}>");
    let Some(i) = xml.find(&open) else { return String::new() };
    let rest = &xml[i + open.len()..];
    let Some(j) = rest.find(&close) else { return String::new() };
    let v = rest[..j].trim();
    v.strip_prefix("<![CDATA[").and_then(|x| x.strip_suffix("]]>")).unwrap_or(v).trim().to_string()
}

pub fn iso(country: &str) -> Option<String> {
    let v = country.trim();
    if v.len() == 2 && v.chars().all(|c| c.is_ascii_alphabetic()) {
        return Some(v.to_uppercase());
    }
    let code = match v.to_lowercase().as_str() {
        "germany" | "deutschland" => "DE",
        "austria" | "österreich" => "AT",
        "switzerland" | "schweiz" | "suisse" => "CH",
        "liechtenstein" => "LI",
        "netherlands" | "the netherlands" => "NL",
        "belgium" => "BE",
        "luxembourg" => "LU",
        "france" => "FR",
        "italy" => "IT",
        "spain" => "ES",
        "portugal" => "PT",
        "ireland" => "IE",
        "united kingdom" | "uk" => "GB",
        "poland" => "PL",
        "czechia" | "czech republic" => "CZ",
        "sweden" => "SE",
        "denmark" => "DK",
        "norway" => "NO",
        "finland" => "FI",
        "united states" | "usa" | "united states of america" => "US",
        _ => return None,
    };
    Some(code.into())
}

pub fn workplace(remote: Option<bool>, hybrid: Option<bool>, onsite: Option<bool>) -> Option<String> {
    if hybrid == Some(true) {
        Some("hybrid".into())
    } else if remote == Some(true) {
        Some("remote".into())
    } else if onsite == Some(true) {
        Some("onsite".into())
    } else {
        None
    }
}

pub fn pay(min: &Value, max: &Value, currency: &Value, period: &str) -> Option<Pay> {
    let num = |v: &Value| v.as_f64().or_else(|| v.as_str().and_then(|x| x.parse().ok())).filter(|x| *x > 0.0);
    let (lo, hi) = (num(min), num(max));
    if lo.is_none() && hi.is_none() {
        return None;
    }
    let p = period.to_lowercase();
    let period = ["hour", "day", "week", "month", "year"].into_iter().find(|k| p.contains(k) || (*k == "year" && p.contains("annual")));
    Some(Pay { min: lo, max: hi, currency: s(currency).map(|c| c.to_uppercase()), period: period.map(String::from) })
}
