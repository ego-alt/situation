//! Military aircraft in the air, from adsb.lol: the ones broadcasting their positions, each
//! with what it's for (spy planes, tankers and bombers say most) by its ICAO type code.

use serde_json::{Value, json};

use crate::engine::model::Time;
use crate::sources::endpoints::ADSB_MILITARY;
use crate::support::failure::{Failure, Fields, bad, s};
use crate::support::http;

/// A military type's role, by its ICAO type code: the ones that say most (spy planes, tankers,
/// bombers) first.
fn role(t: &str) -> &'static str {
    match t {
        "R135" | "E3TF" | "E3CF" | "E6" | "E737" | "P8" | "P3" | "Q4" | "U2" | "E2" | "E7" | "GLEX" | "RC12" | "MQ9" | "R9" | "WC135" | "EP3" | "E8" => "surveillance",
        "K35R" | "K35E" | "KC2" | "KC46" | "MRTT" | "A332" | "K46" | "KC10" | "DC10" | "KC30" => "tanker",
        "B52" | "B1" | "B2" | "TU95" | "T160" | "TU22" => "bomber",
        "C17" | "C5M" | "C130" | "C30J" | "A400" | "C27J" | "C295" | "CN35" | "IL76" | "KC390" | "C2" | "Y20" | "AN12" | "AN26" => "transport",
        t if t.starts_with('F') || t.starts_with("EUFI") || t.starts_with("RFAL") || t.starts_with("SU") || t.starts_with("MIG") || t == "TOR" => "fighter",
        t if t.starts_with('H') || t.starts_with("EC") || t.starts_with("AS") || t.starts_with("NH") || t.starts_with("V22") || t.starts_with("CH") || t.starts_with("UH") || t.starts_with("A1") => "helicopter",
        _ => "other",
    }
}

pub(super) fn read(_now: Time) -> Result<(), Failure> {
    let v = http::get(ADSB_MILITARY.url, &[])?.json()?;
    super::STATE.write().unwrap().aircraft = aircraft(&v)?;
    Ok(())
}

/// The military aircraft with a position from the last two minutes, in the air.
fn aircraft(v: &Value) -> Result<Vec<Value>, Failure> {
    let mut out = vec![];
    for a in v.at("ac")?.as_array().ok_or_else(|| bad("ac isn't a list"))? {
        let (Some(lat), Some(lon)) = (a.get("lat").and_then(Value::as_f64), a.get("lon").and_then(Value::as_f64)) else { continue };
        if a.get("seen_pos").and_then(Value::as_f64).unwrap_or(0.0) > 120.0 || a.get("alt_baro").and_then(Value::as_str) == Some("ground") {
            continue;
        }
        let t = s(a, "t");
        let heading = a.get("track").or_else(|| a.get("true_heading")).and_then(Value::as_f64);
        out.push(json!({
            "id": s(a, "hex"),
            "call": s(a, "flight").trim(),
            "type": t,
            "role": role(t),
            "alt": a.get("alt_baro").and_then(Value::as_f64).map(|f| f.round()),
            "speed": a.get("gs").and_then(Value::as_f64).map(|f| f.round()),
            "heading": heading.map(|h| h.round()),
            "xy": super::xy(lon, lat),
        }));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aircraft_in_the_air_with_a_recent_position_and_their_roles() {
        let v = json!({"ac": [
            {"hex": "ae01", "flight": "JAKE11 ", "t": "R135", "lat": 50.0, "lon": 20.0, "alt_baro": 31000.0, "gs": 420.0, "track": 95.0, "seen_pos": 3.0},
            {"hex": "ae02", "t": "C17", "lat": 61.0, "lon": -149.0, "alt_baro": "ground", "seen_pos": 1.0},
            {"hex": "ae03", "t": "K35R", "lat": 40.0, "lon": 10.0, "alt_baro": 25000.0, "seen_pos": 500.0},
            {"hex": "ae04", "t": "C17"},
        ]});
        let planes = aircraft(&v).unwrap();
        assert_eq!(planes.len(), 1);
        assert_eq!((planes[0]["call"].as_str(), planes[0]["role"].as_str()), (Some("JAKE11"), Some("surveillance")));
        assert_eq!(role("K35R"), "tanker");
        assert_eq!(role("F16"), "fighter");
    }
}
