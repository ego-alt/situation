//! Where a story stands in the list: its mass (how far it reaches, as the model judged it)
//! times its velocity (the outlets reporting it, each counting less as its latest report ages).
//! With no new reports a story slows and sinks.

use chrono::Duration;

use crate::engine::model::{Item, Time};
use crate::engine::situations::reported;
use crate::engine::tier::Tier;

/// An outlet's report counts half after this many hours.
const HALF_LIFE: f64 = 6.0;
/// The velocity of a story still moving: one outlet's report, just in.
const MOVING: f64 = 1.0;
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

fn reaches_far(reach: Tier) -> bool {
    matches!(reach, Tier::Flash | Tier::Priority)
}

pub fn velocity(reports: &[Item], now: Time) -> f64 {
    let hours = |at: Time| (now - at).num_seconds().max(0) as f64 / 3600.0;
    reported(reports, Time::max).into_iter().map(|at| 0.5_f64.powf(hours(at) / HALF_LIFE)).sum()
}

/// How many outlets have picked a story up lately, and whether it's breaking: it reaches far,
/// and those are several and most of its outlets.
pub fn pickup(reach: Tier, reports: &[Item], now: Time) -> (usize, bool) {
    let first = reported(reports, Time::min);
    let joined = first.iter().filter(|&&at| now - at <= lately()).count();
    (joined, reaches_far(reach) && joined >= BREAKING && joined * 2 > first.len())
}

/// Stories, `(reach, velocity, story)` of each, in the order they stand: the most momentum
/// first, but a routine story never leads while one that reaches further is still moving.
pub fn order<T>(mut stories: Vec<(Tier, f64, T)>) -> Vec<T> {
    let momentum = |s: &(Tier, f64, T)| mass(s.0) * s.1;
    stories.sort_by(|a, b| momentum(b).total_cmp(&momentum(a)));
    if let Some(lead) = stories.iter().position(|s| reaches_far(s.0) && s.1 >= MOVING) {
        stories[..=lead].rotate_right(1);
    }
    stories.into_iter().map(|s| s.2).collect()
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
        assert_eq!(velocity(&story, at(0)), 2.0);
        assert_eq!(velocity(&story, at(6)), 1.0);
    }

    #[test]
    fn breaking_is_several_outlets_at_once() {
        let fresh = reports(&[("bbc", 8), ("ap", 9), ("npr", 10)]);
        assert!(pickup(Tier::Priority, &fresh, at(10)).1);
        assert!(!pickup(Tier::Routine, &fresh, at(10)).1);
        assert!(!pickup(Tier::Priority, &reports(&[("bbc", 9), ("ap", 10)]), at(10)).1, "two could be chance");
        let old = reports(&[("bbc", 0), ("ap", 0), ("npr", 0), ("dw", 9), ("cna", 9), ("scmp", 10)]);
        assert_eq!(pickup(Tier::Priority, &old, at(10)), (3, false));
    }

    #[test]
    fn a_routine_story_leads_only_when_nothing_further_reaching_moves() {
        assert_eq!(order(vec![(Tier::Routine, 5.0, 'a'), (Tier::Routine, 4.5, 'b'), (Tier::Priority, 2.0, 'c')]), ['c', 'a', 'b']);
        assert_eq!(order(vec![(Tier::Routine, 5.0, 'a'), (Tier::Priority, 0.5, 'b')]), ['a', 'b'], "it has all but stopped");
        assert_eq!(order(vec![(Tier::Priority, 1.5, 'a'), (Tier::Flash, 3.0, 'b'), (Tier::Routine, 1.0, 'c')]), ['b', 'a', 'c']);
    }
}
