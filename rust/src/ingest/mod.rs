//! Reading the world: the outlets' feeds and Wikipedia (fetch, with feed's RSS and Atom
//! reader), the disaster services (signals), and the live layers (live): sirens, outages,
//! GPS jamming and military aircraft.

pub mod feed;
pub mod fetch;
pub mod live;
pub mod signals;
