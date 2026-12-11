//! Python's behaviour where the port has to match it exactly: whitespace and string
//! methods, rounding, insertion-ordered counters, `max` and `most_common` ties, urlparse.
//! The pipeline's tuned thresholds sit on these, so each mirrors CPython 3.11.

use indexmap::IndexMap;

/// `str.isspace()` for one character: Unicode whitespace plus the ASCII separators
/// (U+001C..U+001F), which Rust's `is_whitespace` leaves out.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// `s.split()`: runs of whitespace separate, none at the ends.
pub fn split(s: &str) -> Vec<&str> {
    s.split(is_space).filter(|w| !w.is_empty()).collect()
}

/// `" ".join(s.split())`.
pub fn squash(s: &str) -> String {
    split(s).join(" ")
}

/// `" ".join(s.split()[:n])`.
pub fn first_words(s: &str, n: usize) -> String {
    split(s).into_iter().take(n).collect::<Vec<_>>().join(" ")
}

/// `s.strip()`.
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `s.strip(chars)`.
pub fn strip_chars<'a>(s: &'a str, chars: &str) -> &'a str {
    s.trim_matches(|c| chars.contains(c))
}

/// `len(s)`: code points.
pub fn len(s: &str) -> usize {
    s.chars().count()
}

/// `s.isupper()`: at least one cased character, and every cased one upper case.
pub fn is_upper(s: &str) -> bool {
    let mut cased = false;
    for c in s.chars() {
        if c.is_lowercase() {
            return false;
        }
        if c.is_uppercase() {
            cased = true;
        }
    }
    cased
}

/// `s[0].isupper()` for a non-empty string.
pub fn first_upper(s: &str) -> bool {
    s.chars().next().is_some_and(char::is_uppercase)
}

/// `s.isdigit()`.
pub fn is_digit(s: &str) -> bool {
    !s.is_empty() && s.chars().all(char::is_numeric)
}

/// `s.title()`: each run of cased letters starts upper case, the rest lower.
pub fn title(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut previous_cased = false;
    for c in s.chars() {
        if previous_cased {
            out.extend(c.to_lowercase());
        } else {
            out.extend(c.to_uppercase());
        }
        previous_cased = c.is_uppercase() || c.is_lowercase();
    }
    out
}

/// `round(x, digits)`: the exact binary value rounded half to even, as CPython does
/// (and as Rust's formatting does).
pub fn round(x: f64, digits: usize) -> f64 {
    format!("{x:.digits$}").parse().unwrap_or(x)
}

/// `round(x)` to an integer: half to even.
pub fn round_int(x: f64) -> i64 {
    x.round_ties_even() as i64
}

/// An insertion-ordered counter of floats (Python's `Counter` with float counts).
pub type Counter = IndexMap<String, f64>;

/// `a += b` for counters (`Counter.update`): adds, new keys last.
pub fn update(a: &mut Counter, b: &Counter) {
    for (k, v) in b {
        *a.entry(k.clone()).or_insert(0.0) += v;
    }
}

/// `a + b` for counters: only positive counts survive, `a`'s keys first.
pub fn add(a: &Counter, b: &Counter) -> Counter {
    let mut out = Counter::new();
    for (k, v) in a {
        let n = v + b.get(k).copied().unwrap_or(0.0);
        if n > 0.0 {
            out.insert(k.clone(), n);
        }
    }
    for (k, v) in b {
        if !a.contains_key(k) && *v > 0.0 {
            out.insert(k.clone(), *v);
        }
    }
    out
}

/// `sum(counters, Counter())`.
pub fn sum<'a>(counters: impl IntoIterator<Item = &'a Counter>) -> Counter {
    let mut total = Counter::new();
    for c in counters {
        total = add(&total, c);
    }
    total
}

/// `counter.most_common(1)[0]`: the first of the largest, in insertion order.
pub fn most_common(c: &Counter) -> Option<(&str, f64)> {
    let mut best: Option<(&str, f64)> = None;
    for (k, v) in c {
        if best.is_none_or(|(_, b)| *v > b) {
            best = Some((k.as_str(), *v));
        }
    }
    best
}

/// `max(items, key=key)`: the first item with the largest key.
pub fn max_by<T, K: PartialOrd>(items: impl IntoIterator<Item = T>, key: impl Fn(&T) -> K) -> Option<T> {
    let mut best: Option<(T, K)> = None;
    for item in items {
        let k = key(&item);
        if best.as_ref().is_none_or(|(_, b)| k > *b) {
            best = Some((item, k));
        }
    }
    best.map(|(t, _)| t)
}

/// `sum(xs)` over floats, left to right from 0, as CPython 3.11 does (3.12 compensates).
pub fn fsum(xs: impl IntoIterator<Item = f64>) -> f64 {
    xs.into_iter().fold(0.0, |a, x| a + x)
}

/// `urllib.parse.urlparse(url).path`: after the scheme and network location, before
/// any query or fragment, without the last segment's ";params".
pub fn url_path(url: &str) -> &str {
    let mut rest = url;
    // the scheme: letters, digits, + - . before a ':'
    if let Some(i) = rest.find(':') {
        let scheme = &rest[..i];
        if !scheme.is_empty()
            && scheme.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
            && scheme.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        {
            rest = &rest[i + 1..];
        }
    }
    if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        rest = &after[end..];
    }
    if let Some(i) = rest.find('#') {
        rest = &rest[..i];
    }
    if let Some(i) = rest.find('?') {
        rest = &rest[..i];
    }
    let from = rest.rfind('/').unwrap_or(0);
    if let Some(i) = rest[from..].find(';') {
        rest = &rest[..from + i];
    }
    rest
}



/// `datetime.fromisoformat` (3.11): a date, or a date and time with an optional fraction and
/// zone ("Z", "+08:00", "+0800"); a time without a zone is taken as UTC.
pub fn fromisoformat(text: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    use chrono::{FixedOffset, NaiveDate, NaiveTime, TimeZone};
    let text = text.trim();
    let (date, rest) = match text.char_indices().nth(10) {
        Some((i, c)) if c == 'T' || c == ' ' => (&text[..i], &text[i + 1..]),
        _ => (text, ""),
    };
    let d = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok().or_else(|| NaiveDate::parse_from_str(date, "%Y%m%d").ok())?;
    let (clock, zone) = match rest.find(['Z', 'z', '+', '-']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let time = if clock.is_empty() {
        NaiveTime::MIN
    } else {
        let (hms, frac) = clock.split_once(['.', ',']).unwrap_or((clock, ""));
        let parts: Vec<u32> = if hms.contains(':') {
            hms.split(':').map(|p| p.parse().ok()).collect::<Option<_>>()?
        } else {
            (0..hms.len()).step_by(2).map(|i| hms.get(i..i + 2).and_then(|p| p.parse().ok())).collect::<Option<_>>()?
        };
        let micros = if frac.is_empty() { 0 } else { format!("{:0<6}", &frac[..frac.len().min(6)]).parse().ok()? };
        NaiveTime::from_hms_micro_opt(*parts.first()?, *parts.get(1).unwrap_or(&0), *parts.get(2).unwrap_or(&0), micros)?
    };
    let offset = match zone {
        "" | "Z" | "z" => 0,
        z => {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let digits: String = z[1..].chars().filter(char::is_ascii_digit).collect();
            let h: i32 = digits.get(..2)?.parse().ok()?;
            let m: i32 = digits.get(2..4).map_or(Some(0), |m| m.parse().ok())?;
            sign * (h * 3600 + m * 60)
        }
    };
    FixedOffset::east_opt(offset)?.from_local_datetime(&d.and_time(time)).single().map(|t| t.with_timezone(&chrono::Utc))
}

/// `str.capitalize()`: the first character upper case, the rest lower.
pub fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c.flat_map(char::to_lowercase)).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_is_cpythons() {
        assert_eq!(round(2.675, 2), 2.67); // 2.675 is just under in binary
        assert_eq!(round(0.125, 2), 0.12);
        assert_eq!(round_int(2.5), 2);
        assert_eq!(round_int(3.5), 4);
    }

    #[test]
    fn paths_as_urlparse_gives_them() {
        assert_eq!(url_path("https://www.bbc.co.uk/news/articles/x?at=1#y"), "/news/articles/x");
        assert_eq!(url_path("https://example.com"), "");
        assert_eq!(url_path("https://e.com/a;b/c;d?q"), "/a;b/c");
    }

    #[test]
    fn strings() {
        assert!(is_upper("U.S."));
        assert!(!is_upper("Us"));
        assert_eq!(title("o'neil"), "O'Neil");
        assert_eq!(squash("  a \u{a0} b\n"), "a b");
    }
}
