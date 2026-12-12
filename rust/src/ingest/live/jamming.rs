//! Where GPS is being jammed, from gpsjam.org: a map a day of H3 cells (resolution 4) with
//! how many aircraft reported good and bad positions through them. The cells with enough bad
//! ones, as outlines on the map; served on their own, since they change once a day.

use serde_json::{Value, json};

use crate::engine::model::Time;
use crate::sources::endpoints::{GPSJAM_DAYS, GPSJAM_MANIFEST};
use crate::support::failure::{Failure, bad};
use crate::support::http;

/// A cell counts with enough aircraft through it to judge...
const JAM_MIN_AIRCRAFT: u32 = 10;
/// ...and this share of them reporting bad positions (gpsjam's own bands).
const JAM_HIGH: f64 = 0.10;
const JAM_MEDIUM: f64 = 0.02;

/// The latest day's map, read once (a day's map doesn't change).
pub(super) fn read(_now: Time) -> Result<(), Failure> {
    let manifest = http::get(GPSJAM_MANIFEST.url, &[])?.text();
    let day = manifest
        .lines()
        .filter_map(|l| l.split(',').next())
        .filter(|d| d.len() == 10 && d.as_bytes()[4] == b'-')
        .max()
        .ok_or_else(|| bad("no days in the manifest"))?
        .to_string();
    if super::STATE.read().unwrap().jamming.as_ref().is_some_and(|j| j["day"] == day) {
        return Ok(());
    }
    let csv = http::get_with(&format!("{}{day}-h3_4.csv", GPSJAM_DAYS.url), &[], 60)?.text();
    let cells = jam_cells(&csv)?;
    super::STATE.write().unwrap().jamming = Some(json!({"day": day, "cells": cells}));
    Ok(())
}

fn jam_cells(csv: &str) -> Result<Vec<Value>, Failure> {
    let mut lines = csv.lines();
    let header: Vec<&str> = lines.next().ok_or_else(|| bad("empty"))?.split(',').collect();
    let col = |name: &str| header.iter().position(|h| *h == name).ok_or_else(|| bad(format!("no {name} column")));
    let (hex, good, badc) = (col("hex")?, col("count_good_aircraft")?, col("count_bad_aircraft")?);
    let mut out = vec![];
    for line in lines {
        let f: Vec<&str> = line.split(',').collect();
        let (Some(h), Some(g), Some(b)) = (f.get(hex), f.get(good).and_then(|x| x.parse::<u32>().ok()), f.get(badc).and_then(|x| x.parse::<u32>().ok())) else {
            continue;
        };
        if g + b < JAM_MIN_AIRCRAFT {
            continue;
        }
        let share = b as f64 / (g + b) as f64;
        let level = if share > JAM_HIGH { "high" } else if share > JAM_MEDIUM { "medium" } else { continue };
        let Ok(cell) = h.parse::<h3o::CellIndex>() else { continue };
        let ring: Vec<(f64, f64)> = cell.boundary().iter().map(|ll| (ll.lng(), ll.lat())).collect();
        // a cell across the date line would stretch over the whole map
        let (lo, hi) = ring.iter().fold((f64::MAX, f64::MIN), |(lo, hi), (lng, _)| (lo.min(*lng), hi.max(*lng)));
        if hi - lo > 180.0 {
            continue;
        }
        let points: Vec<[f64; 2]> = ring.iter().map(|(lng, lat)| super::xy(*lng, *lat)).collect();
        out.push(json!({"level": level, "share": (share * 100.0).round() / 100.0, "points": points}));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_jammed_cell_needs_enough_aircraft() {
        let csv = "hex,count_good_aircraft,count_bad_aircraft\n841f05bffffffff,10,5\n841f05bffffffff,1,4\n841f05bffffffff,100,1\n";
        let cells = jam_cells(csv).unwrap();
        assert_eq!(cells.len(), 1);
        assert_eq!(cells[0]["level"], "high");
        assert_eq!(cells[0]["points"].as_array().unwrap().len(), 6);
    }
}
