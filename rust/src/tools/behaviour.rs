//! What the engine does on real days of news (parity/snapshots/) and on made-up stories:
//! grouping, tiers, places, headlines and what counts as news. The parity tests hold the
//! whole pipeline to its recorded output; these say, in words, what it's for.


use chrono::{Duration, TimeZone, Utc};

use crate::engine::cluster::{cluster, groups};
use crate::engine::model::{Item, Time};
use crate::engine::news::{formats, is_news};
use crate::engine::tier::{Tier, clean_title, headline, is_headline, match_itn, pick_headline, world};
use crate::engine::text::main_country;
use crate::geo::{places, spots};
use crate::ingest::fetch::topic_page;
use crate::ml::learn;
use crate::server::page::develops;
use crate::tools::groundtruth::read_snapshot;

fn now() -> Time {
    Utc.with_ymd_and_hms(2026, 10, 19, 2, 0, 0).unwrap()
}

/// A real snapshot, as the fetcher read it, and its "In the news".
fn snapshot(day: &str) -> (Vec<Item>, Vec<String>) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../parity/snapshots/snapshot-{day}.json"));
    let data = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let itn = |data: &serde_json::Value| data["itn"]["items"].as_array().unwrap().iter().map(|i| i.as_str().unwrap().to_string()).collect();
    (read_snapshot(&data).unwrap().items, itn(&data))
}

fn find<'a>(groups: &'a [Vec<Item>], words: &[&str]) -> &'a Vec<Item> {
    groups
        .iter()
        .find(|g| {
            let text = g.iter().map(|a| a.title.to_lowercase()).collect::<Vec<_>>().join(" ");
            words.iter().all(|w| text.contains(w))
        })
        .unwrap_or_else(|| panic!("no group with {words:?}"))
}

/// With the hand rules, not models saved on this machine.
fn hand<T>(f: impl FnOnce() -> T) -> T {
    learn::using(None, f)
}

fn article(source: &str, title: &str, hours: i64) -> Item {
    Item {
        id: 0,
        source: source.into(),
        title: title.into(),
        summary: None,
        url: format!("https://example.com/{source}/{hours}"),
        published: now() - Duration::hours(hours),
    }
}

/// The tier of a quake that broke `hours` ago in these outlets.
fn tier_of(outlets: &[&str], hours: i64, verdict: Option<Tier>) -> Tier {
    let reports: Vec<Item> = outlets.iter().map(|o| article(o, "Earthquake hits city", hours)).collect();
    world(&reports, verdict, now())
}

const FOUR: [&str; 4] = ["bbc", "nyt", "guardian", "france24"];

// ---------- grouping and tiers on a real day ----------

#[test]
fn the_french_riots_are_one_story_across_many_outlets() {
    hand(|| {
        let (items, _) = snapshot("2026-10-18");
        let g = groups(&items);
        let france = find(&g, &["macron", "violence"]);
        assert!(france.iter().map(|a| &a.source).collect::<std::collections::HashSet<_>>().len() >= 9);
    });
}

#[test]
fn wikipedia_names_the_stories_it_lists() {
    hand(|| {
        let (items, itn) = snapshot("2026-10-18");
        let g = groups(&items);
        let named: Vec<String> = match_itn(&g, &itn).keys().map(|&k| g[k][0].title.to_lowercase()).collect();
        assert!(["macron", "houthi"].iter().all(|w| named.iter().any(|t| t.contains(w))), "{named:?}");
    });
}

/// The French unrest and Italy's Milan riots, as they were fused on 21 Oct 2026: alike in
/// what happened (riots, curfews, troops), apart in where.
#[test]
fn riots_in_two_countries_are_two_stories() {
    crate::support::paths::for_tests();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../parity/snapshots/france_italy_riots.json");
    let raw: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let items: Vec<Item> = raw
        .iter()
        .enumerate()
        .map(|(n, a)| {
            let source = a["source"].as_str().unwrap();
            Item {
                id: n as i64,
                source: source.into(),
                title: a["title"].as_str().unwrap().into(),
                summary: a["summary"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
                url: format!("https://example.com/{n}"),
                published: crate::support::db::parse_time(a["published"].as_str().unwrap()).unwrap(),
            }
        })
        .collect();
    let g = groups(&items);
    let (italy, france): (Vec<&Vec<Item>>, Vec<&Vec<Item>>) = g.iter().partition(|g| g.iter().any(|a| a.title.contains("Milan")));
    assert!(!italy.is_empty(), "the Milan articles went missing");
    for g in italy {
        assert_eq!(main_country(g).unwrap(), "IT");
        assert!(!g.iter().any(|a| a.title.starts_with("France") || a.title.starts_with("French")));
    }
    for g in france {
        assert_eq!(main_country(g).unwrap(), "FR");
    }
}

/// Taiwan's police cracking down on election meddling and Iran's authorities cracking down
/// on dissent, as they were grouped on 6 Nov 2026: alike in two words, nothing else.
#[test]
fn one_shared_phrase_is_not_one_event() {
    let others = ["Floods force thousands from homes in Bangladesh", "Central bank holds rates steady",
                  "Parliament passes budget after late vote", "Typhoon Champi brushes past Taiwan",
                  "Wildfire spreads near Athens suburbs", "Train strike halts services in Germany"];
    let mut items = vec![article("cna", "NPA cracks down on meddling", 1), article("ap", "Authorities crack down on dissent", 2)];
    items.extend(others.iter().zip(["bbc", "nyt", "guardian", "france24", "dw", "npr"]).enumerate().map(|(i, (t, o))| article(o, t, 3 + i as i64)));
    assert!(!cluster(&items).iter().any(|g| g.contains(&0) && g.contains(&1)));
}

#[test]
fn a_headline_names_the_storys_country() {
    let italy = article("bbc", "Italy deploys troops into Milan", 1);
    let france = article("dw", "France extends curfews in Paris", 1);
    assert_eq!(pick_headline(&[&italy, &france], Some("FR")), "France extends curfews in Paris");
    assert_eq!(pick_headline(&[&italy, &france], None), "Italy deploys troops into Milan");
}

/// "Mike Rogers" makes a bare "Rogers" a person, not Rogers, Arkansas; a big city, a region
/// or a place named in full never becomes a surname.
#[test]
fn a_surname_is_not_a_small_town() {
    let texts = ["Republican Mike Rogers wins the Michigan Senate race", "Real Madrid beat Barcelona",
                 "Students at the University of Michigan vote", "New York City counts its ballots"];
    assert_eq!(crate::geo::surnames(texts), ["Rogers".to_string()].into());
}

#[test]
fn stories_that_share_names_but_not_events_stay_apart() {
    hand(|| {
        let (items, _) = snapshot("2026-10-20");
        let titles: Vec<Vec<String>> = groups(&items).iter().map(|g| g.iter().map(|a| a.title.to_lowercase()).collect()).collect();
        let story = |words: &[&str]| -> Vec<usize> {
            (0..titles.len()).filter(|&n| titles[n].iter().any(|t| words.iter().all(|w| t.contains(w)))).collect()
        };
        let (fire, vote) = (story(&["fire", "military base"]), story(&["alberta", "referendum"]));
        assert!(!fire.is_empty() && !vote.is_empty() && fire.iter().all(|f| !vote.contains(f)));
        let pope = &titles[story(&["pope leo"])[0]];
        assert!(pope.len() >= 8 && pope.iter().all(|t| t.contains("pope")), "his call with Zelenskyy, not the war");
    });
}

// ---------- the tiers ----------

#[test]
fn a_world_story_needs_two_outlets() {
    for tier in [Tier::Flash, Tier::Priority, Tier::Routine, Tier::None] {
        assert_eq!([tier_of(&FOUR[..1], 1, Some(tier)), tier_of(&FOUR[..2], 1, Some(tier))], [Tier::None, tier]);
    }
}

#[test]
fn flash_lasts_half_a_day() {
    assert_eq!([11, 13].map(|h| tier_of(&FOUR, h, Some(Tier::Flash))), [Tier::Flash, Tier::Priority]);
}

#[test]
fn without_a_verdict_four_outlets_make_a_priority() {
    assert_eq!([tier_of(&FOUR, 1, None), tier_of(&FOUR[..3], 1, None)], [Tier::Priority, Tier::None]);
}

// ---------- headlines ----------

#[test]
fn one_late_report_does_not_rename_a_story() {
    hand(|| {
        let vote = "Pope Leo becomes first pontiff to vote in a US election";
        let truce = "Pope Leo hopes the truce could spur peace efforts";
        let mut s: Vec<Item> = ["ap", "bbc", "guardian"].iter().map(|o| article(o, vote, 20)).collect();
        s.push(article("reuters", truce, 2));
        assert_eq!(headline(&s, main_country(&s).as_deref(), now()), vote, "the headline moves on once two outlets carry it");
        s.push(article("nyt", truce, 1));
        assert_eq!(headline(&s, main_country(&s).as_deref(), now()), truce);
    });
}

#[test]
fn a_story_is_named_by_its_last_half_day() {
    hand(|| {
        let report = |outlets: &[&str], title: &str, hours| outlets.iter().map(|o| article(o, title, hours)).collect::<Vec<_>>();
        let old = report(&FOUR[..3], "Riots spread across France", 30);
        let new = report(&["france24", "dw"], "Curfew imposed in Paris after riots", 2);
        let both: Vec<Item> = old.iter().chain(&new).cloned().collect();
        assert_eq!(headline(&both, main_country(&both).as_deref(), now()), "Curfew imposed in Paris after riots");
        assert_eq!(headline(&old, main_country(&old).as_deref(), now()), "Riots spread across France", "nothing recent: its own");
    });
}

#[test]
fn headlines_skip_live_blogs_emoji_labels_and_topic_pages() {
    let live = article("bbc", "🔴 Watch live: Macron addresses the nation", 1);
    let said = article("nyt", "Macron condemns violence", 1);
    assert_eq!(pick_headline(&[&live, &said], None), "Macron condemns violence");
    assert_eq!(clean_title("🔴Live: Paris braces"), "Paris braces");
    assert_eq!(clean_title("France protests escalate with riots – The Latest"), "France protests escalate with riots");
    assert!(!is_headline("Saudi Arabia"));
    assert!(topic_page("香港01") && topic_page("Asia | Reuters"));
    assert!(!topic_page("破邊洲聖誕實施第二階段預約制") && !topic_page("聖誕節 | 西九巨型聖誕樹吸客人頭湧湧"));
}

// ---------- places ----------

#[test]
fn the_latest_report_is_about_the_story() {
    let ukraine = "Russian attacks kill at least 19 in Ukraine, hours before Christmas ceasefire";
    for (title, headline, iso, shown) in [
        ("Dozens of miners trapped in Bolivia after flash floods linked to El Niño", "Dozens killed in second deadly mudslide in Peru in a week", "PE", false),
        ("Remembering Clint Eastwood, Trump says he and Eisenkot have ‘no immediate plan’ for Iran", "Clint Eastwood, Hollywood star and director, dies at 96", "US", false),
        ("China says foreign forces 'exploiting' hospitalised Jimmy Lai", "Lai Ka-ying to share space experience with HK youth", "HK", false),
        ("Russia pummels Kyiv ahead of ceasefire", ukraine, "UA", true),
        ("US, China trade truce lends Christmas lift to stocks", "Trump administration says the US and China have agreed to extend their trade truce for 6 months", "US", true),
        ("A chemical plant explosion rips through northern China, leaving 5 missing", "Secondary explosions risk after at least 2 killed in chemical plant blast in Shanxi, China", "CN", true),
        ("Rescuers search the mudslide as rain returns", "Dozens killed in second deadly mudslide in Peru in a week", "PE", true),
    ] {
        assert_eq!(develops(title, headline, Some(iso)), shown, "{title}: {:?}", places(title));
    }
}

#[test]
fn countries_named_and_how() {
    assert_eq!(places("The Pope met officials in The Hague")["NL"], 1.0);
    assert!(!places("The fire spread").contains_key("NL"), "\"The\" is not a place");
    let sudans: std::collections::HashSet<String> = places("South Sudan and Sudan").into_keys().collect();
    assert_eq!(sudans, ["SS".to_string(), "SD".to_string()].into());
    assert!(places("Hong Kong's leader John Lee").contains_key("HK"));
    assert!(places("Washington says")["US"] < 1.0, "named as an actor");
    let starmer: std::collections::HashSet<String> = places("Starmer meets Takaichi in Osaka").into_keys().collect();
    assert_eq!(starmer, ["GB".to_string(), "JP".to_string()].into());
    let summit = places("Lula and Milei meet");
    assert_eq!((summit["BR"], summit["AR"]), (1.0, 1.0));
    let storm = places("Storm hits Georgia and Atlanta, US");
    assert!(storm["US"] > storm["GE"], "\"Georgia\" is as often the US state");
    assert!(!places("Protests in Limoges").contains_key("FR"), "cities from one day's news are gone");
    for t in ["Bank of England raises rates", "Scottish MPs vote", "Storm hits Wales"] {
        assert!(places(t).contains_key("GB"), "the UK's nations are the UK: {t}");
    }
    assert_eq!(places("Snow across New England").into_keys().collect::<Vec<_>>(), ["US"]);
}

fn named(text: &str) -> Vec<(String, String, String)> {
    spots(text).into_iter().map(|s| (s.name, s.iso, s.kind)).collect()
}

fn spot(name: &str, iso: &str, kind: &str) -> (String, String, String) {
    (name.into(), iso.into(), kind.into())
}

#[test]
fn cities_and_regions_in_the_news() {
    assert_eq!(named("Russian forces close in on Pokrovsk as Ukraine evacuates families from Donetsk region"),
               [spot("Pokrovsk", "UA", "city"), spot("Donetsk", "UA", "region")]);
    let french: Vec<String> = named("France: Paris, Lyon and Marseille count the cost after the riots").into_iter().map(|s| s.0).collect();
    assert_eq!(french, ["Paris", "Lyon", "Marseille"]);
    assert!(named("Drones hit St Petersburg overnight, Russia says").contains(&spot("Saint Petersburg", "RU", "city")));
    assert_eq!(named("Shelling in Kharkiv and Odesa overnight"), [spot("Kharkiv", "UA", "city"), spot("Odesa", "UA", "city")]);
}

#[test]
fn names_that_arent_places_here() {
    assert!(named("Mbappe scores as Real Madrid win; Manchester City lose in Spain").is_empty());
    assert!(named("Vladimir Putin said Russia would not stop").is_empty(), "a first name");
    assert!(named("An investigation by the New York Times, US officials say").is_empty());
    assert_eq!(named("Moscow says talks with Kyiv are over"), [spot("Kyiv", "UA", "city")], "Moscow as an actor");
    assert!(named("Clashes reported near Pokrovsk").is_empty(), "a town shared by name needs its country named");
}

// ---------- what counts as news ----------

#[test]
fn what_counts_as_news() {
    let item = |title: &str, url: &str| Item { url: url.into(), ..article("bbc", title, 1) };
    for (title, news) in [
        ("Macron condemns violence as France faces fresh clashes", true),
        ("Opinion: why the riots were always coming", false),
        ("What we know about the Wainwright base fire", false),
        ("Can religion help Democrats win in red states?", false),
        ("Saudi Arabia", false),
        ("Live: Paris bans protests after violent unrest", true),
    ] {
        assert_eq!(is_news(&item(title, "https://example.com/world/1")), news, "{title}");
        assert!(!is_news(&item(title, "https://example.com/opinion/1")), "{title}");
    }
    let npr = "https://www.npr.org/2026/12/28/g-s1-161274/up-first-newsletter-trump-cuba-strikes-megaspeed-nvidia";
    assert!(!is_news(&item("U.S. launched strike on Cuba. And, Megaspeed charged for chip transfers", npr)), "a newsletter's address");
    assert!(!is_news(&item("FirstFT: How Trump's strikes against Cuba unfolded", "https://www.ft.com/content/1035e3b4")));
    let hk = "https://example.com/news/1";
    for roundup in ["晨早新聞重點｜美國突襲古巴首都哈瓦那／飛鵝山護土牆山泥傾瀉", "今日新聞8分鐘｜私家車掉頭鐵騎士直撼｜教官帶學生批鬥聖誕老人", "《東方日報》今日要聞", "【重溫】2026年12月29日《報章摘要》"] {
        assert!(!is_news(&item(roundup, hk)), "{roundup}");
    }
    for story in ["飛鵝山工傷｜工會譴責失聯僱主 促政府檢視私人斜坡工程的審批", "東方日報B1：機械人股失靈 恒指插水", "612基金案︱何韻詩內地歌迷法院內拍照被票控"] {
        assert!(!crate::engine::news::newsletter(&item(story, hk)), "{story}");
    }
}

#[test]
fn the_formats_an_article_shows() {
    let url = "https://example.com/news/1";
    for (title, url, summary, signals) in [
        ("Kenya convicts cult leader", "https://www.aljazeera.com/video/newsfeed/2026/10/19/kenya", "", vec!["video"]),
        ("Israel says it thwarted an attack, and other Middle East developments", url, "", vec!["roundup"]),
        ("How China's party plenum works", url, "", vec!["explainer"]),
        ("France's government under pressure", url, "Political tension grips France, Katya Adler writes.", vec!["voice"]),
        ("The human cost of strikes in Somalia", url, "Before July, a man I will call R had already left.", vec!["headline_the", "lede_person", "lede_scene"]),
        ("Macron bans protests", url, "France banned protests on Thursday, police said.", vec!["lede_said", "lede_when"]),
    ] {
        let mut found: Vec<&str> = formats(title, summary, url).into_iter().filter(|(k, v)| *v && *k != "no_summary").map(|(k, _)| k).collect();
        found.sort();
        assert_eq!(found, signals, "{title}");
    }
}

// ---------- local time, country cards, and the news model ----------

#[test]
fn local_time_where_it_happens() {
    crate::support::paths::for_tests();
    let tz = |iso: &str, at: Option<(f64, f64)>| crate::geo::timezone(Some(iso), at).unwrap();
    assert_eq!(tz("FR", None), "Europe/Paris");
    assert_eq!(tz("US", Some((34.05, -118.24))), "America/Los_Angeles");
    assert_eq!(tz("US", None), "America/New_York"); // the capital's
    assert_eq!(tz("RU", Some((43.1, 131.9))), "Asia/Vladivostok");
    assert_eq!(tz("HK", None), "Asia/Hong_Kong");
}

#[test]
fn a_country_card() {
    crate::support::paths::for_tests();
    let card = crate::geo::country("FR").unwrap();
    let field = |k: &str| card[k].as_str().unwrap_or("").to_string();
    assert_eq!([field("name"), field("capital"), field("leader"), field("zone")], ["France", "Paris", "Macron", "Europe/Paris"]);
    assert!(crate::geo::country("XX").is_none());
}

fn news_items() -> Vec<Item> {
    let mut opinion = article("bbc", "Opinion: The protests are a warning", 1);
    let mut budget = article("bbc", "Parliament passes the budget after a late vote", 1);
    opinion.url = "https://example.com/world/1".into();
    budget.url = "https://example.com/world/2".into();
    budget.summary = Some("Lawmakers approved the budget on Tuesday.".into());
    vec![opinion, budget]
}

/// A news model that only looks at the headline rule.
fn headline_model(evidence: Option<Vec<&str>>, threshold: f64) -> Option<serde_json::Value> {
    let names = crate::engine::news::evidence_names();
    let weights: Vec<f64> = names.iter().map(|n| if *n == "headline" { 8.0 } else { 0.0 }).chain(std::iter::repeat_n(0.0, 65)).collect();
    Some(serde_json::json!({"evidence": evidence.unwrap_or(names), "tokens": ["outlet:bbc"], "mean": vec![0.0; 256],
                                   "components": vec![vec![0.0; 256]; 64], "weights": weights, "bias": -4.0, "threshold": threshold}))
}

fn kept(items: &[Item]) -> Vec<String> {
    crate::engine::news::news_only(items).into_iter().map(|a| a.title).collect()
}

#[test]
fn without_a_model_the_rules_decide() {
    let items = news_items();
    assert_eq!(hand(|| kept(&items)), [items[1].title.clone()]);
}

#[test]
fn a_model_saved_for_other_evidence_is_not_used() {
    let items = news_items();
    // the rules decide, not a model that would drop everything
    assert_eq!(learn::using(headline_model(Some(vec!["headline", "url"]), 0.0), || kept(&items)), [items[1].title.clone()]);
}

#[test]
fn the_model_drops_what_it_is_sure_isnt_news() {
    crate::support::paths::for_tests();
    if !crate::ml::embed::available() {
        eprintln!("skipped: needs the embedding model");
        return;
    }
    let items = news_items();
    assert_eq!(learn::using(headline_model(None, 0.5), || kept(&items)), [items[1].title.clone()]);
    assert!(learn::using(headline_model(None, 0.0), || kept(&items)).is_empty(), "everything scores above a zero threshold");
}
