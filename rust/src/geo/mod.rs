//! Where a story happens: an offline lookup of countries (names, demonyms,
//! capitals, big cities, leaders) in headlines and summaries, the cities and regions
//! inside them (the gazetteer), time zones and country cards: countries.rs, places.rs and
//! facts.rs, and the map's projection (projection.rs).

mod countries;
mod facts;
mod places;
pub mod projection;

pub use countries::{ALIASES, DEMONYMS, TABLE, alternates, country_place, get, locate, mentions, place_names, places};
pub use facts::{country, from_iso3, short_name, timezone, warm};
pub use places::{spots, surnames};

