//! Everything Situation reads from outside, in one place: the news outlets, Dispatch's
//! journals, and every other service (endpoints). Each is an [`Endpoint`]: its key (the name
//! source_status and the logs use), its name, its address and who to credit. Reading and
//! making sense of them is ingest/ (the news and the live layers) and dispatch/ (the issue).

pub mod endpoints;
pub mod journals;
pub mod outlets;

/// A place Situation reads from.
pub struct Endpoint {
    /// Its key: source_status's, and the logs'.
    pub key: &'static str,
    /// Its name, as the page credits it.
    pub name: &'static str,
    pub url: &'static str,
}
