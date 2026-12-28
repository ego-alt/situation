//! Everything Situation reads from outside, in this one file: the news outlets, then every
//! other service. Reading and making sense of them is ingest/ (the news and the live layers)
//! and dispatch/ (the issue). How often each is read belongs to the loop that reads it
//! (server/job.rs, ingest/live/).

/// A place Situation reads from.
pub struct Endpoint {
    /// Its key: source_status's, and the logs'.
    pub key: &'static str,
    /// Its name, as the page credits it.
    pub name: &'static str,
    pub url: &'static str,
}

use crate::ingest::feed::{self, Entry};

// ---------- the news outlets ----------

/// An outlet's feed.
pub struct Feed {
    pub key: &'static str,
    /// The outlet its articles count for: its own key, or the feed of an outlet with several.
    pub of: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    /// Hong Kong's own news, in Chinese: LOCAL on the page.
    pub local: bool,
    /// Its items all link to one page.
    pub one_page: bool,
    /// The links in it that aren't articles.
    pub skip: &'static str,
    /// How it's read: RSS or Atom, or a site's own page data where it has no feed.
    pub parse: fn(&[u8]) -> Vec<Entry>,
}

impl Feed {
    /// Read through a Google News search of its site: titles only.
    pub fn via_google(&self) -> bool {
        self.url.starts_with("https://news.google.com/")
    }
}

const fn world(key: &'static str, name: &'static str, url: &'static str) -> Feed {
    Feed { key, of: key, name, url, local: false, one_page: false, skip: "", parse: feed::parse }
}

const fn local(key: &'static str, name: &'static str, url: &'static str) -> Feed {
    Feed { local: true, ..world(key, name, url) }
}

/// Another feed of an outlet's, read as that outlet: one story in two of them is one outlet's.
const fn also(outlet: Feed, key: &'static str, url: &'static str) -> Feed {
    Feed { key, url, ..outlet }
}

const BLOOMBERG: Feed = Feed { skip: r"/videos?/", ..world("bloomberg", "Bloomberg", "https://www.bloomberg.com/feeds/politics/news.rss") };

/// The last day of a site's articles, or a section's, from Google News.
macro_rules! google {
    (en, $site:literal) => { concat!("https://news.google.com/rss/search?q=when:1d+site:", $site, "&hl=en-US&gl=US&ceid=US:en") };
    (hk, $site:literal) => { concat!("https://news.google.com/rss/search?q=when:1d+site:", $site, "&hl=zh-HK&gl=HK&ceid=HK:zh-Hant") };
}

pub static FEEDS: &[Feed] = &[
    // the world
    world("reuters", "Reuters", google!(en, "reuters.com/world")),
    world("ap", "AP", google!(en, "apnews.com")),
    world("cnn", "CNN", google!(en, "cnn.com")),
    world("bbc", "BBC", "https://feeds.bbci.co.uk/news/world/rss.xml"),
    world("guardian", "The Guardian", "https://www.theguardian.com/world/rss"),
    world("nyt", "New York Times", "https://rss.nytimes.com/services/xml/rss/nyt/World.xml"),
    world("wapo", "Washington Post", "https://feeds.washingtonpost.com/rss/world"),
    world("ft", "Financial Times", "https://www.ft.com/world?format=rss"),
    world("france24", "France 24", "https://www.france24.com/en/rss"),
    world("dw", "DW", "https://rss.dw.com/rdf/rss-en-top"),
    world("npr", "NPR", "https://feeds.npr.org/1004/rss.xml"),
    world("lemonde", "Le Monde", "https://www.lemonde.fr/en/rss/une.xml"),
    world("euronews", "Euronews", "https://www.euronews.com/rss"),
    BLOOMBERG,
    also(BLOOMBERG, "bloomberg-markets", "https://feeds.bloomberg.com/markets/news.rss"),
    also(BLOOMBERG, "bloomberg-economics", "https://feeds.bloomberg.com/economics/news.rss"),
    world("scmp", "SCMP", "https://www.scmp.com/rss/91/feed/"),
    world("nikkei", "Nikkei Asia", google!(en, "asia.nikkei.com")),
    world("cna", "CNA", "https://www.channelnewsasia.com/rssfeeds/8395986"),
    // Hong Kong
    local("rthk-local", "香港電台", "https://rthk9.rthk.hk/rthk/news/rss/c_expressnews_clocal.xml"),
    local("mingpao", "明報", "https://news.mingpao.com/rss/ins/s00001.xml"),
    local("yahoo-hk", "Yahoo 新聞", "https://hk.news.yahoo.com/rss/hong-kong"),
    local("collective", "集誌社", "https://thecollectivehk.com/feed/"),
    local("bastille", "巴士的報", "https://www.bastillepost.com/hongkong/feed"),
    local("oncc", "東網", google!(hk, "hk.on.cc/hk/bkn/cnt/news")),
    local("stheadline", "星島頭條", google!(hk, "stheadline.com/society")),
    local("now", "Now 新聞", google!(hk, "news.now.com/home/local")),
    Feed { parse: feed::parse_hk01, ..local("hk01", "香港01", "https://web-data.api.hk01.com/v2/page/zone/1?bucketId=00000") },
    Feed { one_page: true, ..local("hko", "天文台", "https://rss.weather.gov.hk/rss/WeatherWarningSummaryv2_uc.xml") },
];

pub fn by_key(key: &str) -> Option<&'static Feed> {
    FEEDS.iter().find(|s| s.key == key)
}

/// The outlet's name, or its key when it's no longer read.
pub fn name(key: &str) -> &str {
    by_key(key).map_or(key, |s| s.name)
}

pub fn is_local(key: &str) -> bool {
    by_key(key).is_some_and(|s| s.local)
}

/// The SQL condition for the articles of the world's news, leaving out Hong Kong's own.
pub fn world_only() -> String {
    let keys: Vec<String> = FEEDS.iter().filter(|s| s.local).map(|s| format!("'{}'", s.key)).collect();
    format!("articles.source NOT IN ({})", keys.join(", "))
}

// ---------- the news (besides the outlets) ----------

/// Wikipedia's "In the news" box: a few items a day picked by editors with a high, global
/// bar, and an "Ongoing" list of long-running situations (ingest/fetch.rs, engine/ongoing.rs).
pub const WIKIPEDIA_ITN: Endpoint = Endpoint {
    key: "itn",
    name: "Wikipedia's In the news",
    url: "https://en.wikipedia.org/w/api.php?action=parse&page=Template:In_the_news&prop=text&format=json&formatversion=2",
};

// ---------- disasters (ingest/signals.rs) ----------

/// GDACS: the UN and EU's alerts for earthquakes, cyclones, eruptions and floods.
pub const GDACS: Endpoint = Endpoint { key: "gdacs", name: "GDACS", url: "https://www.gdacs.org/gdacsapi/api/events/geteventlist/SEARCH" };
/// USGS: the week's earthquakes of magnitude 4.5 and up.
pub const USGS: Endpoint = Endpoint { key: "usgs", name: "USGS", url: "https://earthquake.usgs.gov/earthquakes/feed/v1.0/summary/4.5_week.geojson" };

// ---------- the live layers (ingest/live/) ----------

/// Tzeva Adom's places (Hebrew name, English name, position), read once a day.
pub const TZEVA_ADOM_PLACES: Endpoint = Endpoint { key: "places", name: "Tzeva Adom", url: "https://www.tzevaadom.co.il/static/cities.json" };
/// Tzeva Adom's latest alerts. Israel's own (oref.org.il) refuses requests from abroad.
pub const TZEVA_ADOM_ALERTS: Endpoint = Endpoint { key: "sirens", name: "Tzeva Adom", url: "https://api.tzevaadom.co.il/alerts-history" };
/// Ukraine's air-raid alert map by region (Vadym Klymenko's), as ubilling mirrors it.
pub const UKRAINE_ALERTS: Endpoint = Endpoint { key: "ukraine", name: "ubilling", url: "https://ubilling.net.ua/aerialalerts/" };
/// Georgia Tech's IODA: countries' internet reachability. Its certificate chains to a root
/// Debian bookworm predates, which support/http.rs adds.
pub const IODA_ALERTS: Endpoint = Endpoint { key: "outages", name: "IODA", url: "https://api.ioda.inetintel.cc.gatech.edu/v2/outages/alerts" };
/// gpsjam.org's list of days it has maps for.
pub const GPSJAM_MANIFEST: Endpoint = Endpoint { key: "jamming", name: "gpsjam.org", url: "https://gpsjam.org/data/manifest.csv" };
/// gpsjam.org's maps, one a day: this, then "<day>-h3_4.csv".
pub const GPSJAM_DAYS: Endpoint = Endpoint { key: "jamming", name: "gpsjam.org", url: "https://gpsjam.org/data/" };
/// adsb.lol: military aircraft broadcasting their positions (ODbL).
pub const ADSB_MILITARY: Endpoint = Endpoint { key: "aircraft", name: "adsb.lol", url: "https://api.adsb.lol/v2/mil" };

// ---------- Dispatch (dispatch/) ----------

/// The Cleveland Museum of Art's open-access collection: the print (dispatch/sections/).
pub const CLEVELAND_ART: Endpoint = Endpoint { key: "print:cma", name: "Cleveland Museum of Art", url: "https://openaccess-api.clevelandart.org/api/artworks/" };
/// Wikidata: the birds with a picture and a Latin name (dispatch/sections/).
pub const WIKIDATA: Endpoint = Endpoint { key: "bird:wiki", name: "Wikidata", url: "https://query.wikidata.org/sparql" };
/// Wikipedia's page summaries, in English: the bird's (dispatch/sections/).
pub const WIKIPEDIA_SUMMARY: Endpoint = Endpoint { key: "bird:wiki", name: "Wikipedia", url: "https://en.wikipedia.org/api/rest_v1/page/summary/" };
/// Chinese Wikipedia: the bird's Chinese name (dispatch/sections/).
pub const WIKIPEDIA_ZH: Endpoint = Endpoint { key: "bird:wiki", name: "Wikipedia", url: "https://zh.wikipedia.org/w/api.php" };
/// Wikimedia Commons: the bird's photograph and its credit (dispatch/sections/).
pub const WIKIMEDIA_COMMONS: Endpoint = Endpoint { key: "bird:wiki", name: "Wikimedia Commons", url: "https://commons.wikimedia.org/w/api.php" };
/// iNaturalist: which birds people take for which (dispatch/sections/), its sightings being
/// named by several people each.
pub const INATURALIST: Endpoint = Endpoint { key: "bird:alike", name: "iNaturalist", url: "https://api.inaturalist.org/v1/" };
/// The IFSC's climbing World Cups and Championships (dispatch/sections/).
pub const IFSC_CALENDAR: Endpoint = Endpoint {
    key: "dates:climbing",
    name: "the climbing calendar",
    url: "https://github.com/sportclimbing/ifsc-calendar/releases/latest/download/IFSC-World-Cups-and-World-Championships.json",
};
/// ESPN's UFC schedule (dispatch/sections/).
pub const ESPN_UFC: Endpoint = Endpoint { key: "dates:ufc", name: "the UFC’s schedule", url: "https://site.api.espn.com/apis/site/v2/sports/mma/ufc/scoreboard" };
/// Polymarket's events, searched for the day's question (dispatch/forecast/; only read, nothing traded).
pub const POLYMARKET_EVENTS: Endpoint = Endpoint { key: "forecast", name: "Polymarket", url: "https://gamma-api.polymarket.com/events" };
/// One Polymarket market, by id: this, then the id (dispatch/forecast/).
pub const POLYMARKET_MARKET: Endpoint = Endpoint { key: "forecast", name: "Polymarket", url: "https://gamma-api.polymarket.com/markets/" };

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_outlets_other_feeds_count_as_it() {
        let of: Vec<_> = FEEDS.iter().filter(|f| f.of == "bloomberg").map(|f| f.key).collect();
        assert_eq!(of, ["bloomberg", "bloomberg-markets", "bloomberg-economics"]);
        assert!(FEEDS.iter().all(|f| by_key(f.of).is_some()));
    }
}
