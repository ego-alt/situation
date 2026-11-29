//! The outlets Situation reads (sources.py): each one's weight toward a story's breadth,
//! whether its feed is in front-page order, and the newsroom it belongs to.

#[allow(dead_code)] // url, via_google and skip are for fetching (phase 3)
pub struct Source {
    pub key: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub weight: f64,
    pub ordered: bool,
    pub outlet: &'static str,
    pub via_google: bool,
    pub skip: &'static str,
}

const fn src(key: &'static str, name: &'static str, url: &'static str) -> Source {
    Source { key, name, url, weight: 1.0, ordered: false, outlet: key, via_google: false, skip: "" }
}

pub static SOURCES: &[Source] = &[
    Source { via_google: true, ..src("reuters", "Reuters", "https://news.google.com/rss/search?q=when:1d+site:reuters.com/world&hl=en-US&gl=US&ceid=US:en") },
    Source { via_google: true, ..src("ap", "AP", "https://news.google.com/rss/search?q=when:1d+site:apnews.com&hl=en-US&gl=US&ceid=US:en") },
    Source { ordered: true, ..src("bbc", "BBC", "https://feeds.bbci.co.uk/news/world/rss.xml") },
    Source { ordered: true, ..src("guardian", "The Guardian", "https://www.theguardian.com/world/rss") },
    Source { ordered: true, ..src("nyt", "New York Times", "https://rss.nytimes.com/services/xml/rss/nyt/World.xml") },
    src("aljazeera", "Al Jazeera", "https://www.aljazeera.com/xml/rss/all.xml"),
    src("france24", "France 24", "https://www.france24.com/en/rss"),
    src("dw", "DW", "https://rss.dw.com/rdf/rss-en-top"),
    src("npr", "NPR", "https://feeds.npr.org/1004/rss.xml"),
    Source { ordered: true, ..src("lemonde", "Le Monde", "https://www.lemonde.fr/en/rss/une.xml") },
    src("euronews", "Euronews", "https://www.euronews.com/rss"),
    Source { weight: 0.8, skip: r"/videos?/", ..src("bloomberg", "Bloomberg", "https://feeds.bloomberg.com/politics/news.rss") },
    Source { weight: 0.8, ..src("scmp", "SCMP", "https://www.scmp.com/rss/91/feed") },
    Source { weight: 0.6, outlet: "scmp", ..src("scmp-hk", "SCMP Hong Kong", "https://www.scmp.com/rss/2/feed") },
    Source { weight: 0.6, ..src("rthk", "RTHK", "https://rthk9.rthk.hk/rthk/news/rss/e_expressnews_elocal.xml") },
    Source { weight: 0.6, ..src("taipeitimes", "Taipei Times", "https://www.taipeitimes.com/xml/index.rss") },
    Source { weight: 0.8, ..src("cna", "CNA", "https://www.channelnewsasia.com/rssfeeds/8395986") },
];

pub fn by_key(key: &str) -> Option<&'static Source> {
    SOURCES.iter().find(|s| s.key == key)
}
