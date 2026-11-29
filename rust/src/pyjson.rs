//! JSON as the Python app reads its sources: lookups that fail as Python's `d[k]` and
//! `l[i]` do, its truthiness for `x or y`, `str()`, `float()` and `int()`; and failures named
//! as Python names them (requests' exception classes, KeyError, ...), since that name is
//! what a source's status records.

use serde_json::Value;

/// A failure, by the name the Python app would give it, and the status for an HTTP error.
#[derive(Debug, Clone)]
pub struct Failure {
    pub name: &'static str,
    pub status: Option<u16>,
    pub detail: String,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} {}", self.name, self.detail)
    }
}
impl std::error::Error for Failure {}

pub fn fail(name: &'static str, detail: impl Into<String>) -> Failure {
    Failure { name, status: None, detail: detail.into() }
}

/// The Python name of an error: a Failure's, else a ValueError.
pub fn name_of(e: &anyhow::Error) -> &'static str {
    e.downcast_ref::<Failure>().map_or("ValueError", |f| f.name)
}

/// Python-style lookups on JSON that fail as Python's would.
pub trait Py {
    fn at(&self, k: &str) -> Result<&Value, Failure>;
    fn idx(&self, i: usize) -> Result<&Value, Failure>;
}

impl Py for Value {
    fn at(&self, k: &str) -> Result<&Value, Failure> {
        match self {
            Value::Object(o) => o.get(k).ok_or_else(|| fail("KeyError", k.to_string())),
            _ => Err(fail("TypeError", format!("not a dict: [{k}]"))),
        }
    }
    fn idx(&self, i: usize) -> Result<&Value, Failure> {
        match self {
            Value::Array(a) => a.get(i).ok_or_else(|| fail("IndexError", i.to_string())),
            Value::Object(_) => Err(fail("KeyError", i.to_string())),
            _ => Err(fail("TypeError", format!("not a list: [{i}]"))),
        }
    }
}

/// Python's truthiness, for `x or y` on JSON.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `d.get(k) or ""` as a str.
pub fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// `str(x)` for a JSON scalar.
pub fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        other => other.to_string(),
    }
}

/// `float(x or 0)`.
pub fn float_or_zero(v: Option<&Value>) -> Result<f64, Failure> {
    match v {
        None | Some(Value::Null) => Ok(0.0),
        Some(Value::String(x)) if x.is_empty() => Ok(0.0),
        Some(Value::String(x)) => crate::py::strip(x).parse().map_err(|_| fail("ValueError", x.clone())),
        Some(Value::Number(n)) => Ok(n.as_f64().unwrap_or(0.0)),
        Some(Value::Bool(b)) => Ok(*b as i64 as f64),
        Some(_) => Err(fail("TypeError", "float")),
    }
}

/// `int(x)`.
pub fn int(v: &Value) -> Result<i64, Failure> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).ok_or_else(|| fail("ValueError", "int")),
        Value::String(t) => crate::py::strip(t).parse().map_err(|_| fail("ValueError", t.clone())),
        _ => Err(fail("TypeError", "int")),
    }
}
