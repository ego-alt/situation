//! Where a story stands in the list: its mass (how far it reaches, as the model judged it)
//! times its velocity (the outlets reporting it, each counting less as its latest report ages).
//! With no new reports a story slows and sinks.

use std::collections::HashMap;

use chrono::Duration;

use crate::engine::model::{Item, Time};
use crate::engine::tier::Tier;

/// An outlet's report counts half after this many hours.
const HALF_LIFE: f64 = 6.0;
/// How many outlets must pick a story up at once for it to be breaking.
const BREAKING: usize = 3;

/// How recent an outlet's first report is to count as just joining.
fn lately() -> Duration {
    Duration::hours(3)
}

fn mass(reach: Tier) -> f64 {
    match reach {
        Tier::Flash => 3.0,
        Tier::Priority => 2.0,
        Tier::Routine | Tier::Local => 1.0,
        Tier::None => 0.0,
    }
}

fn hours(since: Duration) -> f64 {
    since.num_seconds().max(0) as f64 / 3600.0
}

/// Each outlet's report, the one `pick` prefers.
fn by_outlet(reports: &[Item], pick: fn(Time, Time) -> Time) -> HashMap<&str, Time> {
    let mut out: HashMap<&str, Time> = HashMap::new();
    for a in reports {
        out.entry(a.source.as_str()).and_modify(|at| *at = pick(*at, a.published)).or_insert(a.published);
    }
    out
}

fn velocity(reports: &[Item], now: Time) -> f64 {
    let mut ages: Vec<f64> = by_outlet(reports, Time::max).into_values().map(|at| hours(now - at)).collect();
    ages.sort_by(f64::total_cmp);   // summed in one order, so equal stories come out equal
    ages.into_iter().map(|age| 0.5_f64.powf(age / HALF_LIFE)).sum()
}

pub fn momentum(reach: Tier, reports: &[Item], now: Time) -> f64 {
    mass(reach) * velocity(reports, now)
}

/// How many outlets have picked a story up lately.
pub fn joined(reports: &[Item], now: Time) -> usize {
    by_outlet(reports, Time::min).into_values().filter(|&at| now - at <= lately()).count()
}

fn reaches_far(reach: Tier) -> bool {
    mass(reach) > 1.0
}

/// Whether a story that reaches far is picking up speed: several outlets joined lately, and
/// they're most of it.
pub fn breaking(reach: Tier, reports: &[Item], now: Time) -> bool {
    let joined = joined(reports, now);
    reaches_far(reach) && joined >= BREAKING && joined * 2 > by_outlet(reports, Time::min).len()
}

/// The list, `(reach, momentum)` of each, in the order they stand: the most momentum first, but
/// a routine story never leads while one that reaches further is still moving.
pub fn order(stories: &[(Tier, f64)]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..stories.len()).collect();
    order.sort_by(|&a, &b| stories[b].1.total_cmp(&stories[a].1));
    if let Some(lead) = order.iter().position(|&i| reaches_far(stories[i].0) && stories[i].1 / mass(stories[i].0) >= 1.0) {
        order[..=lead].rotate_right(1);
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(hour: i64) -> Time {
        chrono::DateTime::from_timestamp(1_792_000_000 + hour * 3600, 0).unwrap()
    }

    /// Reports by (outlet, hour).
    fn reports(of: &[(&str, i64)]) -> Vec<Item> {
        let item = |(n, (source, hour)): (usize, &(&str, i64))| Item {
            id: n as i64, source: (*source).into(), title: String::new(), summary: None, url: String::new(), published: at(*hour),
        };
        of.iter().enumerate().map(item).collect()
    }

    #[test]
    fn a_story_slows_with_no_new_reports_and_an_outlet_pushes_once() {
        let story = reports(&[("bbc", 0), ("ap", 0), ("ap", 0)]);
        assert_eq!(momentum(Tier::Routine, &story, at(0)), 2.0);
        assert_eq!(momentum(Tier::Routine, &story, at(6)), 1.0);
        assert_eq!(momentum(Tier::Flash, &story, at(6)), 3.0);
    }

    #[test]
    fn breaking_is_several_outlets_at_once() {
        let fresh = reports(&[("bbc", 8), ("ap", 9), ("npr", 10)]);
        assert!(breaking(Tier::Priority, &fresh, at(10)));
        assert!(!breaking(Tier::Routine, &fresh, at(10)));
        assert!(!breaking(Tier::Priority, &reports(&[("bbc", 9), ("ap", 10)]), at(10)), "two could be chance");
        let old = reports(&[("bbc", 0), ("ap", 0), ("npr", 0), ("dw", 9), ("cna", 9), ("scmp", 10)]);
        assert_eq!((joined(&old, at(10)), breaking(Tier::Priority, &old, at(10))), (3, false));
    }

    #[test]
    fn a_routine_story_leads_only_when_nothing_further_reaching_moves() {
        assert_eq!(order(&[(Tier::Routine, 5.0), (Tier::Routine, 4.5), (Tier::Priority, 4.0)]), [2, 0, 1]);
        assert_eq!(order(&[(Tier::Routine, 5.0), (Tier::Priority, 1.0)]), [0, 1], "it has all but stopped");
        assert_eq!(order(&[(Tier::Priority, 3.0), (Tier::Flash, 9.0), (Tier::Routine, 1.0)]), [1, 0, 2]);
    }
}
