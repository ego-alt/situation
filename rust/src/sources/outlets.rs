//! The news Situation reads: each outlet's feed (key, name and url as every source has, see
//! [`super::Endpoint`]), the newsroom it belongs to, whether it comes through
//! Google News, whether it's Hong Kong's own news (LOCAL on the page), whether its items all
//! link to one page, and the links in it that aren't articles.

pub struct Feed {
    pub key: &'static str,
    pub name: &'static str,
    pub url: &'static str,
    pub outlet: &'static str,
    pub via_google: bool,
    pub local: bool,
    pub one_page: bool,
    pub skip: &'static str,
}

const fn feed(key: &'static str, name: &'static str, url: &'static str) -> Feed {
    Feed { key, name, url, outlet: key, via_google: false, local: false, one_page: false, skip: "" }
}

pub static FEEDS: &[Feed] = &[
    Feed { via_google: true, ..feed("reuters", "Reuters", "https://news.google.com/rss/search?q=when:1d+site:reuters.com/world&hl=en-US&gl=US&ceid=US:en") },
    Feed { via_google: true, ..feed("ap", "AP", "https://news.google.com/rss/search?q=when:1d+site:apnews.com&hl=en-US&gl=US&ceid=US:en") },
    feed("bbc", "BBC", "https://feeds.bbci.co.uk/news/world/rss.xml"),
    feed("guardian", "The Guardian", "https://www.theguardian.com/world/rss"),
    feed("nyt", "New York Times", "https://rss.nytimes.com/services/xml/rss/nyt/World.xml"),
    feed("aljazeera", "Al Jazeera", "https://www.aljazeera.com/xml/rss/all.xml"),
    feed("france24", "France 24", "https://www.france24.com/en/rss"),
    feed("dw", "DW", "https://rss.dw.com/rdf/rss-en-top"),
    feed("npr", "NPR", "https://feeds.npr.org/1004/rss.xml"),
    feed("lemonde", "Le Monde", "https://www.lemonde.fr/en/rss/une.xml"),
    feed("euronews", "Euronews", "https://www.euronews.com/rss"),
    Feed { skip: r"/videos?/", ..feed("bloomberg", "Bloomberg", "https://www.bloomberg.com/feeds/politics/news.rss") },
    feed("scmp", "SCMP", "https://www.scmp.com/rss/91/feed/"),
    feed("taipeitimes", "Taipei Times", "https://www.taipeitimes.com/xml/index.rss"),
    feed("cna", "CNA", "https://www.channelnewsasia.com/rssfeeds/8395986"),
    Feed { local: true, ..feed("rthk-local", "香港電台", "https://rthk9.rthk.hk/rthk/news/rss/c_expressnews_clocal.xml") },
    Feed { local: true, ..feed("mingpao", "明報", "https://news.mingpao.com/rss/ins/s00001.xml") },
    Feed { local: true, ..feed("yahoo-hk", "Yahoo 新聞", "https://hk.news.yahoo.com/rss/hong-kong") },
    Feed { local: true, ..feed("collective", "集誌社", "https://thecollectivehk.com/feed/") },
    Feed { local: true, one_page: true, ..feed("hko", "天文台", "https://rss.weather.gov.hk/rss/WeatherWarningSummaryv2_uc.xml") },
];

pub fn by_key(key: &str) -> Option<&'static Feed> {
    FEEDS.iter().find(|s| s.key == key)
}

pub fn is_local(key: &str) -> bool {
    by_key(key).is_some_and(|s| s.local)
}

/// The SQL condition for the articles of the world's news, leaving out Hong Kong's own.
pub fn world_only() -> String {
    let keys: Vec<String> = FEEDS.iter().filter(|s| s.local).map(|s| format!("'{}'", s.key)).collect();
    format!("articles.source NOT IN ({})", keys.join(", "))
}
