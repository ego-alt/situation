//! The outlets Situation reads: each one's weight toward a story's breadth,
//! whether its feed is in front-page order, and the newsroom it belongs to.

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
    Source { weight: 0.8, skip: r"/videos?/", ..src("bloomberg", "Bloomberg", "https://www.bloomberg.com/feeds/politics/news.rss") },
    Source { weight: 0.8, ..src("scmp", "SCMP", "https://www.scmp.com/rss/91/feed/") },
    Source { weight: 0.6, outlet: "scmp", ..src("scmp-hk", "SCMP Hong Kong", "https://www.scmp.com/rss/2/feed/") },
    Source { weight: 0.6, ..src("rthk", "RTHK", "https://rthk9.rthk.hk/rthk/news/rss/e_expressnews_elocal.xml") },
    Source { weight: 0.6, ..src("taipeitimes", "Taipei Times", "https://www.taipeitimes.com/xml/index.rss") },
    Source { weight: 0.8, ..src("cna", "CNA", "https://www.channelnewsasia.com/rssfeeds/8395986") },
];

pub fn by_key(key: &str) -> Option<&'static Source> {
    SOURCES.iter().find(|s| s.key == key)
}

/// Wikipedia's "In the news" box: a few items a day picked by editors with a high, global
/// bar, and an "Ongoing" list of long-running situations.
pub const ITN_URL: &str =
    "https://en.wikipedia.org/w/api.php?action=parse&page=Template:In_the_news&prop=text&format=json&formatversion=2";

static EM: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)<(/?)em>").unwrap());
static REF: std::sync::LazyLock<fancy_regex::Regex> =
    std::sync::LazyLock::new(|| fancy_regex::Regex::new(r"(?i)(?<=[^\d\s])<sup>[\d,\u2013\u2012-]+</sup>").unwrap());
static KEEP: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"(?i)</?(?:i|sub|sup)>").unwrap());
static ANY_TAG: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"<[^>]*>").unwrap());

/// html.escape(s, quote=False).
pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Plain text, safe to put in a page, keeping only italics, sub- and superscripts (sources.clean).
pub fn clean(raw: Option<&str>) -> String {
    let text = crate::news::unescape(raw.unwrap_or(""));
    let text = EM.replace_all(&text, "<${1}i>");
    // reference numbers ("well-being<sup>1</sup>") point to a list that isn't here
    let text = REF.replace_all(&text, "").into_owned();
    let mut out = String::new();
    let mut last = 0;
    for m in KEEP.find_iter(&text) {
        out.push_str(&escape(&ANY_TAG.replace_all(&text[last..m.start()], " ")));
        out.push_str(&m.as_str().to_lowercase());
        last = m.end();
    }
    out.push_str(&escape(&ANY_TAG.replace_all(&text[last..], " ")));
    crate::common::squash(&out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn clean_keeps_italics_and_chemistry_and_drops_the_rest() {
        assert_eq!(super::clean(Some("Well-being<sup>1</sup> of <EM>Homo</EM> &amp; <b>H<sub>2</sub>O</b> <a href=x>x</a>")),
                   "Well-being of <i>Homo</i> &amp; H<sub>2</sub>O x");
    }
}
