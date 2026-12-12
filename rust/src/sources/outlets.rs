//! The news Situation reads: each outlet's feed (key, name and url as every source has, see
//! [`super::Endpoint`]), its weight toward a story's breadth, whether it's in front-page
//! order, the newsroom it belongs to (one outlet can have two feeds), whether it comes through
//! Google News, and the links in it that aren't articles.

pub struct Feed {
    pub key: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub weight: f64,
    pub ordered: bool,
    pub outlet: &'static str,
    pub via_google: bool,
    pub skip: &'static str,
}

const fn feed(key: &'static str, name: &'static str, url: &'static str) -> Feed {
    Feed { key, name, url, weight: 1.0, ordered: false, outlet: key, via_google: false, skip: "" }
}

pub static FEEDS: &[Feed] = &[
    Feed { via_google: true, ..feed("reuters", "Reuters", "https://news.google.com/rss/search?q=when:1d+site:reuters.com/world&hl=en-US&gl=US&ceid=US:en") },
    Feed { via_google: true, ..feed("ap", "AP", "https://news.google.com/rss/search?q=when:1d+site:apnews.com&hl=en-US&gl=US&ceid=US:en") },
    Feed { ordered: true, ..feed("bbc", "BBC", "https://feeds.bbci.co.uk/news/world/rss.xml") },
    Feed { ordered: true, ..feed("guardian", "The Guardian", "https://www.theguardian.com/world/rss") },
    Feed { ordered: true, ..feed("nyt", "New York Times", "https://rss.nytimes.com/services/xml/rss/nyt/World.xml") },
    feed("aljazeera", "Al Jazeera", "https://www.aljazeera.com/xml/rss/all.xml"),
    feed("france24", "France 24", "https://www.france24.com/en/rss"),
    feed("dw", "DW", "https://rss.dw.com/rdf/rss-en-top"),
    feed("npr", "NPR", "https://feeds.npr.org/1004/rss.xml"),
    Feed { ordered: true, ..feed("lemonde", "Le Monde", "https://www.lemonde.fr/en/rss/une.xml") },
    feed("euronews", "Euronews", "https://www.euronews.com/rss"),
    Feed { weight: 0.8, skip: r"/videos?/", ..feed("bloomberg", "Bloomberg", "https://www.bloomberg.com/feeds/politics/news.rss") },
    Feed { weight: 0.8, ..feed("scmp", "SCMP", "https://www.scmp.com/rss/91/feed/") },
    Feed { weight: 0.6, outlet: "scmp", ..feed("scmp-hk", "SCMP Hong Kong", "https://www.scmp.com/rss/2/feed/") },
    Feed { weight: 0.6, ..feed("rthk", "RTHK", "https://rthk9.rthk.hk/rthk/news/rss/e_expressnews_elocal.xml") },
    Feed { weight: 0.6, ..feed("taipeitimes", "Taipei Times", "https://www.taipeitimes.com/xml/index.rss") },
    Feed { weight: 0.8, ..feed("cna", "CNA", "https://www.channelnewsasia.com/rssfeeds/8395986") },
];

pub fn by_key(key: &str) -> Option<&'static Feed> {
    FEEDS.iter().find(|s| s.key == key)
}
