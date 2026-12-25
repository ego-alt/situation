//! Countries in text: names, demonyms, capitals, big cities and leaders (data/countries.json
//! and the tables here), found in headlines and summaries, and the country a set of articles is about.

use std::sync::LazyLock;

use indexmap::IndexMap;
use regex::Regex;
use serde::Deserialize;

use crate::engine::model::{Item, Place};
use crate::geo::projection::project;
use crate::ml::learn;
use crate::support::common;
use crate::support::common::Counter;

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
    ("CD", "DRC, DR Congo"),
    ("AE", "UAE"),
    ("MM", "Myanmar"),
];

pub(super) const CAPITALS: &[(&str, &str)] = &[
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

pub(super) const CITIES: &[(&str, &str)] = &[
    ("US", "New York, Los Angeles, Chicago"), ("GB", "Manchester, Birmingham"), ("FR", "Marseille, Lyon"),
    ("DE", "Munich, Hamburg, Frankfurt"), ("IT", "Milan, Naples"), ("ES", "Barcelona"), ("TR", "Istanbul"),
    ("RU", "St Petersburg, Saint Petersburg"), ("UA", "Kharkiv, Odesa, Odessa"), ("IN", "Mumbai, Delhi, Kolkata, Bengaluru"),
    ("PK", "Karachi, Lahore"), ("CN", "Shanghai, Shenzhen, Guangzhou, Wuhan"), ("JP", "Osaka"), ("AU", "Sydney, Melbourne"),
    ("CA", "Toronto, Montreal, Vancouver"), ("BR", "São Paulo, Sao Paulo, Rio de Janeiro"), ("NG", "Lagos"),
    ("AE", "Dubai"), ("IL", "Tel Aviv"), ("SA", "Jeddah"), ("SY", "Aleppo"), ("SD", "Darfur, El Fasher"),
    ("ZA", "Johannesburg, Cape Town"), ("EG", "Alexandria"), ("ID", "Bali"), ("MX", "Guadalajara"), ("VN", "Ho Chi Minh City"),
];

pub(super) const LEADERS: &[(&str, &str)] = &[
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
    let list: Vec<Country> = serde_json::from_str(include_str!("../../../data/countries.json")).expect("countries.json");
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
    country_place(&iso)
}

/// A country as a place: its own point.
pub fn country_place(iso: &str) -> Option<Place> {
    let c = TABLE.countries.get(iso)?;
    let (x, y) = project(c.lon, c.lat);
    Some(Place { iso: iso.into(), name: c.name.clone(), lat: c.lat, lon: c.lon, x, y })
}
