//! The whole pipeline against its recorded outputs (parity/reference/): each snapshot
//! (parity/snapshots/) through it, with the hand rules and with production's news model,
//! must give the same articles, stories and page, floats to six places. A deliberate change
//! to the pipeline writes them again (`situation parity`, rust/src/tools/parity.rs).
//!
//! They need the embedding model (models/potion-base-8M, as the Dockerfile fetches it):
//! without it the tests say so and pass, since the references were made with it.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().to_path_buf()
}

/// Where a and b differ (floats within 1e-6), at most a few.
fn diff(a: &Value, b: &Value, path: &str, out: &mut Vec<String>) {
    if out.len() >= 10 {
        return;
    }
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, v) in x {
                match y.get(k) {
                    Some(w) => diff(v, w, &format!("{path}.{k}"), out),
                    None => out.push(format!("{path}.{k}: only in the reference")),
                }
            }
            for k in y.keys().filter(|k| !x.contains_key(*k)) {
                out.push(format!("{path}.{k}: only in the port"));
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            if x.len() != y.len() {
                out.push(format!("{path}: {} items in the reference, {} in the port", x.len(), y.len()));
            }
            for (i, (v, w)) in x.iter().zip(y).enumerate() {
                diff(v, w, &format!("{path}[{i}]"), out);
            }
        }
        (Value::Number(x), Value::Number(y)) => {
            let (x, y) = (x.as_f64().unwrap(), y.as_f64().unwrap());
            if (x - y).abs() > 1e-6 {
                out.push(format!("{path}: {x} vs {y}"));
            }
        }
        _ if a != b => out.push(format!("{path}: {a} vs {b}")),
        _ => {}
    }
}

fn check(snapshot: &str, models: bool) {
    let root = repo();
    if !root.join("models/potion-base-8M/model.safetensors").exists() {
        eprintln!("skipped: the embedding model isn't in models/potion-base-8M");
        return;
    }
    let out = std::env::temp_dir().join(format!("parity-{snapshot}-{models}.json"));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_situation"));
    cmd.current_dir(&root).arg("parity").arg(format!("parity/snapshots/snapshot-{snapshot}.json")).arg("--out").arg(&out);
    if models {
        cmd.arg("--models").arg("parity/models");
    }
    let status = cmd.status().expect("run the port");
    assert!(status.success(), "the port failed on {snapshot}");
    let mut ours: Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
    let kind = if models { "models" } else { "rules" };
    let reference: Value =
        serde_json::from_str(&std::fs::read_to_string(root.join(format!("parity/reference/{kind}/{snapshot}.json"))).unwrap()).unwrap();
    ours["page"]["sources"] = reference["page"]["sources"].clone();   // how many feeds there are now
    let mut problems = vec![];
    for part in ["run", "articles", "stories", "page"] {
        diff(&reference[part], &ours[part], part, &mut problems);
    }
    assert!(problems.is_empty(), "{snapshot} ({kind}) differs from its reference:\n{}", problems.join("\n"));
}

#[test]
fn oct_18_rules() {
    check("2026-10-18", false);
}
#[test]
fn oct_18_models() {
    check("2026-10-18", true);
}
#[test]
fn oct_19_rules() {
    check("2026-10-19", false);
}
#[test]
fn oct_19_models() {
    check("2026-10-19", true);
}
#[test]
fn oct_20_rules() {
    check("2026-10-20", false);
}
#[test]
fn oct_20_models() {
    check("2026-10-20", true);
}
