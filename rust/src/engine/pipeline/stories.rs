//! Stories as the database keeps them: read whole, and written back one way each.

use std::collections::HashMap;

use anyhow::Result;
use rusqlite::{Connection, params};

use crate::engine::model::{Item, Place, Time};
use crate::engine::situations;
use crate::engine::tier::Tier;
use crate::geo::{country_place, projection::project};
use crate::support::db;
use crate::support::db::t;

use super::articles::Article;

/// A story as read from and written to the stories table.
#[derive(Clone, Debug)]
pub struct Story {
    pub id: Option<i64>,
    pub headline: String,
    pub tier: Tier,
    /// how far a Hong Kong story reaches in the city, once the model has said
    pub reach: Option<Tier>,
    pub outlets: i64,
    pub itn: Option<String>,
    pub iso: Option<String>,
    pub place: Option<String>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub first_seen: Option<Time>,
    pub newest: Option<Time>,
    pub closed: bool,
    pub shown: bool,
    pub running: bool,
    /// the running story it's part of
    pub run_id: Option<i64>,
    /// its articles' ids, most typical first
    pub articles: Vec<i64>,
}

pub const STORY_COLUMNS: &str = "stories.id, stories.headline, stories.tier, stories.outlets, \
    stories.itn, stories.iso, stories.place, stories.lat, stories.lon, stories.first_seen, \
    stories.newest, stories.closed, stories.shown, stories.running, stories.run_id, stories.reach";

pub fn story_row(r: &rusqlite::Row) -> rusqlite::Result<Story> {
    Ok(Story {
        id: Some(r.get(0)?),
        headline: r.get(1)?,
        tier: r.get(2)?,
        outlets: r.get(3)?,
        itn: r.get(4)?,
        iso: r.get(5)?,
        place: r.get(6)?,
        lat: r.get(7)?,
        lon: r.get(8)?,
        first_seen: db::opt_time(r.get(9)?),
        newest: db::opt_time(r.get(10)?),
        closed: r.get(11)?,
        shown: r.get(12)?,
        running: r.get(13)?,
        run_id: r.get(14)?,
        reach: r.get(15)?,
        articles: vec![],
    })
}

impl Story {
    /// How far it reaches: a Hong Kong story the model hasn't read counts as routine.
    pub fn impact(&self) -> Tier {
        if self.tier == Tier::Local { self.reach.unwrap_or(Tier::Routine) } else { self.tier }
    }
    pub(super) fn new(running: bool, now: Time) -> Story {
        Story {
            id: None, headline: String::new(), tier: Tier::None, reach: None, outlets: 0, itn: None, iso: None,
            place: None, lat: None, lon: None, first_seen: Some(now), newest: None, closed: false,
            shown: false, running, run_id: None, articles: vec![],
        }
    }
    /// Where it is on the map.
    pub fn point(&self) -> Option<(f64, f64)> {
        Some(project(self.lon?, self.lat?))
    }
    /// Its articles, in its own order.
    pub fn members<'a>(&'a self, articles: &'a HashMap<i64, Article>) -> impl Iterator<Item = &'a Article> {
        self.articles.iter().filter_map(|id| articles.get(id))
    }
    /// Its articles, as items.
    pub fn reports(&self, articles: &HashMap<i64, Article>) -> Vec<Item> {
        self.members(articles).map(Article::as_item).collect()
    }
    /// What a regrouping says of it (the only place a tier is set).
    pub(super) fn fill(&mut self, group: &[Item], headline: String, tier: Tier, country: Option<&str>) {
        self.outlets = situations::outlets(group) as i64;
        self.newest = group.iter().map(|a| a.published).max();
        self.articles = group.iter().map(|a| a.id).collect();
        self.set_place(country.and_then(country_place));
        self.headline = headline;
        self.tier = tier;
        self.shown = self.shown || tier != Tier::None;
    }
    fn set_place(&mut self, place: Option<Place>) {
        (self.lat, self.lon) = place.as_ref().map(|p| (p.lat, p.lon)).unzip();
        (self.iso, self.place) = place.map(|p| (p.iso, p.name)).unzip();
    }
}

/// Each story's article ids, in article id order (the story_articles key), the order the
/// page and the situations see a story's articles in once a regrouping has let go of it.
pub fn story_article_ids(conn: &Connection, story_ids: &[i64]) -> Result<HashMap<i64, Vec<i64>>> {
    let mut out: HashMap<i64, Vec<i64>> = HashMap::new();
    if story_ids.is_empty() {
        return Ok(out);
    }
    let marks = vec!["?"; story_ids.len()].join(",");
    let mut stmt =
        conn.prepare(&format!("SELECT story_id, article_id FROM story_articles WHERE story_id IN ({marks}) ORDER BY story_id, article_id"))?;
    let rows = stmt.query_map(rusqlite::params_from_iter(story_ids), |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
    for row in rows {
        let (s, a) = row?;
        out.entry(s).or_default().push(a);
    }
    Ok(out)
}

pub fn load_stories(conn: &Connection, sql_where: &str, p: impl rusqlite::Params) -> Result<Vec<Story>> {
    let mut stmt = conn.prepare(&format!("SELECT {STORY_COLUMNS} FROM stories {sql_where}"))?;
    let mut stories = stmt.query_map(p, story_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    let ids: Vec<i64> = stories.iter().filter_map(|s| s.id).collect();
    let arts = story_article_ids(conn, &ids)?;
    for s in &mut stories {
        s.articles = arts.get(&s.id.unwrap()).cloned().unwrap_or_default();
    }
    Ok(stories)
}

// ---------- the writes a regrouping makes ----------

pub(super) fn insert_story(conn: &Connection, s: &mut Story) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO stories (headline, tier, outlets, itn, iso, place, lat, lon, first_seen, newest, \
         closed, running, run_id, shown, reach) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )?
    .execute(params![s.headline, s.tier, s.outlets, s.itn, s.iso, s.place, s.lat, s.lon,
                s.first_seen.map(t), s.newest.map(t), s.closed, s.running, s.run_id, s.shown, s.reach])?;
    s.id = Some(conn.last_insert_rowid());
    Ok(())
}

pub(super) fn update_story(conn: &Connection, s: &Story) -> Result<()> {
    conn.prepare_cached(
        "UPDATE stories SET headline = ?, tier = ?, outlets = ?, itn = ?, iso = ?, place = ?, lat = ?, \
         lon = ?, first_seen = ?, newest = ?, closed = ?, running = ?, run_id = ?, shown = ?, reach = ? WHERE id = ?",
    )?
    .execute(params![s.headline, s.tier, s.outlets, s.itn, s.iso, s.place, s.lat, s.lon,
                s.first_seen.map(t), s.newest.map(t), s.closed, s.running, s.run_id, s.shown, s.reach, s.id])?;
    Ok(())
}

pub(super) fn write_articles(conn: &Connection, s: &Story) -> Result<()> {
    conn.prepare_cached("DELETE FROM story_articles WHERE story_id = ?")?.execute([s.id])?;
    let mut stmt = conn.prepare_cached("INSERT OR IGNORE INTO story_articles (story_id, article_id) VALUES (?, ?)")?;
    for a in &s.articles {
        stmt.execute(params![s.id, a])?;
    }
    Ok(())
}

pub(super) fn delete_story(conn: &Connection, s: &Story) -> Result<()> {
    conn.prepare_cached("DELETE FROM story_articles WHERE story_id = ?")?.execute([s.id])?;
    conn.prepare_cached("DELETE FROM stories WHERE id = ?")?.execute([s.id])?;
    Ok(())
}

/// A running story's events less the closed ones an open one has taken over: when an event
/// regroups under a new id, the old one is closed but stays in the running story, and it would
/// show the same headline twice. Those that closed by leaving the window stay, as its history.
pub fn current(events: Vec<Story>) -> Vec<Story> {
    let held: std::collections::HashSet<i64> = events.iter().filter(|e| !e.closed).flat_map(|e| e.articles.iter().copied()).collect();
    events.into_iter().filter(|e| !e.closed || !e.articles.iter().any(|a| held.contains(a))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_event_taken_over_by_an_open_one_leaves_its_running_story() {
        let now = crate::support::db::now_utc();
        let event = |id: i64, closed: bool, articles: &[i64]| Story { id: Some(id), closed, articles: articles.to_vec(), ..Story::new(false, now) };
        let kept = current(vec![event(2, false, &[1, 2, 3]), event(1, true, &[1, 2]), event(0, true, &[9])]);
        assert_eq!(kept.iter().map(|e| e.id.unwrap()).collect::<Vec<_>>(), [2, 0]);
    }
}

