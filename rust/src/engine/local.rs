//! Hong Kong's own news, in Chinese: which reports are of one event, by the pairs of
//! characters they share (cluster.rs reads English words). Most events here have one outlet.

use crate::engine::model::Item;
use crate::engine::text::{Terms, cosine, tfidf};

const SUMMARY_CHARS: usize = 60;
const ALIKE: f64 = 0.15;

fn pairs(a: &Item) -> Terms {
    let text = a.title.chars().chain(a.summary().chars().take(SUMMARY_CHARS));
    let kept: Vec<char> = text.filter(|c| c.is_alphanumeric()).collect();
    let mut out = Terms::new();
    for pair in kept.windows(2) {
        *out.entry(pair.iter().collect()).or_insert(0) += 1;
    }
    out
}

/// The reports grouped into events, each event's newest first. The two groups most alike join
/// first, by how alike their reports are on average: one report like two others doesn't make
/// one event of three car crashes.
pub fn groups(items: &[Item]) -> Vec<Vec<Item>> {
    let vectors = tfidf(&items.iter().map(pairs).collect::<Vec<_>>());
    let mut events: Vec<Vec<usize>> = (0..items.len()).map(|i| vec![i]).collect();
    // How alike every two events' reports are, summed.
    let mut alike: Vec<Vec<f64>> = vectors.iter().map(|a| vectors.iter().map(|b| cosine(a, b)).collect()).collect();
    loop {
        let mut best = (ALIKE, None);
        for i in 0..events.len() {
            for j in 0..i {
                let average = alike[i][j] / (events[i].len() * events[j].len()) as f64;
                if average >= best.0 {
                    best = (average, Some((i, j)));
                }
            }
        }
        let Some((from, to)) = best.1 else { break };
        let joined = events.remove(from);
        events[to].extend(joined);
        let sums = alike.remove(from);
        for (sum, more) in alike[to].iter_mut().zip(&sums) {
            *sum += more;
        }
        for row in &mut alike {
            row[to] += row[from];
            row.remove(from);
        }
    }
    let newest_first = |event: Vec<usize>| {
        let mut group: Vec<Item> = event.into_iter().map(|i| items[i].clone()).collect();
        group.sort_by_key(|a| std::cmp::Reverse((a.published, a.id)));
        group
    };
    events.into_iter().map(newest_first).collect()
}

/// The report an event goes by: the newest that says more than its title, else the newest.
pub fn lead(group: &[Item]) -> &Item {
    group.iter().find(|a| !a.summary().is_empty()).unwrap_or(&group[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(titles: &[(&str, &str)]) -> Vec<Vec<i64>> {
        let items: Vec<Item> = titles
            .iter()
            .enumerate()
            .map(|(n, (source, title))| Item {
                id: n as i64, source: (*source).into(), outlet: (*source).into(), title: (*title).into(), summary: None, url: String::new(),
                published: chrono::DateTime::from_timestamp(1_792_000_000 + n as i64, 0).unwrap(),
            })
            .collect();
        groups(&items).iter().map(|g| g.iter().map(|a| a.id).collect()).collect()
    }

    #[test]
    fn three_crashes_are_three_events() {
        let titles = [
            ("mingpao", "青朗公路私家車失控撞石壆 五旬男司機陷昏迷送院不治"),
            ("oncc", "中半山的士自炒撞壆 司機輕傷一度被困"),
            ("oncc", "秀茂坪男子捱的士撞 頭傷昏迷送院搶救"),
            ("oncc", "青朗公路私家車自炒撞壆 司機昏迷送院搶救不治"),
            ("now", "秀茂坪老翁被的士撞倒昏迷送院 司機涉危駕被捕"),
            ("rthk-local", "天文台發出霜凍警告"),
        ];
        assert_eq!(events(&titles), [vec![3, 0], vec![1], vec![4, 2], vec![5]]);
    }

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
        assert_eq!(events(&titles), [vec![1, 0], vec![4, 2], vec![3], vec![5]]);
    }
}
