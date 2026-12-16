//! Runs a site flow from werkright-sites with werkright's job rules, the way collection will run it.

use sitedriver::runtime::Records;
use serde_json::Value;

pub struct JobRules;

impl Records for JobRules {
    fn normalize(&self, kind: &str, record: Value) -> Result<Value, String> {
        if kind != "job" {
            return Err(format!("werkright collects job records, not {kind}"));
        }
        let (record, unknown) = werkright_core::records::job(record);
        if !unknown.is_empty() {
            tracing::warn!(?unknown, "employment_type words not understood, dropped");
        }
        Ok(record)
    }
}
