//! Stage 2 of the pipeline: which news articles report the same event, by the hand rules:
//! TF-IDF likeness, single links above a threshold, each linked group cut into the events
//! in it. `situation train grouping` scores it against the ground truth.

use std::collections::HashSet;

use indexmap::IndexMap;

use crate::engine::model::Item;
use crate::engine::text::{Vector, cosine, document, names, place_weights, tfidf};
use crate::support::common;
use crate::support::common::Counter;

const THRESHOLD: f64 = 0.26;
const SHARED_TERMS: usize = 3;
const CORE: f64 = 0.3;
const LINK: f64 = 0.15;
const EVENT: f64 = 0.2;
const PLACE_SHARE: f64 = 0.5;

fn main_place(members: &[usize], wheres: &[Counter]) -> Option<String> {
    let total = common::sum(members.iter().map(|&i| &wheres[i]));
    let (iso, n) = common::most_common(&total)?;
    (n >= PLACE_SHARE * (total.values().copied()).sum::<f64>()).then(|| iso.to_string())
}

fn centroid(members: &[usize], vectors: &[Vector], keep: impl Fn(&str) -> bool) -> Vector {
    let mut c = Vector::new();
    for &i in members {
        for (t, x) in &vectors[i] {
            if keep(t) {
                *c.entry(t.clone()).or_insert(0.0) += x;
            }
        }
    }
    let norm = (c.values().map(|x| x * x)).sum::<f64>().powf(0.5);
    let norm = if norm == 0.0 { 1.0 } else { norm };
    c.into_iter().map(|(t, x)| (t, x / norm)).collect()
}

/// Average linkage: two parts join only if their articles resemble each other as a whole.
fn cores(members: &[usize], vectors: &[Vector]) -> Vec<Vec<usize>> {
    let mut parts: IndexMap<usize, Vec<usize>> = members.iter().map(|&i| (i, vec![i])).collect();
    let mut total: IndexMap<(usize, usize), f64> = IndexMap::new();
    for (n, &a) in members.iter().enumerate() {
        for &b in &members[n + 1..] {
            total.insert((a, b), cosine(&vectors[a], &vectors[b]));
        }
    }
    let pair = |total: &IndexMap<(usize, usize), f64>, a: usize, b: usize| if total.contains_key(&(a, b)) { (a, b) } else { (b, a) };
    while parts.len() > 1 {
        let Some((&(a, b), best)) = common::max_by(
            total.iter().map(|(k, t)| (k, t / (parts[&k.0].len() * parts[&k.1].len()) as f64)),
            |&(_, v)| v,
        ) else {
            break;
        };
        if best < LINK {
            break;
        }
        let moved = parts.shift_remove(&b).unwrap();
        parts.get_mut(&a).unwrap().extend(moved);
        let others: Vec<usize> = parts.keys().copied().filter(|&c| c != a).collect();
        for c in others {
            let from = pair(&total, b, c);
            let gone = total.shift_remove(&from).unwrap();
            let into = pair(&total, a, c);
            *total.get_mut(&into).unwrap() += gone;
        }
        total.shift_remove(&(a, b));
    }
    parts.into_values().collect()
}

/// A linked group as the stories in it.
fn split(members: &[usize], vectors: &[Vector], named: &HashSet<String>, wheres: &[Counter]) -> Vec<Vec<usize>> {
    if members.len() < 4 {
        return vec![members.to_vec()];
    }
    let parts = cores(members, vectors);
    let big: Vec<&Vec<usize>> = parts.iter().filter(|c| c.len() >= 3).collect();
    if big.len() < 2 {
        return vec![members.to_vec()];
    }
    let event: Vec<Vector> = big.iter().map(|c| centroid(c, vectors, |t| !named.contains(t) && !common::is_digit(t))).collect();
    let place: Vec<Option<String>> = big.iter().map(|c| main_place(c, wheres)).collect();
    let mut parent: Vec<usize> = (0..big.len()).collect();
    fn find(parent: &[usize], mut i: usize) -> usize {
        while parent[i] != i {
            i = parent[i];
        }
        i
    }
    for a in 0..big.len() {
        for b in a + 1..big.len() {
            if let (Some(pa), Some(pb)) = (&place[a], &place[b])
                && pa != pb
            {
                continue;
            }
            if cosine(&event[a], &event[b]) >= EVENT {
                let (ra, rb) = (find(&parent, a), find(&parent, b));
                parent[ra] = rb;
            }
        }
    }
    let mut stories: IndexMap<usize, Vec<usize>> = IndexMap::new();
    for (n, c) in big.iter().enumerate() {
        stories.entry(find(&parent, n)).or_default().extend(c.iter().copied());
    }
    let mut out: Vec<Vec<usize>> = stories.into_values().collect();
    let whole: Vec<Vector> = out.iter().map(|s| centroid(s, vectors, |_| true)).collect();
    for c in &parts {
        if c.len() < 3 {
            for &i in c {
                let n = common::max_by(0..out.len(), |&n| cosine(&vectors[i], &whole[n])).unwrap();
                out[n].push(i);
            }
        }
    }
    out
}

fn shared_enough(a: &Vector, b: &Vector, named: &HashSet<String>) -> bool {
    let shared: Vec<&String> = a.keys().filter(|t| b.contains_key(*t)).collect();
    shared.len() >= SHARED_TERMS || shared.iter().any(|t| named.contains(*t))
}

/// The articles grouped into events, as `cluster` does.
pub fn groups(articles: &[Item]) -> Vec<Vec<Item>> {
    cluster(articles).into_iter().map(|g| g.into_iter().map(|i| articles[i].clone()).collect()).collect()
}

/// Indexes of `articles` grouped into events, biggest first, each group's most typical first.
pub fn cluster(articles: &[Item]) -> Vec<Vec<usize>> {
    let vectors = tfidf(&articles.iter().map(|a| document(&a.title, a.summary())).collect::<Vec<_>>());
    let named = names(articles.iter().map(|a| (a.title.as_str(), a.summary())));
    let mut parent: Vec<usize> = (0..articles.len()).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut index: std::collections::HashMap<&str, Vec<(usize, f64)>> = std::collections::HashMap::new();
    for (i, v) in vectors.iter().enumerate() {
        let mut alike: IndexMap<usize, f64> = IndexMap::new();
        for (t, &x) in v {
            let holders = index.entry(t.as_str()).or_default();
            for &(j, y) in holders.iter() {
                *alike.entry(j).or_insert(0.0) += x * y;
            }
            holders.push((i, x));
        }
        for (&j, &likeness) in &alike {
            if likeness >= THRESHOLD && articles[i].outlet() != articles[j].outlet() && shared_enough(v, &vectors[j], &named) {
                let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
                parent[ri] = rj;
            }
        }
    }
    let mut groups: IndexMap<usize, Vec<usize>> = IndexMap::new();
    for i in 0..articles.len() {
        let r = find(&mut parent, i);
        groups.entry(r).or_default().push(i);
    }
    let wheres: Vec<Counter> = articles.iter().map(|a| place_weights(&a.title, a.summary())).collect();
    let mut out = vec![];
    for group in groups.values() {
        for members in split(group, &vectors, &named, &wheres) {
            if members.len() < 3 {
                out.push(members);
                continue;
            }
            let c = centroid(&members, &vectors, |_| true);
            let fit: std::collections::HashMap<usize, f64> = members.iter().map(|&i| (i, cosine(&vectors[i], &c))).collect();
            let mut keep: Vec<usize> = members.iter().copied().filter(|i| fit[i] >= CORE).collect();
            keep.sort_by(|a, b| fit[b].partial_cmp(&fit[a]).unwrap());
            let keep_set: HashSet<usize> = keep.iter().copied().collect();
            out.push(if keep.is_empty() { vec![members[0]] } else { keep.clone() });
            out.extend(members.iter().filter(|i| !keep_set.contains(i)).map(|&i| vec![i]));
        }
    }
    out.sort_by_key(|g| std::cmp::Reverse(g.len()));
    out
}
