//! The plumbing every part uses: asking the web (http), the database (db), why a source
//! failed (failure), where files are (paths), seeded randomness (random) and small helpers
//! for words and numbers (common).

pub mod common;
pub mod db;
pub mod failure;
pub mod http;
pub mod paths;
pub mod random;
