//! Why reading a source failed, and reading its JSON. A failure's short form is what
//! source_status records ("timeout", "HTTP 503"); its whole is for the log. A failure
//! reading one source is noted and that source missed; anything else (the database) stops.

use serde_json::Value;

#[derive(Debug, Clone)]
pub enum Failure {
    /// No answer in time.
    Timeout,
    /// Couldn't connect, or the answer broke off.
    Unreachable(String),
    /// An error status.
    Status(u16),
    /// An answer, but not what was expected: not JSON, or a field missing or of the wrong kind.
    BadData(String),
}

impl Failure {
    pub fn short(&self) -> String {
        match self {
            Failure::Timeout => "timeout".into(),
            Failure::Unreachable(_) => "unreachable".into(),
            Failure::Status(s) => format!("HTTP {s}"),
            Failure::BadData(_) => "bad data".into(),
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Failure::Timeout => write!(f, "timed out"),
            Failure::Unreachable(d) => write!(f, "couldn't reach it: {d}"),
            Failure::Status(s) => write!(f, "HTTP {s}"),
            Failure::BadData(d) => write!(f, "unexpected data: {d}"),
        }
    }
}

impl std::error::Error for Failure {}

pub fn bad(detail: impl Into<String>) -> Failure {
    Failure::BadData(detail.into())
}

/// A source's failure, short, for its status; None for any other error, which isn't the
/// source's and should stop what's running.
pub fn of(e: &anyhow::Error) -> Option<String> {
    e.downcast_ref::<Failure>().map(Failure::short)
}

/// A source's JSON, field by field: one missing or of the wrong kind is bad data.
pub trait Fields {
    fn at(&self, k: &str) -> Result<&Value, Failure>;
    fn idx(&self, i: usize) -> Result<&Value, Failure>;
}

impl Fields for Value {
    fn at(&self, k: &str) -> Result<&Value, Failure> {
        self.as_object().ok_or_else(|| bad(format!("not an object, for {k}")))?.get(k).ok_or_else(|| bad(format!("no {k}")))
    }
    fn idx(&self, i: usize) -> Result<&Value, Failure> {
        self.as_array().ok_or_else(|| bad(format!("not a list, for [{i}]")))?.get(i).ok_or_else(|| bad(format!("no [{i}]")))
    }
}

/// Whether a value is there and not empty (not null, false, 0, "" or an empty list or object).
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

/// A field's text, or "" when it's missing or not text.
pub fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// A value as text: text as it is, a number or true/false written out, null as "".
pub fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// A number, from a number or a number written as text; 0 when missing, null or "".
pub fn float_or_zero(v: Option<&Value>) -> Result<f64, Failure> {
    match v {
        None | Some(Value::Null) => Ok(0.0),
        Some(Value::String(x)) if x.trim().is_empty() => Ok(0.0),
        Some(Value::String(x)) => x.trim().parse().map_err(|_| bad(format!("not a number: {x}"))),
        Some(Value::Number(n)) => Ok(n.as_f64().unwrap_or(0.0)),
        Some(other) => Err(bad(format!("not a number: {other}"))),
    }
}

/// A whole number, from a number or a number written as text.
pub fn int(v: &Value) -> Result<i64, Failure> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)).ok_or_else(|| bad(format!("not a whole number: {n}"))),
        Value::String(t) => t.trim().parse().map_err(|_| bad(format!("not a whole number: {t}"))),
        other => Err(bad(format!("not a whole number: {other}"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_missing_or_mistyped_field_is_bad_data_and_noted_short() {
        let v = json!({"a": {"b": [1, 2]}, "n": "3.5", "e": ""});
        assert_eq!(v.at("a").unwrap().at("b").unwrap().idx(1).unwrap(), &json!(2));
        assert!(matches!(v.at("x"), Err(Failure::BadData(_))));
        assert!(matches!(v.at("a").unwrap().idx(0), Err(Failure::BadData(_))));
        assert_eq!((float_or_zero(v.get("n")).unwrap(), float_or_zero(v.get("e")).unwrap(), float_or_zero(None).unwrap()), (3.5, 0.0, 0.0));
        assert_eq!(of(&anyhow::Error::new(Failure::Status(503))).as_deref(), Some("HTTP 503"));
        assert_eq!(of(&anyhow::anyhow!("the database is locked")), None);
        assert_eq!((text(&json!(null)), text(&json!(12)), text(&json!("x"))), (String::new(), "12".into(), "x".into()));
    }
}
