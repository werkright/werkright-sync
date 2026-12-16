use super::util::{at, date, decode, iso, pay, plain, s, tag, workplace};
use crate::http::Http;
use anyhow::Result;
use serde_json::Value;
use werkright_core::job::RawJob;

pub struct Tenant {
    pub slug: String,
    pub name: String,
}

/// None means the board is gone, an empty list means it exists without open jobs.
pub async fn fetch(ats: &str, http: &Http, t: &Tenant) -> Result<Option<Vec<RawJob>>> {
    match ats {
        "greenhouse" => greenhouse(http, t).await,
        "lever" => lever(http, t).await,
        "ashby" => ashby(http, t).await,
        "recruitee" => recruitee(http, t).await,
        "workable" => workable(http, t).await,
        "personio" => personio(http, t).await,
        "teamtailor" => teamtailor(http, t).await,
        other => anyhow::bail!("no adapter for ats {other}"),
    }
}

fn base(t: &Tenant, id: String, url: String, title: String) -> RawJob {
    RawJob { external_id: format!("{}:{id}", t.slug), url, title, company: Some(t.name.clone()), ..Default::default() }
}

fn list<'a>(v: &'a Value, key: &str) -> Option<&'a Vec<Value>> {
    v.get(key).and_then(|x| x.as_array())
}

async fn greenhouse(http: &Http, t: &Tenant) -> Result<Option<Vec<RawJob>>> {
    let Some(d) = http.json(&format!("https://boards-api.greenhouse.io/v1/boards/{}/jobs?content=true", t.slug)).await? else { return Ok(None) };
    let Some(jobs) = list(&d, "jobs") else { return Ok(None) };
    Ok(Some(jobs.iter().map(|j| {
        let mut r = base(t, s(&j["id"]).unwrap_or_default(), s(&j["absolute_url"]).unwrap_or_default(), s(&j["title"]).unwrap_or_default());
        r.locations = s(at(j, &["location", "name"])).into_iter().collect();
        r.posted_at = date(&j["first_published"]).or_else(|| date(&j["updated_at"]));
        r.description = s(&j["content"]).map(|c| plain(&c));
        r
    }).collect()))
}

async fn lever(http: &Http, t: &Tenant) -> Result<Option<Vec<RawJob>>> {
    let mut d = http.json(&format!("https://api.lever.co/v0/postings/{}?mode=json", t.slug)).await?;
    if d.as_ref().and_then(|x| x.as_array()).is_none_or(|a| a.is_empty()) {
        if let Some(eu) = http.json(&format!("https://api.eu.lever.co/v0/postings/{}?mode=json", t.slug)).await? {
            d = Some(eu);
        }
    }
    let Some(jobs) = d.as_ref().and_then(|x| x.as_array()) else { return Ok(None) };
    Ok(Some(jobs.iter().map(|j| {
        let mut r = base(t, s(&j["id"]).unwrap_or_default(), s(&j["hostedUrl"]).unwrap_or_default(), s(&j["text"]).unwrap_or_default());
        r.locations = at(j, &["categories", "allLocations"]).as_array().map(|a| a.iter().filter_map(s).collect()).unwrap_or_default();
        r.countries = s(&j["country"]).and_then(|c| iso(&c)).into_iter().collect();
        r.workplace = s(&j["workplaceType"]).map(|w| w.to_lowercase());
        r.employment_type = s(at(j, &["categories", "commitment"]));
        r.posted_at = date(&j["createdAt"]);
        let sal = &j["salaryRange"];
        r.pay = pay(&sal["min"], &sal["max"], &sal["currency"], &s(&sal["interval"]).unwrap_or_default());
        r.description = Some([s(&j["descriptionPlain"]).unwrap_or_default(), s(&j["additionalPlain"]).unwrap_or_default()].join("\n\n").trim().to_string());
        r
    }).collect()))
}

async fn ashby(http: &Http, t: &Tenant) -> Result<Option<Vec<RawJob>>> {
    let Some(d) = http.json(&format!("https://api.ashbyhq.com/posting-api/job-board/{}?includeCompensation=true", t.slug)).await? else { return Ok(None) };
    let Some(jobs) = list(&d, "jobs") else { return Ok(None) };
    Ok(Some(jobs.iter().map(|j| {
        let mut r = base(t, s(&j["id"]).unwrap_or_default(), s(&j["jobUrl"]).unwrap_or_default(), s(&j["title"]).unwrap_or_default());
        r.locations = s(&j["location"]).into_iter().collect();
        r.countries = s(at(j, &["address", "postalAddress", "addressCountry"])).and_then(|c| iso(&c)).into_iter().collect();
        r.workplace = s(&j["workplaceType"]).map(|w| w.to_lowercase());
        r.employment_type = s(&j["employmentType"]);
        r.posted_at = date(&j["publishedAt"]);
        r.pay_text = s(at(j, &["compensation", "scrapeableCompensationSalarySummary"]));
        if let Some(c) = at(j, &["compensation", "summaryComponents"]).as_array().and_then(|a| a.iter().find(|c| c["compensationType"] == "Salary")) {
            r.pay = pay(&c["minValue"], &c["maxValue"], &c["currencyCode"], &s(&c["interval"]).unwrap_or_default());
        }
        r.description = s(&j["descriptionPlain"]);
        r
    }).collect()))
}

async fn recruitee(http: &Http, t: &Tenant) -> Result<Option<Vec<RawJob>>> {
    let Some(d) = http.json(&format!("https://{}.recruitee.com/api/offers", t.slug)).await? else { return Ok(None) };
    let Some(offers) = list(&d, "offers") else { return Ok(None) };
    Ok(Some(offers.iter().map(|o| {
        let mut r = base(t, s(&o["id"]).unwrap_or_default(), s(&o["careers_url"]).unwrap_or_default(), s(&o["title"]).unwrap_or_default());
        if let Some(c) = s(&o["company_name"]) {
            r.company = Some(c);
        }
        r.locations = o["locations"].as_array().map(|a| a.iter().filter_map(|l| s(&l["name"])).collect()).unwrap_or_default();
        r.countries = o["locations"].as_array().map(|a| a.iter().filter_map(|l| s(&l["country_code"]).map(|c| c.to_uppercase())).collect()).unwrap_or_default();
        r.workplace = workplace(o["remote"].as_bool(), o["hybrid"].as_bool(), o["on_site"].as_bool());
        r.employment_type = s(&o["employment_type_code"]);
        r.posted_at = date(&o["published_at"]);
        let sal = &o["salary"];
        r.pay = pay(&sal["min"], &sal["max"], &sal["currency"], &s(&sal["period"]).unwrap_or_default());
        r.description = Some(plain(&format!("{}<p>{}", s(&o["description"]).unwrap_or_default(), s(&o["requirements"]).unwrap_or_default())));
        r
    }).collect()))
}

async fn workable(http: &Http, t: &Tenant) -> Result<Option<Vec<RawJob>>> {
    let Some(d) = http.json(&format!("https://apply.workable.com/api/v1/widget/accounts/{}?details=true", t.slug)).await? else { return Ok(None) };
    let Some(jobs) = list(&d, "jobs") else { return Ok(None) };
    let company = s(&d["name"]);
    Ok(Some(jobs.iter().map(|j| {
        let code = s(&j["shortcode"]).unwrap_or_default();
        let url = s(&j["url"]).unwrap_or_else(|| format!("https://apply.workable.com/{}/j/{code}/", t.slug));
        let mut r = base(t, code, url, s(&j["title"]).unwrap_or_default());
        if company.is_some() {
            r.company = company.clone();
        }
        r.locations = j["locations"].as_array().map(|a| a.iter().map(|l| [s(&l["city"]), s(&l["country"])].into_iter().flatten().collect::<Vec<_>>().join(", ")).collect()).unwrap_or_default();
        r.countries = j["locations"].as_array().map(|a| a.iter().filter_map(|l| s(&l["countryCode"]).and_then(|c| iso(&c))).collect()).unwrap_or_default();
        r.workplace = workplace(j["telecommuting"].as_bool(), None, None);
        r.employment_type = s(&j["employment_type"]);
        r.posted_at = date(&j["published_on"]);
        r.description = s(&j["description"]).map(|c| plain(&c));
        r
    }).collect()))
}

async fn personio(http: &Http, t: &Tenant) -> Result<Option<Vec<RawJob>>> {
    let Some(xml) = http.text(&format!("https://{}.jobs.personio.de/xml", t.slug)).await? else { return Ok(None) };
    if !xml.contains("<workzag-jobs") {
        return Ok(None);
    }
    Ok(Some(xml.split("<position>").skip(1).map(|p| {
        let id = tag(p, "id");
        let mut r = base(t, id.clone(), format!("https://{}.jobs.personio.de/job/{id}", t.slug), decode(&tag(p, "name")));
        let sub = decode(&tag(p, "subcompany"));
        if !sub.is_empty() {
            r.company = Some(sub);
        }
        let mut locs = vec![decode(&tag(p, "office"))];
        let extra = tag(p, "additionalOffices");
        locs.extend(extra.split("<office>").skip(1).map(|o| decode(o.split("</office>").next().unwrap_or("").trim())));
        r.locations = locs.into_iter().filter(|l| !l.is_empty()).collect();
        r.employment_type = Some(tag(p, "employmentType")).filter(|x| !x.is_empty());
        r.posted_at = date(&Value::String(tag(p, "createdAt")));
        let desc: Vec<String> = p.split("<value>").skip(1).map(|v| v.split("</value>").next().unwrap_or("").to_string()).collect();
        r.description = Some(plain(&desc.join("<p>").replace("<![CDATA[", "").replace("]]>", "")));
        r
    }).collect()))
}

async fn teamtailor(http: &Http, t: &Tenant) -> Result<Option<Vec<RawJob>>> {
    let mut out = Vec::new();
    for offset in (0..1000).step_by(100) {
        let url = if offset == 0 { format!("https://{}.teamtailor.com/jobs.rss", t.slug) } else { format!("https://{}.teamtailor.com/jobs.rss?offset={offset}", t.slug) };
        let Some(xml) = http.text(&url).await? else { return Ok(if offset == 0 { None } else { Some(out) }) };
        if !xml.contains("<rss") {
            return Ok(if offset == 0 { None } else { Some(out) });
        }
        let mut parts = xml.split("<item>");
        let company = decode(&tag(parts.next().unwrap_or(""), "title"));
        let items: Vec<&str> = parts.collect();
        for it in &items {
            let link = tag(it, "link");
            let id = link.split("/jobs/").nth(1).and_then(|x| x.split('-').next()).unwrap_or(&link).to_string();
            let mut r = base(t, id, link.clone(), decode(&tag(it, "title")));
            if !company.is_empty() {
                r.company = Some(company.clone());
            }
            let locs: Vec<&str> = it.split("<tt:location>").skip(1).collect();
            r.locations = locs.iter().map(|l| decode(&tag(l, "tt:name"))).filter(|x| !x.is_empty()).collect();
            r.countries = locs.iter().filter_map(|l| iso(&decode(&tag(l, "tt:country")))).collect();
            r.workplace = match tag(it, "remoteStatus").as_str() {
                "fully" => Some("remote".into()),
                "hybrid" => Some("hybrid".into()),
                "none" => Some("onsite".into()),
                _ => None,
            };
            r.posted_at = date(&Value::String(tag(it, "pubDate")));
            r.description = Some(plain(&tag(it, "description")));
            out.push(r);
        }
        if items.len() < 100 {
            break;
        }
    }
    Ok(Some(out))
}
