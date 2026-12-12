//! How well a grouping matches the ground truth, by article url.
//!
//! B-cubed scores each article, then averages over articles, so every article counts once
//! however big its event (counting pairs lets one huge story outweigh a hundred small ones):
//! precision is the share of the articles grouped with it that are truly in its event,
//! recall the share of its true event grouped with it. Headline-size events are those
//! HEADLINE_OUTLETS or more outlets carry: the ones the page can show.

use std::collections::{HashMap, HashSet};

use crate::support::random::Random;

pub const HEADLINE_OUTLETS: usize = 3;

/// Each article's (precision, recall). Articles without a true event aren't scored.
pub fn bcubed(truth: &HashMap<String, String>, found: &HashMap<String, String>) -> HashMap<String, (f64, f64)> {
    let mut groups: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut sizes: HashMap<&str, usize> = HashMap::new();
    for (url, event) in truth {
        if let Some(group) = found.get(url) {
            groups.entry(group).or_default().push(url);
            *sizes.entry(event).or_default() += 1;
        }
    }
    let mut out = HashMap::new();
    for members in groups.values() {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for u in members {
            *counts.entry(truth[*u].as_str()).or_default() += 1;
        }
        for u in members {
            let same = counts[truth[*u].as_str()] as f64;
            out.insert(u.to_string(), (same / members.len() as f64, same / sizes[truth[*u].as_str()] as f64));
        }
    }
    out
}

pub struct Summary {
    pub precision: f64,
    pub recall: f64,
    pub f1: f64,
}

pub fn summary<'a>(parts: impl IntoIterator<Item = &'a (f64, f64)>) -> Summary {
    let parts: Vec<&(f64, f64)> = parts.into_iter().collect();
    let n = parts.len().max(1) as f64;
    let p = parts.iter().map(|x| x.0).sum::<f64>() / n;
    let r = parts.iter().map(|x| x.1).sum::<f64>() / n;
    Summary { precision: p, recall: r, f1: if p + r > 0.0 { 2.0 * p * r / (p + r) } else { 0.0 } }
}

/// Articles in true events that HEADLINE_OUTLETS or more outlets carry.
pub fn headline_articles(truth: &HashMap<String, String>, outlet: &HashMap<String, String>) -> HashSet<String> {
    let mut outlets: HashMap<&str, HashSet<&str>> = HashMap::new();
    for (u, event) in truth {
        outlets.entry(event).or_default().insert(outlet.get(u).map_or("", String::as_str));
    }
    truth.iter().filter(|(_, e)| outlets[e.as_str()].len() >= HEADLINE_OUTLETS).map(|(u, _)| u.clone()).collect()
}

/// F1 with a 95% bootstrap interval: the true events resampled (an event's articles move
/// together, since their scores aren't independent).
pub fn f1_interval(parts: &HashMap<String, (f64, f64)>, truth: &HashMap<String, String>, draws: usize) -> (f64, f64, f64) {
    let mut events: HashMap<&str, Vec<&(f64, f64)>> = HashMap::new();
    for (u, pr) in parts {
        events.entry(truth[u].as_str()).or_default().push(pr);
    }
    let mut stories: Vec<Vec<&(f64, f64)>> = events.into_values().collect();
    stories.sort_by(|a, b| b.len().cmp(&a.len()).then(a[0].partial_cmp(b[0]).unwrap_or(std::cmp::Ordering::Equal)));
    let f1 = |sample: &[&Vec<&(f64, f64)>]| summary(sample.iter().flat_map(|s| s.iter().copied())).f1;
    let all: Vec<&Vec<&(f64, f64)>> = stories.iter().collect();
    if stories.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut rng = Random::from_str("bootstrap");
    let mut draws_f1: Vec<f64> = (0..draws).map(|_| f1(&(0..stories.len()).map(|_| rng.choice(&all)).copied().collect::<Vec<_>>())).collect();
    draws_f1.sort_by(|a, b| a.partial_cmp(b).unwrap());
    (f1(&all), draws_f1[draws * 25 / 1000], draws_f1[draws * 975 / 1000 - 1])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
    }

    #[test]
    fn a_perfect_grouping_scores_one_and_lumping_costs_precision() {
        let truth = map(&[("a", "x"), ("b", "x"), ("c", "y")]);
        let s = summary(bcubed(&truth, &map(&[("a", "1"), ("b", "1"), ("c", "2")])).values());
        assert_eq!((s.precision, s.recall, s.f1), (1.0, 1.0, 1.0));
        let lumped = bcubed(&truth, &map(&[("a", "1"), ("b", "1"), ("c", "1")]));
        assert_eq!(lumped["c"], (1.0 / 3.0, 1.0));
        assert_eq!(lumped["a"], (2.0 / 3.0, 1.0));
    }

    #[test]
    fn headline_size_is_three_outlets() {
        let truth = map(&[("a", "x"), ("b", "x"), ("c", "x"), ("d", "y")]);
        let outlet = map(&[("a", "BBC"), ("b", "AP"), ("c", "NPR"), ("d", "BBC")]);
        let big = headline_articles(&truth, &outlet);
        assert_eq!(big.len(), 3);
        assert!(!big.contains("d"));
    }
}
