//! Every service Situation reads besides the news outlets (outlets.rs) and the journals'
//! own pages (sources/journals.rs): where it is, what it's called, what reads it. How often each is
//! read belongs to the loop that reads it (server/job.rs, ingest/live/).

use super::Endpoint;

// ---------- the news ----------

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

/// Europe PMC: the journals' papers, searched by ISSN and date (dispatch/papers.rs).
pub const EUROPE_PMC: Endpoint = Endpoint { key: "europepmc", name: "Europe PMC", url: "https://www.ebi.ac.uk/europepmc/webservices/rest/search" };
/// Crossref: a paper's record by DOI, for what Europe PMC leaves out (dispatch/papers.rs).
pub const CROSSREF: Endpoint = Endpoint { key: "crossref", name: "Crossref", url: "https://api.crossref.org/works/" };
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
