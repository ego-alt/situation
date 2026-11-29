//! The journals Dispatch reads and which of their papers belong (journals.py), written by
//! tools/build_journals_rs.py: change journals.py, then run it again.

pub struct Journal {
    pub key: &'static str,
    pub name: &'static str,
    pub issn: &'static str,
    pub scope: &'static str,
    pub commentary: &'static str,
    pub rank: i64,
    pub subject_feeds: &'static [&'static str],
    pub cover_page: &'static str,
    pub commentary_page_type: &'static str,
    pub commentary_title: &'static str,
}

pub static JOURNALS: &[Journal] = &[
    Journal { key: "nature", name: "Nature", issn: "0028-0836", scope: "subject", commentary: "News & Views", rank: 1, subject_feeds: &["https://www.nature.com/subjects/neuroscience/nature.rss", "https://www.nature.com/subjects/psychology/nature.rss", "https://www.nature.com/subjects/human-behaviour/nature.rss", "https://www.nature.com/subjects/social-sciences/nature.rss", "https://www.nature.com/subjects/zoology/nature.rss", "https://www.nature.com/subjects/animal-behaviour/nature.rss", "https://www.nature.com/subjects/evolution/nature.rss", "https://www.nature.com/subjects/palaeontology/nature.rss"], cover_page: "https://www.nature.com/nature/current-issue", commentary_page_type: "News And Views", commentary_title: "" },
    Journal { key: "science", name: "Science", issn: "0036-8075", scope: "words", commentary: "Perspective", rank: 2, subject_feeds: &[], cover_page: "", commentary_page_type: "", commentary_title: "" },
    Journal { key: "neuron", name: "Neuron", issn: "0896-6273", scope: "all", commentary: "Preview", rank: 3, subject_feeds: &[], cover_page: "", commentary_page_type: "", commentary_title: "" },
    Journal { key: "currentbiology", name: "Current Biology", issn: "0960-9822", scope: "words", commentary: "Dispatch", rank: 4, subject_feeds: &[], cover_page: "", commentary_page_type: "", commentary_title: "[^:]{3,40}: " },
    Journal { key: "pnas", name: "PNAS", issn: "0027-8424", scope: "words", commentary: "Commentary", rank: 5, subject_feeds: &[], cover_page: "", commentary_page_type: "", commentary_title: "" },
    Journal { key: "plosbiology", name: "PLOS Biology", issn: "1544-9173", scope: "words", commentary: "Primer", rank: 6, subject_feeds: &[], cover_page: "", commentary_page_type: "", commentary_title: "" },
];

pub fn by_key(key: &str) -> Option<&'static Journal> {
    JOURNALS.iter().find(|j| j.key == key)
}

/// What the paper is about, each field's words as one pattern (case-insensitive).
pub static FIELDS: &[(&str, &str)] = &[
    ("brain", "\\b(brains?|neur(?!al networks?)\\w*|cortex|cortical|synap\\w*|hippocamp\\w*|cerebell\\w*|thalam\\w*|hypothalam\\w*|amygdala\\w*|striat\\w*|glia\\w*|astrocyt\\w*|microglia\\w*|oligodendrocyt\\w*|axon\\w*|dendrit\\w*|spinal cords?|nervous systems?|alzheimer\\w*|parkinson\\w*|epilep\\w*|schizophreni\\w*|psychiatr\\w*|optogenetic\\w*|electrophysiolog\\w*|dopamin\\w*|serotonin\\w*)\\b"),
    ("animals", "\\b(animals?|zoolog\\w*|mammal\\w*|birds?|avian|songbirds?|insects?|beetles?|butterfl\\w*|moths?|ants?|bees?|wasps?|spiders?|fish\\w*|sharks?|frogs?|amphibian\\w*|reptil\\w*|lizards?|snakes?|turtles?|crocodil\\w*|primates?|monkeys?|apes?|chimpanzee\\w*|gorillas?|whales?|dolphins?|seals?|marsupial\\w*|vertebrate\\w*|invertebrate\\w*|coral\\w*|octop\\w*|squid|cephalopod\\w*|crustacean\\w*|crabs?|snails?|mollus\\w*|dinosaur\\w*|fossil\\w*|pterosaur\\w*|predators?|prey|foraging|mating|courtship|herbivor\\w*|carnivor\\w*|venom\\w*|camouflage|echolocat\\w*|wildlife|wolves|wolf|lions?|elephants?|penguins?|parrots?|crows?|corvid\\w*)\\b"),
    ("people", "\\b(psycholog\\w*|societ\\w*|linguist\\w*|languages?|econom\\w*|inequalit\\w*|cooperation|politic\\w*|democra\\w*|voters?|elections?|homin\\w*|neanderthal\\w*|archaeolog\\w*|marriage|kinship|educat\\w*|poverty|wealth\\w*|cities|urban\\w*|childhood|beliefs?|moral\\w*|religio\\w*|incomes?|institutions?|governments?|misinformation|happiness|well-being|lonel\\w*)\\b"),
    ("evolution", "\\b((?<!directed )evolution\\w*|co-?evol\\w*|phylogen\\w*|speciation|natural selection|sexual selection|adaptive radiations?|ancestr\\w*|common ancestors?|domesticat\\w*|extinct\\w*|pal(?:a|ae)?eontolog\\w*|cambrian|clades?|convergent|hybridi[sz]ation)\\b"),
];

/// What it leaves out, whatever else a paper is about.
pub const LEFT_OUT: &str = "\\b(climate (?:change|warming|crisis|polic\\w*|mitigation|adaptation|hazards?|risks?|action)|global warming|carbon (?:emissions?|budgets?|sinks?|sequestration|storage|cycle|footprints?)|decarboni[sz]\\w*|greenhouse|net[- ]zero|fossil fuels?|renewable energy|deforest\\w*|reforest\\w*|rewilding|land[- ]use|biodiversity (?:loss|decline|conservation)|(?<!sequence )(?<!evolutionary )conservation(?! of)|protected areas?|habitat loss|endangered|extinction risk|invasive species|ecosystem services|sustainab\\w*|pollution|pollutants?|pesticides?|fisheries|overfish\\w*)\\b";
