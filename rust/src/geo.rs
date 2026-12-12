//! Where a story happens: an offline lookup of countries (names, demonyms,
//! capitals, big cities, leaders) in headlines and summaries, the cities and regions
//! inside them (the gazetteer), time zones and country cards.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::model::{Item, Place, Spot};
use crate::projection::project;
use crate::common::{self, Counter};
use crate::{learn, paths};

pub const DEMONYMS: &[(&str, &str)] = &[
    ("AF", "Afghan"), ("AL", "Albanian"), ("DZ", "Algerian"), ("AO", "Angolan"), ("AR", "Argentine, Argentinian"),
    ("AM", "Armenian"), ("AU", "Australian"), ("AT", "Austrian"), ("AZ", "Azerbaijani"), ("BD", "Bangladeshi"),
    ("BY", "Belarusian"), ("BE", "Belgian"), ("BO", "Bolivian"), ("BA", "Bosnian"), ("BR", "Brazilian"),
    ("BG", "Bulgarian"), ("MM", "Burmese"), ("KH", "Cambodian"), ("CM", "Cameroonian"), ("CA", "Canadian"),
    ("CL", "Chilean"), ("CN", "Chinese"), ("CO", "Colombian"), ("CD", "Congolese"), ("HR", "Croatian"),
    ("CU", "Cuban"), ("CY", "Cypriot"), ("CZ", "Czech"), ("DK", "Danish"), ("EC", "Ecuadorian"), ("EG", "Egyptian"),
    ("EE", "Estonian"), ("ET", "Ethiopian"), ("FI", "Finnish"), ("FR", "French"), ("GE", "Georgian"),
    ("DE", "German"), ("GH", "Ghanaian"), ("GR", "Greek"), ("GT", "Guatemalan"), ("HT", "Haitian"),
    ("HU", "Hungarian"), ("IS", "Icelandic"), ("IN", "Indian"), ("ID", "Indonesian"), ("IR", "Iranian"),
    ("IQ", "Iraqi"), ("IE", "Irish"), ("IL", "Israeli"), ("IT", "Italian"), ("JP", "Japanese"), ("JO", "Jordanian"),
    ("KZ", "Kazakh"), ("KE", "Kenyan"), ("KP", "North Korean"), ("KR", "South Korean"), ("XK", "Kosovar"),
    ("KW", "Kuwaiti"), ("KG", "Kyrgyz"), ("LA", "Lao, Laotian"), ("LV", "Latvian"), ("LB", "Lebanese"),
    ("LY", "Libyan"), ("LT", "Lithuanian"), ("MY", "Malaysian"), ("ML", "Malian"), ("MX", "Mexican"),
    ("MD", "Moldovan"), ("MN", "Mongolian"), ("ME", "Montenegrin"), ("MA", "Moroccan"), ("MZ", "Mozambican"),
    ("NP", "Nepali, Nepalese"), ("NL", "Dutch"), ("NZ", "New Zealander"), ("NI", "Nicaraguan"), ("NE", "Nigerien"),
    ("NG", "Nigerian"), ("NO", "Norwegian"), ("PK", "Pakistani"), ("PS", "Palestinian"), ("PA", "Panamanian"),
    ("PY", "Paraguayan"), ("PE", "Peruvian"), ("PH", "Filipino, Philippine"), ("PL", "Polish"), ("PT", "Portuguese"),
    ("QA", "Qatari"), ("RO", "Romanian"), ("RU", "Russian"), ("RW", "Rwandan"), ("SA", "Saudi"), ("SN", "Senegalese"),
    ("RS", "Serbian"), ("SG", "Singaporean"), ("SK", "Slovak"), ("SI", "Slovenian"), ("SO", "Somali"),
    ("ZA", "South African"), ("SS", "South Sudanese"), ("ES", "Spanish"), ("LK", "Sri Lankan"), ("SD", "Sudanese"),
    ("SE", "Swedish"), ("CH", "Swiss"), ("SY", "Syrian"), ("TW", "Taiwanese"), ("TJ", "Tajik"), ("TZ", "Tanzanian"),
    ("TH", "Thai"), ("TN", "Tunisian"), ("TR", "Turkish"), ("TM", "Turkmen"), ("UG", "Ugandan"), ("UA", "Ukrainian"),
    ("AE", "Emirati"), ("GB", "British"), ("US", "American"), ("UY", "Uruguayan"), ("UZ", "Uzbek"),
    ("VE", "Venezuelan"), ("VN", "Vietnamese"), ("YE", "Yemeni"), ("ZM", "Zambian"), ("ZW", "Zimbabwean"),
];

pub const ALIASES: &[(&str, &str)] = &[
    ("US", "US, U.S., USA, America, Pentagon, White House, New England"),
    ("GB", "UK, U.K., Britain, Downing Street, England, Scotland, Wales, Northern Ireland, Scottish, Welsh"),
    ("RU", "Kremlin"),
    ("PS", "Gaza, West Bank, Palestine, Hamas"),
    ("YE", "Houthi, Houthis"),
    ("IR", "Hormuz"),
    ("LB", "Hezbollah"),
    ("AF", "Taliban"),
    ("VA", "Vatican, Pope"),
    ("CD", "DRC"),
    ("AE", "UAE"),
    ("MM", "Myanmar"),
];

const CAPITALS: &[(&str, &str)] = &[
    ("AF", "Kabul"), ("AL", "Tirana"), ("DZ", "Algiers"), ("AO", "Luanda"), ("AR", "Buenos Aires"), ("AM", "Yerevan"),
    ("AU", "Canberra"), ("AT", "Vienna"), ("AZ", "Baku"), ("BD", "Dhaka"), ("BY", "Minsk"), ("BE", "Brussels"),
    ("BO", "La Paz"), ("BA", "Sarajevo"), ("BR", "Brasília, Brasilia"), ("BG", "Sofia"), ("MM", "Naypyidaw"),
    ("KH", "Phnom Penh"), ("CM", "Yaoundé"), ("CA", "Ottawa"), ("CL", "Santiago"), ("CN", "Beijing"), ("CO", "Bogotá, Bogota"),
    ("CD", "Kinshasa"), ("HR", "Zagreb"), ("CU", "Havana"), ("CY", "Nicosia"), ("CZ", "Prague"), ("DK", "Copenhagen"),
    ("EC", "Quito"), ("EG", "Cairo"), ("EE", "Tallinn"), ("ET", "Addis Ababa"), ("FI", "Helsinki"), ("FR", "Paris"),
    ("GE", "Tbilisi"), ("DE", "Berlin"), ("GH", "Accra"), ("GR", "Athens"), ("GT", "Guatemala City"), ("HT", "Port-au-Prince"),
    ("HU", "Budapest"), ("IS", "Reykjavik"), ("IN", "New Delhi"), ("ID", "Jakarta"), ("IR", "Tehran"), ("IQ", "Baghdad"),
    ("IE", "Dublin"), ("IL", "Jerusalem"), ("IT", "Rome"), ("JP", "Tokyo"), ("JO", "Amman"), ("KZ", "Astana"),
    ("KE", "Nairobi"), ("KP", "Pyongyang"), ("KR", "Seoul"), ("XK", "Pristina"), ("KW", "Kuwait City"), ("KG", "Bishkek"),
    ("LA", "Vientiane"), ("LV", "Riga"), ("LB", "Beirut"), ("LY", "Tripoli"), ("LT", "Vilnius"), ("MY", "Kuala Lumpur"),
    ("ML", "Bamako"), ("MX", "Mexico City"), ("MD", "Chisinau, Chișinău"), ("MN", "Ulaanbaatar"), ("ME", "Podgorica"),
    ("MA", "Rabat"), ("MZ", "Maputo"), ("NP", "Kathmandu"), ("NL", "Amsterdam, The Hague"), ("NZ", "Wellington"),
    ("NI", "Managua"), ("NE", "Niamey"), ("NG", "Abuja"), ("NO", "Oslo"), ("PK", "Islamabad"), ("PA", "Panama City"),
    ("PY", "Asunción, Asuncion"), ("PE", "Lima"), ("PH", "Manila"), ("PL", "Warsaw"), ("PT", "Lisbon"), ("QA", "Doha"),
    ("RO", "Bucharest"), ("RU", "Moscow"), ("RW", "Kigali"), ("SA", "Riyadh"), ("SN", "Dakar"), ("RS", "Belgrade"),
    ("SG", "Singapore"), ("SK", "Bratislava"), ("SI", "Ljubljana"), ("SO", "Mogadishu"), ("ZA", "Pretoria"),
    ("SS", "Juba"), ("ES", "Madrid"), ("LK", "Colombo"), ("SD", "Khartoum"), ("SE", "Stockholm"), ("CH", "Bern"),
    ("SY", "Damascus"), ("TW", "Taipei"), ("TJ", "Dushanbe"), ("TZ", "Dodoma"), ("TH", "Bangkok"), ("TN", "Tunis"),
    ("TR", "Ankara"), ("TM", "Ashgabat"), ("UG", "Kampala"), ("UA", "Kyiv, Kiev"), ("AE", "Abu Dhabi"), ("GB", "London"),
    ("US", "Washington"), ("UY", "Montevideo"), ("UZ", "Tashkent"), ("VE", "Caracas"), ("VN", "Hanoi"), ("YE", "Sanaa, Aden"),
    ("ZM", "Lusaka"), ("ZW", "Harare"), ("SV", "San Salvador"), ("HN", "Tegucigalpa"), ("DO", "Santo Domingo"),
    ("OM", "Muscat"), ("ER", "Asmara"), ("DJ", "Djibouti"), ("TD", "N'Djamena"),
    ("CF", "Bangui"), ("CG", "Brazzaville"), ("GA", "Libreville"), ("BF", "Ouagadougou"), ("GN", "Conakry"),
    ("SL", "Freetown"), ("CI", "Abidjan, Yamoussoukro"), ("MG", "Antananarivo"), ("MW", "Lilongwe"), ("NA", "Windhoek"),
    ("BW", "Gaborone"), ("MK", "Skopje"), ("LU", "Luxembourg"), ("BT", "Thimphu"),
];

const CITIES: &[(&str, &str)] = &[
    ("US", "New York, Los Angeles, Chicago"), ("GB", "Manchester, Birmingham"), ("FR", "Marseille, Lyon"),
    ("DE", "Munich, Hamburg, Frankfurt"), ("IT", "Milan, Naples"), ("ES", "Barcelona"), ("TR", "Istanbul"),
    ("RU", "St Petersburg, Saint Petersburg"), ("UA", "Kharkiv, Odesa, Odessa"), ("IN", "Mumbai, Delhi, Kolkata, Bengaluru"),
    ("PK", "Karachi, Lahore"), ("CN", "Shanghai, Shenzhen, Guangzhou, Wuhan"), ("JP", "Osaka"), ("AU", "Sydney, Melbourne"),
    ("CA", "Toronto, Montreal, Vancouver"), ("BR", "São Paulo, Sao Paulo, Rio de Janeiro"), ("NG", "Lagos"),
    ("AE", "Dubai"), ("IL", "Tel Aviv"), ("SA", "Jeddah"), ("SY", "Aleppo"), ("SD", "Darfur, El Fasher"),
    ("ZA", "Johannesburg, Cape Town"), ("EG", "Alexandria"), ("ID", "Bali"), ("MX", "Guadalajara"), ("VN", "Ho Chi Minh City"),
];

const LEADERS: &[(&str, &str)] = &[
    ("US", "Trump"), ("GB", "Starmer"), ("FR", "Macron"), ("DE", "Merz"), ("IT", "Meloni"), ("ES", "Pedro Sánchez"),
    ("CA", "Carney"), ("AU", "Albanese"), ("JP", "Takaichi"), ("IN", "Modi"), ("CN", "Xi Jinping"), ("RU", "Putin"),
    ("UA", "Zelensky, Zelenskyy"), ("IL", "Netanyahu"), ("TR", "Erdogan, Erdoğan"), ("BR", "Lula"), ("MX", "Sheinbaum"),
    ("AR", "Milei"), ("KR", "Lee Jae-myung"), ("KP", "Kim Jong Un, Kim Jong-un"), ("TW", "Lai Ching-te"),
    ("HK", "John Lee"), ("SA", "Mohammed bin Salman"), ("PL", "Tusk"), ("ZA", "Ramaphosa"), ("NG", "Tinubu"),
    ("EG", "Sisi"), ("BY", "Lukashenko"), ("SY", "al-Sharaa"), ("PS", "Abbas"), ("VA", "Pope Leo"),
];

const EXTRA: &[(&str, &str, f64, f64, &str)] = &[
    ("HK", "Hong Kong", 22.32, 114.17, "Hongkongers, Kowloon"),
    ("VA", "Vatican", 41.90, 12.45, ""),
    ("SG", "Singapore", 1.35, 103.82, ""),
];

pub const ACTOR_WORDS: &[&str] = &["Washington", "White House", "Pentagon", "Kremlin", "Beijing", "Moscow", "Brussels", "Trump"];
const AMBIGUOUS: &[&str] = &["Georgia", "Jordan", "Chad"];

pub fn get(table: &[(&'static str, &'static str)], iso: &str) -> Option<&'static str> {
    table.iter().find(|(k, _)| *k == iso).map(|(_, v)| *v)
}

/// The names in one of the tables' comma-separated lists.
pub fn alternates(text: Option<&str>) -> Vec<String> {
    text.unwrap_or("").split(',').map(str::trim).filter(|n| !n.is_empty()).map(str::to_string).collect()
}

#[derive(Deserialize, Clone)]
pub struct Country {
    pub iso: String,
    #[serde(default)]
    pub iso3: Option<String>,
    pub name: String,
    #[serde(default)]
    pub names: Vec<String>,
    pub lon: f64,
    pub lat: f64,
    #[serde(default)]
    pub continent: Option<String>,
    #[serde(default)]
    pub subregion: Option<String>,
}

pub struct Table {
    pub countries: IndexMap<String, Country>,
    regex: Regex,
    /// name → (iso, kind), in the table's order (which decides between names that tie)
    pub lookup: IndexMap<String, (String, &'static str)>,
}

pub static TABLE: LazyLock<Table> = LazyLock::new(|| {
    let list: Vec<Country> = serde_json::from_str(include_str!("../../data/countries.json")).expect("countries.json");
    let mut countries: IndexMap<String, Country> = list.into_iter().map(|c| (c.iso.clone(), c)).collect();
    let mut patterns: Vec<(String, String, &'static str)> = vec![];
    let tables: [(&'static str, &[(&str, &str)]); 5] =
        [("demonym", DEMONYMS), ("alias", ALIASES), ("capital", CAPITALS), ("city", CITIES), ("leader", LEADERS)];
    for (iso, c) in &countries {
        let mut found: IndexMap<String, &'static str> = c.names.iter().map(|n| (n.clone(), "name")).collect();
        for (kind, table) in tables {
            for n in alternates(get(table, iso)) {
                found.entry(n).or_insert(kind);
            }
        }
        patterns.extend(found.into_iter().filter(|(n, _)| n.chars().count() >= 2).map(|(n, k)| (n, iso.clone(), k)));
    }
    for (iso, name, lat, lon, more) in EXTRA {
        countries.entry(iso.to_string()).or_insert_with(|| Country {
            iso: iso.to_string(), iso3: None, name: name.to_string(), names: vec![], lon: *lon, lat: *lat,
            continent: None, subregion: None,
        });
        let mut names = vec![name.to_string()];
        names.extend(alternates(Some(more)));
        patterns.extend(names.into_iter().map(|n| (n, iso.to_string(), "name")));
        patterns.extend(alternates(get(ALIASES, iso)).into_iter().map(|n| (n, iso.to_string(), "alias")));
        patterns.extend(alternates(get(LEADERS, iso)).into_iter().map(|n| (n, iso.to_string(), "leader")));
    }
    // longest first (stable), so "South Sudan" wins over "Sudan"
    patterns.sort_by_key(|p| std::cmp::Reverse(p.0.chars().count()));
    let alternation: Vec<String> = patterns.iter().map(|p| regex::escape(&p.0)).collect();
    let regex = Regex::new(&format!(r"\b({})\b", alternation.join("|"))).expect("country pattern");
    let mut lookup = IndexMap::new();
    for (n, iso, kind) in patterns.iter().rev() {
        lookup.insert(n.clone(), (iso.clone(), *kind));
    }
    Table { countries, regex, lookup }
});

/// Every name that stands for a country, but not its leaders.
pub fn place_names() -> Vec<&'static str> {
    TABLE.lookup.iter().filter(|(_, (_, k))| *k != "leader").map(|(n, _)| n.as_str()).collect()
}

/// Each country the text names, in order, with how it's named.
pub fn mentions(text: &str) -> Vec<(String, &'static str)> {
    TABLE
        .regex
        .captures_iter(text)
        .filter_map(|c| {
            let word = c.get(1)?.as_str();
            let (iso, kind) = TABLE.lookup.get(word)?;
            let kind = if ACTOR_WORDS.contains(&word) {
                "actor"
            } else if AMBIGUOUS.contains(&word) {
                "ambiguous"
            } else {
                kind
            };
            Some((iso.clone(), kind))
        })
        .collect()
}

pub fn places(text: &str) -> Counter {
    let mut found = Counter::new();
    for (iso, kind) in mentions(text) {
        *found.entry(iso).or_insert(0.0) += match kind {
            "actor" => 0.4,
            "ambiguous" => 0.3,
            _ => 1.0,
        };
    }
    found
}

/// The main place of a group of articles.
pub fn locate(articles: &[Item]) -> Option<Place> {
    let iso = if let Some(model) = learn::load("place") {
        learn::choose_place(&model, articles)
    } else {
        let mut total = Counter::new();
        for a in articles {
            let title: Counter = places(&a.title).into_iter().map(|(k, v)| (k, v * 3.0)).collect();
            common::update(&mut total, &title);
            common::update(&mut total, &places(a.summary()));
        }
        common::most_common(&total).map(|(k, _)| k.to_string())
    }?;
    let c = &TABLE.countries[&iso];
    let (x, y) = project(c.lon, c.lat);
    Some(Place { iso, name: c.name.clone(), lat: c.lat, lon: c.lon, x, y })
}

// ---------- places inside countries: cities and regions ----------

const JOINERS: &[&str] = &["de", "da", "do", "del", "la", "le", "el", "al", "of", "on", "upon", "sur", "am", "an", "der"];
const BIG_CITY: f64 = 1_000_000.0;
const REGION_WORDS: &[&str] = &["region", "oblast", "province", "state", "county", "prefecture", "governorate", "department"];

/// One place a name can be.
pub struct Option_ {
    pub iso: &'static str,
    pub lat: f64,
    pub lon: f64,
    pub population: f64,
    pub kind: &'static str,
}

/// GeoNames' cities and regions by name (data/gazetteer.json, 50,000 rows): each name's
/// places side by side in one array, in the file's order, the names and codes borrowed
/// from the file built into the binary. About 4 MB, where a map of owned rows took 22.
pub struct Gazetteer {
    places: Vec<Option_>,
    names: HashMap<&'static str, (u32, u32)>,
}

impl Gazetteer {
    pub fn get(&self, name: &str) -> Option<&[Option_]> {
        self.names.get(name).map(|&(at, n)| &self.places[at as usize..(at + n) as usize])
    }
    pub fn contains(&self, name: &str) -> bool {
        self.names.contains_key(name)
    }
}

#[derive(Deserialize)]
struct Row<'a>(#[serde(borrow)] Cow<'a, str>, #[serde(borrow)] Cow<'a, str>, f64, f64, f64, #[serde(borrow)] Cow<'a, str>);

/// A string that lives as long as the program: borrowed from the file, or kept for good.
fn forever(s: Cow<'static, str>) -> &'static str {
    match s {
        Cow::Borrowed(b) => b,
        Cow::Owned(o) => Box::leak(o.into_boxed_str()),
    }
}

pub static GAZETTEER: LazyLock<Gazetteer> = LazyLock::new(|| {
    let mut rows: Vec<Row<'static>> = serde_json::from_str(include_str!("../../data/gazetteer.json")).expect("gazetteer.json");
    let mut codes: HashMap<Cow<'static, str>, &'static str> = HashMap::new();
    let mut code = |c: Cow<'static, str>| *codes.entry(c.clone()).or_insert_with(|| forever(c));
    // grouped by name; a stable sort keeps each name's places in file order
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    let mut places = Vec::with_capacity(rows.len());
    let mut names = HashMap::with_capacity(rows.len());
    for Row(name, iso, lat, lon, population, kind) in rows {
        let at = places.len() as u32;
        places.push(Option_ { iso: code(iso), lat, lon, population, kind: code(kind) });
        let e = names.entry(forever(name)).or_insert((at, 0));
        e.1 += 1;
    }
    Gazetteer { places, names }
});

static RUN: LazyLock<Regex> = LazyLock::new(|| {
    let mut joiners: Vec<&str> = JOINERS.to_vec();
    joiners.sort();
    Regex::new(&format!(r"[A-ZÀ-Þ][\w'’.-]*(?:\s+(?:(?:{})\s+)?[A-ZÀ-Þ][\w'’.-]*)*", joiners.join("|"))).unwrap()
});

fn clean_word(w: &str) -> &str {
    let w = w.trim_end_matches('.');
    let w = w.strip_suffix("'s").unwrap_or(w);
    w.strip_suffix("’s").unwrap_or(w)
}

/// (phrase, next word) for each run of capitalised words that is a place.
fn phrases(text: &str) -> Vec<(String, String)> {
    let names = &*GAZETTEER;
    let mut out = vec![];
    for m in RUN.find_iter(text) {
        let mut words: Vec<&str> = common::split(m.as_str()).into_iter().map(clean_word).collect();
        let tail: String = text[m.end()..].chars().take(30).collect();
        let mut after = common::split(&tail)
            .first()
            .map(|w| w.to_lowercase().trim_matches(|c| ".,;:".contains(c)).to_string())
            .unwrap_or_default();
        if words.len() > 1 && REGION_WORDS.contains(&words[words.len() - 1].to_lowercase().as_str()) {
            after = words.pop().unwrap().to_lowercase();
        }
        let mut phrase = words.join(" ");
        if (words[0] == "St" || words[0] == "Ste") && !names.contains(&phrase) {
            phrase = phrase.replacen("St ", "Saint ", 1).replacen("Ste ", "Sainte ", 1);
        }
        if names.contains(&phrase) {
            out.push((phrase, after));
        }
    }
    out
}

static CAPITAL_NAMES: LazyLock<HashSet<String>> = LazyLock::new(|| {
    CAPITALS.iter().chain(CITIES).flat_map(|(_, v)| alternates(Some(v))).collect()
});

/// The cities and regions a piece of text names.
pub fn spots(text: &str) -> Vec<Spot> {
    let lookup = &TABLE.lookup;
    let named: HashSet<String> = places(text).into_keys().collect();
    let names = &*GAZETTEER;
    let mut found = vec![];
    let mut seen = HashSet::new();
    for (phrase, after) in phrases(text) {
        if ACTOR_WORDS.contains(&phrase.as_str()) || (lookup.contains_key(&phrase) && !CAPITAL_NAMES.contains(&phrase)) {
            continue;
        }
        let options = names.get(&phrase).unwrap();
        let here: Vec<usize> = (0..options.len()).filter(|&i| named.contains(options[i].iso)).collect();
        let best = if !here.is_empty() {
            let prefer = if REGION_WORDS.contains(&after.as_str()) { "region" } else { "city" };
            common::max_by(here, |&i| (options[i].kind == prefer, options[i].population)).unwrap()
        } else {
            let best = common::max_by(0..options.len(), |&i| options[i].population).unwrap();
            let rival = (0..options.len()).filter(|&i| i != best).map(|i| options[i].population).fold(None, |m: Option<f64>, p| Some(m.map_or(p, |m| m.max(p))));
            if options[best].population < BIG_CITY || rival.is_some_and(|r| r * 5.0 > options[best].population) {
                continue;
            }
            best
        };
        let o = &options[best];
        if seen.insert((phrase.clone(), o.iso)) {
            found.push(Spot { name: phrase, iso: o.iso.to_string(), kind: o.kind.to_string(), lat: o.lat, lon: o.lon });
        }
    }
    found
}

/// Small places that are someone's surname in these texts ("Mike Rogers").
pub fn surnames<'a>(texts: impl IntoIterator<Item = &'a str>) -> HashSet<String> {
    let names = &*GAZETTEER;
    let mut found = HashSet::new();
    for text in texts {
        for m in RUN.find_iter(text) {
            let words: Vec<&str> = common::split(m.as_str()).into_iter().map(clean_word).collect();
            let last = words[words.len() - 1];
            if words.len() < 2 || names.contains(&words.join(" ")) || !names.contains(last) {
                continue;
            }
            if words.iter().any(|w| JOINERS.contains(&w.to_lowercase().as_str())) {
                continue;
            }
            let options = names.get(last).unwrap();
            if options.iter().all(|o| o.kind == "city") && options.iter().map(|o| o.population).fold(f64::MIN, f64::max) < BIG_CITY {
                found.insert(last.to_string());
            }
        }
    }
    found
}

// ---------- local time and country facts ----------

fn dms(text: &str, degrees: usize) -> f64 {
    let sign = if text.starts_with('-') { -1.0 } else { 1.0 };
    let digits = &text[1..];
    let (whole, rest) = digits.split_at(degrees);
    let minutes = &rest[..2];
    let seconds = if rest.len() > 2 { &rest[2..4.min(rest.len())] } else { "0" };
    let p = |s: &str| s.parse::<i64>().unwrap() as f64;
    sign * (p(whole) + p(minutes) / 60.0 + p(seconds) / 3600.0)
}

/// A time zone's principal place (tzdata's zone1970.tab).
struct Zone {
    lat: f64,
    lon: f64,
    name: String,
}

static ZONES: LazyLock<HashMap<String, Vec<Zone>>> = LazyLock::new(|| {
    let mut zones: HashMap<String, Vec<Zone>> = HashMap::new();
    let coords = Regex::new(r"^([+-]\d+)([+-]\d+)").unwrap();
    for line in include_str!("../data/zone1970.tab").lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        let m = coords.captures(parts[1]).unwrap();
        let (lat, lon) = (dms(&m[1], 2), dms(&m[2], 3));
        for code in parts[0].split(',') {
            zones.entry(code.to_string()).or_default().push(Zone { lat, lon, name: parts[2].to_string() });
        }
    }
    zones
});

const CAPITAL_ZONES: &[(&str, &str)] = &[("BR", "America/Sao_Paulo"), ("KZ", "Asia/Almaty")];

pub fn timezone(iso: Option<&str>, at: Option<(f64, f64)>) -> Option<String> {
    let iso = iso.unwrap_or("");
    let options = ZONES.get(iso)?;
    if options.len() == 1 {
        return Some(options[0].name.clone());
    }
    let (lat, lon) = match at {
        Some(p) => p,
        None => {
            if let Some(z) = get(CAPITAL_ZONES, iso) {
                return Some(z.to_string());
            }
            capital_at(iso)
        }
    };
    let distance = |z: &Zone| {
        (z.lat - lat).powf(2.0) + ((z.lon - lon) * lat.to_radians().cos()).powf(2.0)
    };
    // min(): the first of the nearest
    let mut best = &options[0];
    for z in &options[1..] {
        if distance(z) < distance(best) {
            best = z;
        }
    }
    Some(best.name.clone())
}

fn capital_at(iso: &str) -> (f64, f64) {
    for capital in alternates(get(CAPITALS, iso)) {
        for o in GAZETTEER.get(&capital).unwrap_or(&[]) {
            if o.iso == iso && o.kind == "city" {
                return (o.lat, o.lon);
            }
        }
    }
    let c = &TABLE.countries[iso];
    (c.lat, c.lon)
}

pub fn from_iso3(iso3: Option<&str>) -> Option<String> {
    let iso3 = iso3?;
    TABLE.countries.iter().find(|(_, c)| c.iso3.as_deref() == Some(iso3)).map(|(k, _)| k.clone())
}

/// Read the tables now, so the first country card or news round after starting doesn't wait on them.
pub fn warm() {
    LazyLock::force(&TABLE);
    LazyLock::force(&GAZETTEER);
    LazyLock::force(&CAPITAL_NAMES);
    LazyLock::force(&ZONES);
    LazyLock::force(&FACTS);
}

static FACTS: LazyLock<Map<String, Value>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../data/country_facts.json")).unwrap_or_default()
});

/// A country's everyday name, by its ISO code: the shortest it goes by ("United States").
pub fn short_name(iso: &str) -> Option<&'static str> {
    let c = TABLE.countries.get(iso)?;
    std::iter::once(&c.name).chain(&c.names).map(String::as_str).min_by_key(|n| n.chars().count())
}

/// What a country card says.
pub fn country(iso: &str) -> Option<Map<String, Value>> {
    let c = TABLE.countries.get(iso)?;
    let first = |table: &[(&'static str, &'static str)]| alternates(get(table, iso)).into_iter().next();
    let flag = paths::static_dir().join("flags").join(format!("{iso}.svg")).exists();
    let mut card = Map::new();
    card.insert("iso".into(), json!(iso));
    card.insert("name".into(), json!(c.name));
    card.insert("region".into(), json!(c.subregion.as_ref().filter(|s| !s.is_empty()).or(c.continent.as_ref())));
    card.insert("capital".into(), json!(first(CAPITALS)));
    card.insert("leader".into(), json!(first(LEADERS)));
    card.insert("zone".into(), json!(timezone(Some(iso), None)));
    card.insert("flag".into(), json!(flag));
    if let Some(Value::Object(facts)) = FACTS.get(iso) {
        for (k, v) in facts {
            card.insert(k.clone(), v.clone());
        }
    }
    Some(card)
}
