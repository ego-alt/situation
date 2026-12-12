//! Countries whose internet has dropped, from Georgia Tech's IODA: by routing (BGP) or by
//! addresses answering probes (the network telescope's count swings too much to go on).

use std::collections::HashMap;

use chrono::{Duration, TimeZone, Utc};
use serde_json::{Value, json};

use crate::engine::model::Time;
use crate::sources::endpoints::IODA_ALERTS;
use crate::support::failure::{Failure, Fields, bad, s};
use crate::support::http;

/// An outage: reachability at least this much under its usual level...
const OUTAGE_DROP: f64 = 0.10;
/// ...in an alert at most this old.
fn outage_span() -> Duration {
    Duration::hours(12)
}

pub(super) fn read(now: Time) -> Result<(), Failure> {
    let from = (now - outage_span()).timestamp().to_string();
    let until = now.timestamp().to_string();
    let v = http::get_with(IODA_ALERTS.url, &[("from", from), ("until", until), ("entityType", "country".into())], 45)?.json()?;
    super::STATE.write().unwrap().outages = outages(&v, now)?;
    Ok(())
}

/// Countries whose internet is down: by routing (BGP) or by addresses answering probes
/// (the network telescope's count swings too much to go on), the latest alert of either still
/// below normal by OUTAGE_DROP or more; the bigger drop kept.
fn outages(v: &Value, now: Time) -> Result<Vec<Value>, Failure> {
    let mut latest: HashMap<(String, String), &Value> = HashMap::new();
    for a in v.at("data")?.as_array().ok_or_else(|| bad("data isn't a list"))? {
        let source = s(a, "datasource");
        if source != "bgp" && source != "ping-slash24" {
            continue;
        }
        let code = s(a.at("entity")?, "code").to_string();
        let time = a.get("time").and_then(Value::as_i64).unwrap_or(0);
        let key = (code, source.to_string());
        if latest.get(&key).is_none_or(|b| b.get("time").and_then(Value::as_i64).unwrap_or(0) < time) {
            latest.insert(key, a);
        }
    }
    let mut by_country: HashMap<String, Value> = HashMap::new();
    for ((code, source), a) in latest {
        let (value, usual) = (a.get("value").and_then(Value::as_f64).unwrap_or(0.0), a.get("historyValue").and_then(Value::as_f64).unwrap_or(0.0));
        if s(a, "level") == "normal" || usual <= 0.0 {
            continue;
        }
        let drop = 1.0 - value / usual;
        let time = a.get("time").and_then(Value::as_i64).unwrap_or(0);
        if drop < OUTAGE_DROP || now.timestamp() - time > outage_span().num_seconds() {
            continue;
        }
        let since = Utc.timestamp_opt(time, 0).single().map(|t| t.to_rfc3339());
        let name = s(a.at("entity")?, "name").to_string();
        let better = by_country.get(&code).is_none_or(|b| b["drop"].as_f64().unwrap_or(0.0) < drop);
        if better {
            by_country.insert(code.clone(), json!({"iso": code, "name": name, "drop": (drop * 100.0).round() / 100.0, "by": source, "since": since}));
        }
    }
    let mut out: Vec<Value> = by_country.into_values().collect();
    out.sort_by(|a, b| b["drop"].as_f64().partial_cmp(&a["drop"].as_f64()).unwrap_or(std::cmp::Ordering::Equal));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> Time {
        chrono::DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&chrono::Utc)
    }

    #[test]
    fn an_outage_is_a_real_drop_by_routing_or_probes_not_the_telescope() {
        let now = at("2026-12-12T10:00:00Z");
        let t = now.timestamp() - 3600;
        let alert = |code: &str, source: &str, value: f64, usual: f64, level: &str| {
            json!({"datasource": source, "entity": {"code": code, "name": code}, "time": t, "level": level, "value": value, "historyValue": usual})
        };
        let v = json!({"data": [
            alert("PY", "ping-slash24", 79.0, 100.0, "critical"),
            alert("IL", "merit-nt", 16.0, 100.0, "critical"),
            alert("CL", "bgp", 99.0, 100.0, "critical"),
            alert("TN", "bgp", 40.0, 100.0, "normal"),
        ]});
        let out = outages(&v, now).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!((out[0]["iso"].as_str(), out[0]["drop"].as_f64()), (Some("PY"), Some(0.21)));
    }
}
