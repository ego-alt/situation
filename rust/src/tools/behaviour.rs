//! What the engine does on real days of news (parity/snapshots/) and on made-up stories:
//! grouping, tiers, places, headlines and what counts as news. The parity tests hold the
//! whole pipeline to its recorded output; these say, in words, what it's for.

use std::collections::HashMap;

use chrono::{Duration, TimeZone, Utc};

use crate::engine::cluster::{cluster, groups};
use crate::engine::model::{Item, Time};
use crate::engine::news::{formats, is_news};
use crate::engine::score::{Assessment, BACKGROUND, HEADLINE, MAJOR, assess, clean_title, is_headline, match_itn, pick_headline};
use crate::geo::{locate, places, spots};
use crate::ml::learn;
use crate::server::page::develops;
use crate::sources::outlets::by_key;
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
    learn::using(HashMap::new(), f)
}

fn judge(g: &[Item], itn: Option<&str>, fresh: bool) -> Assessment {
    assess(g, locate(g).as_ref(), itn, now(), fresh, None)
}

fn article(source: &str, position: Option<i64>, title: &str, hours: i64) -> Item {
    Item {
        id: 0,
        source: source.into(),
        outlet: by_key(source).unwrap().outlet.into(),
        title: title.into(),
        summary: None,
        url: format!("https://example.com/{source}/{hours}"),
        position,
        published: now() - Duration::hours(hours),
    }
}

/// A story four outlets broke `broke` hours ago, and `recent` more still writing about it.
fn story(broke: i64, outlets: &[&str], recent: usize, title: &str) -> Vec<Item> {
    let mut out: Vec<Item> = outlets.iter().map(|o| article(o, Some(9), title, broke)).collect();
    out.extend(["france24", "dw", "npr"][..recent].iter().map(|o| article(o, Some(9), title, 1)));
    out
}

const FOUR: [&str; 4] = ["bbc", "nyt", "guardian", "aljazeera"];

// ---------- grouping and tiers on a real day ----------

#[test]
fn the_french_riots_are_one_story_across_many_outlets() {
    hand(|| {
        let (items, _) = snapshot("2026-10-18");
        let g = groups(&items);
        let france = find(&g, &["macron", "violence"]);
        assert!(france.iter().map(|a| &a.outlet).collect::<std::collections::HashSet<_>>().len() >= 9);
    });
}

#[test]
fn local_holiday_chatter_stays_off_the_screen() {
    hand(|| {
        let (items, _) = snapshot("2026-10-18");
        let g = groups(&items);
        assert_eq!(judge(find(&g, &["huanggang"]), None, true).tier, BACKGROUND);
    });
}

#[test]
fn tiers_on_the_day() {
    hand(|| {
        let (items, itn) = snapshot("2026-10-18");
        let g = groups(&items);
        let matched = match_itn(&g, &itn, 0.2);
        let judged: Vec<Assessment> = g.iter().enumerate().map(|(k, s)| judge(s, matched.get(&k).map(String::as_str), true)).collect();
        let major: Vec<String> = judged.iter().filter(|a| a.tier == MAJOR).map(|a| a.headline.to_lowercase()).collect();
        for word in ["macron", "wainwright", "houthi"] {
            assert!(major.iter().any(|h| h.contains(word)), "{word} in {major:?}");
        }
        assert_eq!(major.len(), 3, "Zelensky's US talks are PRIORITY");
        assert!(!judged.iter().any(|a| a.headline.to_lowercase().contains("crawford") && a.tier != BACKGROUND));
        assert!(judged.iter().filter(|a| a.tier != BACKGROUND).count() <= 10, "a high bar");
        let itn_hits: Vec<String> = judged.iter().filter(|a| a.itn.is_some()).map(|a| a.headline.to_lowercase()).collect();
        assert!(itn_hits.iter().any(|h| h.contains("macron")) && itn_hits.iter().any(|h| h.contains("houthi")));
    });
}

#[test]
fn in_the_news_makes_flash_only_for_a_day() {
    hand(|| {
        let (items, _) = snapshot("2026-10-18");
        let g = groups(&items);
        let houthi = find(&g, &["houthi"]);
        assert_eq!(judge(houthi, Some("Houthi attacks on Saudi airports"), true).tier, MAJOR);
        assert_eq!(judge(houthi, Some("Houthi attacks on Saudi airports"), false).tier, HEADLINE);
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
                outlet: by_key(source).unwrap().outlet.into(),
                title: a["title"].as_str().unwrap().into(),
                summary: a["summary"].as_str().filter(|s| !s.is_empty()).map(str::to_string),
                url: format!("https://example.com/{n}"),
                position: a["position"].as_i64(),
                published: crate::support::db::parse_time(a["published"].as_str().unwrap()).unwrap(),
            }
        })
        .collect();
    let g = groups(&items);
    let (italy, france): (Vec<&Vec<Item>>, Vec<&Vec<Item>>) = g.iter().partition(|g| g.iter().any(|a| a.title.contains("Milan")));
    assert!(!italy.is_empty(), "the Milan articles went missing");
    for g in italy {
        assert_eq!(locate(g).unwrap().iso, "IT");
        assert!(!g.iter().any(|a| a.title.starts_with("France") || a.title.starts_with("French")));
    }
    for g in france {
        assert_eq!(locate(g).unwrap().iso, "FR");
    }
}

/// Taiwan's police cracking down on election meddling and Iran's authorities cracking down
/// on dissent, as they were grouped on 6 Nov 2026: alike in two words, nothing else.
#[test]
fn one_shared_phrase_is_not_one_event() {
    let others = ["Floods force thousands from homes in Bangladesh", "Central bank holds rates steady",
                  "Parliament passes budget after late vote", "Typhoon Champi brushes past Taiwan",
                  "Wildfire spreads near Athens suburbs", "Train strike halts services in Germany"];
    let mut items = vec![article("taipeitimes", None, "NPA cracks down on meddling", 1), article("ap", None, "Authorities crack down on dissent", 2)];
    items.extend(others.iter().zip(["bbc", "nyt", "guardian", "aljazeera", "dw", "npr"]).enumerate().map(|(i, (t, o))| article(o, None, t, 3 + i as i64)));
    assert!(!cluster(&items).iter().any(|g| g.contains(&0) && g.contains(&1)));
}

#[test]
fn a_wires_copy_is_not_a_second_vote() {
    let title = "China's economy grows 4.5% in third quarter on robust exports";
    let arts = [article("reuters", None, title, 1), article("cna", None, title, 2), article("bbc", None, "China's growth beats forecasts as exports boom", 3)];
    assert_eq!(crate::engine::score::copies(&arts), ["cna".to_string()].into());
    // the bar scales with how many newsrooms are writing
    assert_eq!((crate::engine::score::need(4, Some(13)), crate::engine::score::need(4, Some(16)), crate::engine::score::need(4, None)), (4, 5, 4));
}

#[test]
fn a_headline_names_the_storys_country() {
    let italy = article("bbc", None, "Italy deploys troops into Milan", 1);
    let france = article("dw", None, "France extends curfews in Paris", 1);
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

// ---------- the score ----------

#[test]
fn one_late_report_does_not_rename_a_story() {
    hand(|| {
        let vote = "Pope Leo becomes first pontiff to vote in a US election";
        let truce = "Pope Leo hopes the truce could spur peace efforts";
        let mut s: Vec<Item> = ["ap", "bbc", "guardian"].iter().map(|o| article(o, None, vote, 20)).collect();
        s.push(article("reuters", None, truce, 2));
        assert_eq!(assess(&s, None, None, now(), true, None).headline, vote, "the headline moves on once two outlets carry it");
        s.push(article("nyt", None, truce, 1));
        assert_eq!(assess(&s, None, None, now(), true, None).headline, truce);
    });
}

#[test]
fn only_front_page_feeds_can_lead() {
    hand(|| {
        let odesa = "Huge blast hits port city of Odesa";
        let newest_first = vec![article("aljazeera", Some(0), odesa, 1), article("dw", Some(0), odesa, 1), article("france24", Some(1), odesa, 1)];
        let a = assess(&newest_first, None, None, now(), true, None);
        assert_eq!((a.leads, a.tier), (0, BACKGROUND), "their top spot means recent, not lead");
        let mut with_bbc = newest_first[..2].to_vec();
        with_bbc.push(article("bbc", Some(0), odesa, 1));
        let a = assess(&with_bbc, None, None, now(), true, None);
        assert_eq!((a.leads, a.tier), (1, HEADLINE));
    });
}

#[test]
fn a_story_fades_from_when_it_broke_unless_still_written_about() {
    hand(|| {
        let score = |s: Vec<Item>| assess(&s, None, None, now(), true, None).score;
        let quake = "Earthquake hits city";
        assert!(score(story(26, &FOUR, 0, quake)) < score(story(2, &FOUR, 0, quake)) * 0.5, "yesterday's yields to today's");
        assert!(score(story(26, &FOUR, 3, quake)) > score(story(26, &FOUR, 0, quake)) * 1.5);
    });
}

#[test]
fn sport_and_celebrity_stay_below_the_bar() {
    hand(|| {
        let soft = story(1, &FOUR, 0, "Ronaldo banned for 30 days over spat");
        assert_eq!(assess(&soft, None, None, now(), true, None).tier, BACKGROUND);
        assert_eq!(assess(&soft, None, Some("ITN item"), now(), true, None).tier, BACKGROUND, "even a final on ITN");
    });
}

#[test]
fn wikipedia_confirms_rather_than_decides() {
    hand(|| {
        let tier = |s: &[Item], itn: Option<&str>, fresh: bool| assess(s, None, itn, now(), fresh, None).tier;
        let two = story(1, &["bbc", "nyt"], 0, "Earthquake hits city");
        assert_eq!(tier(&two, None, true), BACKGROUND);
        assert_eq!(tier(&two, Some("ITN item"), true), HEADLINE, "under-covered: lifted, not FLASH");
        let four = story(1, &FOUR, 0, "Earthquake hits city");
        assert_eq!(tier(&four, Some("ITN item"), true), MAJOR);
        assert_eq!(tier(&four, Some("ITN item"), false), HEADLINE);
        let bonus = assess(&four, None, Some("ITN item"), now(), true, None).score - assess(&four, None, None, now(), true, None).score;
        assert_eq!((bonus * 10.0).round() / 10.0, 2.0);
    });
}

#[test]
fn a_story_is_named_by_its_last_half_day() {
    hand(|| {
        let old = story(30, &["bbc", "nyt", "guardian"], 0, "Riots spread across France");
        let new = story(2, &["aljazeera", "dw"], 0, "Curfew imposed in Paris after riots");
        let both: Vec<Item> = old.iter().chain(&new).cloned().collect();
        assert_eq!(assess(&both, None, None, now(), true, None).headline, "Curfew imposed in Paris after riots");
        assert_eq!(assess(&old, None, None, now(), true, None).headline, "Riots spread across France", "nothing recent: its own");
    });
}

#[test]
fn headlines_skip_live_blogs_emoji_labels_and_topic_pages() {
    let live = article("bbc", None, "🔴 Watch live: Macron addresses the nation", 1);
    let said = article("nyt", None, "Macron condemns violence", 1);
    assert_eq!(pick_headline(&[&live, &said], None), "Macron condemns violence");
    assert_eq!(clean_title("🔴Live: Paris braces"), "Paris braces");
    assert_eq!(clean_title("France protests escalate with riots – The Latest"), "France protests escalate with riots");
    assert!(!is_headline("Saudi Arabia"));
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
    let item = |title: &str, url: &str| Item { url: url.into(), ..article("bbc", None, title, 1) };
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
    let mut opinion = article("bbc", None, "Opinion: The protests are a warning", 1);
    let mut budget = article("bbc", None, "Parliament passes the budget after a late vote", 1);
    opinion.url = "https://example.com/world/1".into();
    budget.url = "https://example.com/world/2".into();
    budget.summary = Some("Lawmakers approved the budget on Tuesday.".into());
    vec![opinion, budget]
}

/// A news model that only looks at the headline rule.
fn headline_model(evidence: Option<Vec<&str>>, threshold: f64) -> HashMap<String, serde_json::Value> {
    let names = crate::engine::news::evidence_names();
    let weights: Vec<f64> = names.iter().map(|n| if *n == "headline" { 8.0 } else { 0.0 }).chain(std::iter::repeat_n(0.0, 65)).collect();
    let model = serde_json::json!({"evidence": evidence.unwrap_or(names), "tokens": ["outlet:bbc"], "mean": vec![0.0; 256],
                                   "components": vec![vec![0.0; 256]; 64], "weights": weights, "bias": -4.0, "threshold": threshold});
    HashMap::from([("news".to_string(), model)])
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
