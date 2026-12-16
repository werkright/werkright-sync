use super::util::{date, iso, plain, s};
use crate::http::Http;
use anyhow::Result;
use werkright_core::job::RawJob;

/// The public board API pages through every open job, newest first, 100 per page.
pub async fn fetch(http: &Http, max_pages: u32) -> Result<Vec<RawJob>> {
    let mut out = Vec::new();
    for page in 1..=max_pages {
        let Some(d) = http.json(&format!("https://www.arbeitnow.com/api/job-board-api?page={page}")).await? else { break };
        let Some(jobs) = d["data"].as_array() else { break };
        if jobs.is_empty() {
            break;
        }
        for j in jobs {
            let remote = j["remote"].as_bool() == Some(true);
            out.push(RawJob {
                external_id: s(&j["slug"]).unwrap_or_default(),
                url: s(&j["url"]).unwrap_or_default(),
                title: s(&j["title"]).unwrap_or_default(),
                company: s(&j["company_name"]),
                // Arbeitnow lists jobs from all of Europe and often names only the city, so a country is only
                // set when the location states one. Places get resolved properly in enrichment.
                countries: s(&j["location"]).and_then(|l| l.rsplit(',').next().and_then(|c| iso(c))).into_iter().collect(),
                locations: s(&j["location"]).into_iter().collect(),
                workplace: remote.then(|| "remote".into()),
                employment_type: j["job_types"].as_array().map(|a| a.iter().filter_map(s).collect::<Vec<_>>().join(", ")).filter(|x| !x.is_empty()),
                posted_at: date(&j["created_at"]),
                description: s(&j["description"]).map(|c| plain(&c)),
                ..Default::default()
            });
        }
        if d["links"]["next"].is_null() {
            break;
        }
    }
    Ok(out)
}
