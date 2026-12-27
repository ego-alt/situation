//! Small helpers the engine shares: words and letters, rounding, counts kept in the order
//! they were first seen, and picking the best (the first of equals, so a result never
//! depends on hashing or sort stability).

use indexmap::IndexMap;

/// Whitespace, counting the ASCII separators (U+001C..U+001F) that feeds sometimes carry.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// A Chinese character, as BERT's tokenizer counts them.
pub fn is_chinese(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x20000..=0x2A6DF | 0x2A700..=0x2B73F | 0x2B740..=0x2B81F
        | 0x2B920..=0x2CEAF | 0xF900..=0xFAFF | 0x2F800..=0x2FA1F)
}

/// The words: split on runs of whitespace.
pub fn split(s: &str) -> Vec<&str> {
    s.split(is_space).filter(|w| !w.is_empty()).collect()
}

/// The words joined by single spaces.
pub fn squash(s: &str) -> String {
    split(s).join(" ")
}

/// The first `n` words, joined by single spaces.
pub fn first_words(s: &str, n: usize) -> String {
    split(s).into_iter().take(n).collect::<Vec<_>>().join(" ")
}

/// Upper case: at least one cased letter, and every cased one upper case ("NATO", "G7").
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

/// Starts with an upper-case letter.
pub fn first_upper(s: &str) -> bool {
    s.chars().next().is_some_and(char::is_uppercase)
}

/// All digits (and not empty).
pub fn is_digit(s: &str) -> bool {
    !s.is_empty() && s.chars().all(char::is_numeric)
}

/// Title case: each run of cased letters starts upper case, the rest lower.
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

/// Rounded to `digits` decimals: the exact binary value, half to even (as formatting rounds).
pub fn round(x: f64, digits: usize) -> f64 {
    format!("{x:.digits$}").parse().unwrap_or(x)
}

/// Counts by name, in the order the names were first counted.
pub type Counter = IndexMap<String, f64>;

/// `b` counted into `a`: new names last.
pub fn update(a: &mut Counter, b: &Counter) {
    for (k, v) in b {
        *a.entry(k.clone()).or_insert(0.0) += v;
    }
}

/// `a` and `b` together, keeping only what's above zero; `a`'s names first.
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

/// All the counts together.
pub fn sum<'a>(counters: impl IntoIterator<Item = &'a Counter>) -> Counter {
    let mut total = Counter::new();
    for c in counters {
        total = add(&total, c);
    }
    total
}

/// The largest count: the first counted, of equals.
pub fn most_common(c: &Counter) -> Option<(&str, f64)> {
    let mut best: Option<(&str, f64)> = None;
    for (k, v) in c {
        if best.is_none_or(|(_, b)| *v > b) {
            best = Some((k.as_str(), *v));
        }
    }
    best
}

/// The item with the largest key: the first, of equals.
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

/// 0 to `n`, those linked by any of `pairs` together: groups by their first member, each in order.
pub fn linked(n: usize, pairs: impl IntoIterator<Item = (usize, usize)>) -> Vec<Vec<usize>> {
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    let mut parent: Vec<usize> = (0..n).collect();
    for (a, b) in pairs {
        let (a, b) = (root(&mut parent, a), root(&mut parent, b));
        parent[a] = b;
    }
    let mut groups: IndexMap<usize, Vec<usize>> = IndexMap::new();
    for i in 0..n {
        groups.entry(root(&mut parent, i)).or_default().push(i);
    }
    groups.into_values().collect()
}

/// The first letter upper case, the rest lower.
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
    fn rounding_is_half_to_even_on_the_binary_value() {
        assert_eq!(round(2.675, 2), 2.67); // 2.675 is just under in binary
        assert_eq!(round(0.125, 2), 0.12);
    }

    #[test]
    fn linked_ones_are_grouped_by_their_first() {
        assert_eq!(linked(6, [(4, 1), (5, 4), (3, 0)]), [vec![0, 3], vec![1, 4, 5], vec![2]]);
        assert_eq!(linked(0, []), Vec::<Vec<usize>>::new());
    }

    #[test]
    fn strings() {
        assert!(is_upper("U.S."));
        assert!(!is_upper("Us"));
        assert_eq!(title("o'neil"), "O'Neil");
        assert_eq!(squash("  a \u{a0} b\n"), "a b");
    }
}
