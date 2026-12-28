//! Text as the grouping and scoring see it: weighted terms, TF-IDF vectors,
//! cosine likeness, the names a set of articles uses, and the countries an article names.

use std::collections::HashSet;
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;

use crate::engine::model::Item;
use crate::geo;
use crate::support::common;
use crate::support::common::Counter;

pub static STOPWORDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "a an the and or but of to in on at for from by with as is are was were be been being it its
this that these those after before over under into about amid than then there their they he she
his her him we our you your i not no new says say said will would could can may might has have
had do does did more most up out off just also how why what who when where which while week day
year years first last two three one other some all any us its it's over-the after-the latest
live update updates news report reports video watch photos analysis opinion explainer"
        .split_whitespace()
        .collect()
});

static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-zÀ-ÿ][A-Za-zÀ-ÿ'’-]+|\d{2,}").unwrap());
static CASED_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-zÀ-ÿ][A-Za-zÀ-ÿ'’-]+").unwrap());

/// Integer term counts, in first-use order.
pub type Terms = IndexMap<String, i64>;
/// A unit-length TF-IDF vector, in its document's term order.
pub type Vector = IndexMap<String, f64>;

/// A word's stem, so a word's forms match: "strike", "strikes" and "striking" are all "strik".
pub fn stem(word: &str) -> String {
    let mut out = word.to_string();
    for suffix in ["ings", "ing", "ers", "ies", "ed", "es", "s"] {
        if word.ends_with(suffix) && word.chars().count() >= 4 + suffix.len() {
            let base = &word[..word.len() - suffix.len()];
            out = if suffix == "ies" { format!("{base}y") } else { base.to_string() };
            break;
        }
    }
    if out.ends_with('e') && out.chars().count() >= 5 {
        out.pop();
    }
    out
}

/// Weighted terms: names (capitalised, not sentence-initial) count double.
pub fn tokens(text: &str) -> Terms {
    let mut out = Terms::new();
    for (i, m) in WORD.find_iter(text).enumerate() {
        let raw = m.as_str();
        let lowered = raw.to_lowercase();
        let low = &lowered.trim_matches(|c| "'’-".contains(c));
        if STOPWORDS.contains(low) || low.chars().count() < 3 {
            continue;
        }
        let name = common::first_upper(raw) && i > 0;
        *out.entry(stem(low)).or_insert(0) += if name { 2 } else { 1 };
    }
    out
}

/// The title counted twice and the start of the summary: what the story is about.
pub fn document(title: &str, summary: &str) -> Terms {
    let mut terms = tokens(title);
    for n in terms.values_mut() {
        *n *= 2;
    }
    for (term, n) in tokens(&common::first_words(summary, 40)) {
        *terms.entry(term).or_insert(0) += n;
    }
    terms
}

pub fn tfidf(docs: &[Terms]) -> Vec<Vector> {
    let n = docs.len();
    let mut df: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for d in docs {
        for t in d.keys() {
            *df.entry(t.as_str()).or_insert(0) += 1;
        }
    }
    docs.iter()
        .map(|d| {
            let v: Vector = d
                .iter()
                .map(|(t, &c)| {
                    let idf = ((1 + n) as f64 / (1 + df[t.as_str()]) as f64).ln();
                    (t.clone(), (1.0 + (c as f64).ln()) * idf)
                })
                .collect();
            let norm = (v.values().map(|x| x * x)).sum::<f64>().sqrt();
            let norm = if norm == 0.0 { 1.0 } else { norm };
            v.into_iter().map(|(t, x)| (t, x / norm)).collect()
        })
        .collect()
}

pub fn cosine(a: &Vector, b: &Vector) -> f64 {
    let (a, b) = if a.len() > b.len() { (b, a) } else { (a, b) };
    (a.iter().map(|(t, x)| x * b.get(t).copied().unwrap_or(0.0))).sum::<f64>()
}

/// The countries an article names, its headline counting three times.
pub fn place_weights(title: &str, summary: &str) -> Counter {
    let mut found: Counter = geo::places(title).into_iter().map(|(k, v)| (k, v * 3.0)).collect();
    common::update(&mut found, &geo::places(summary));
    found
}

/// The countries a group of articles names.
pub fn countries(group: &[Item]) -> Counter {
    common::sum(&group.iter().map(|a| place_weights(&a.title, a.summary())).collect::<Vec<_>>())
}

/// The country a group of articles names most.
pub fn main_country(group: &[Item]) -> Option<String> {
    common::most_common(&countries(group)).map(|(iso, _)| iso.to_string())
}

/// Terms the coverage mostly capitalises mid-sentence: people and places.
pub fn names<'a>(texts: impl IntoIterator<Item = (&'a str, &'a str)>) -> HashSet<String> {
    let mut upper: IndexMap<String, i64> = IndexMap::new();
    let mut lower: IndexMap<String, i64> = IndexMap::new();
    for (title, summary) in texts {
        for text in [title, summary] {
            let (capitalised, plain) = cased(text);
            for t in capitalised {
                *upper.entry(t).or_insert(0) += 1;
            }
            for t in plain {
                *lower.entry(t).or_insert(0) += 1;
            }
        }
    }
    upper.into_iter().filter(|(t, n)| *n > lower.get(t).copied().unwrap_or(0)).map(|(t, _)| t).collect()
}

/// A text's terms after its first word, capitalised and not; none from Title Case.
fn cased(text: &str) -> (Vec<String>, Vec<String>) {
    let words: Vec<&str> = CASED_WORD.find_iter(text).map(|m| m.as_str()).collect();
    let upper = words.iter().filter(|w| common::first_upper(w)).count();
    if upper as f64 > 0.6 * words.len() as f64 {
        return (vec![], vec![]);
    }
    let (mut up, mut down) = (vec![], vec![]);
    for w in words.iter().skip(1) {
        let lowered = w.to_lowercase();
        let t = stem(lowered.trim_matches(|c| "'’-".contains(c)));
        if common::first_upper(w) { up.push(t) } else { down.push(t) }
    }
    (up, down)
}

#[cfg(test)]
mod tests {
    use super::stem;

    #[test]
    fn a_words_forms_have_one_stem() {
        for forms in [["strike", "strikes", "striking"], ["raise", "raised", "raises"], ["party", "parties", "party"]] {
            assert!(forms.iter().all(|w| stem(w) == stem(forms[0])), "{forms:?}");
        }
        assert_eq!(stem("cuba"), "cuba");
    }
}
