//! Hong Kong's own news, in Chinese: which reports are of one event, by the pairs of
//! characters they share (cluster.rs reads English words). Most events here have one outlet.

use std::collections::BTreeMap;

use crate::engine::model::Item;
use crate::engine::text::{Terms, cosine, tfidf};

const SUMMARY_CHARS: usize = 60;
const ALIKE: f64 = 0.2;

fn pairs(a: &Item) -> Terms {
    let text = a.title.chars().chain(a.summary().chars().take(SUMMARY_CHARS));
    let kept: Vec<char> = text.filter(|c| c.is_alphanumeric()).collect();
    let mut out = Terms::new();
    for pair in kept.windows(2) {
        *out.entry(pair.iter().collect()).or_insert(0) += 1;
    }
    out
}

/// The reports grouped into events, each event's newest first.
pub fn groups(items: &[Item]) -> Vec<Vec<Item>> {
    let vectors = tfidf(&items.iter().map(pairs).collect::<Vec<_>>());
    let mut event: Vec<usize> = (0..items.len()).collect();
    for i in 0..items.len() {
        for j in 0..i {
            if event[i] != event[j] && cosine(&vectors[i], &vectors[j]) >= ALIKE {
                let (from, to) = (event[i], event[j]);
                event.iter_mut().filter(|e| **e == from).for_each(|e| *e = to);
            }
        }
    }
    let mut out: BTreeMap<usize, Vec<Item>> = BTreeMap::new();
    for (item, e) in items.iter().zip(event) {
        out.entry(e).or_default().push(item.clone());
    }
    let mut out: Vec<Vec<Item>> = out.into_values().collect();
    for group in &mut out {
        group.sort_by_key(|a| std::cmp::Reverse((a.published, a.id)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_newsrooms_reports_of_one_event_are_one() {
        let titles = [
            ("mingpao", "寒冷天氣警告生效 明早市區約11度"),
            ("hko", "發出寒冷天氣警告"),
            ("rthk-local", "青衣貨車撞壆司機送院不治"),
            ("yahoo-hk", "平安夜尖沙咀人流管制 港鐵通宵行駛"),
            ("collective", "青衣貨車撞石壆 司機不治"),
            ("mingpao", "立法會通過修訂 明年四月實施"),
        ];
        let items: Vec<Item> = titles
            .iter()
            .enumerate()
            .map(|(n, (source, title))| Item {
                id: n as i64, source: (*source).into(), outlet: (*source).into(), title: (*title).into(), summary: None, url: String::new(),
                published: chrono::DateTime::from_timestamp(1_792_000_000 + n as i64, 0).unwrap(),
            })
            .collect();
        let ids: Vec<Vec<i64>> = groups(&items).iter().map(|g| g.iter().map(|a| a.id).collect()).collect();
        assert_eq!(ids, [vec![1, 0], vec![4, 2], vec![3], vec![5]]);
    }
}
