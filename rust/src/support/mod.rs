//! The plumbing every part uses: reading the command line (cli), asking the web (http), asking the stack's language model (llm), reading and writing HTML (html), the database (db), why a source
//! failed (failure), where files are (paths), seeded randomness (random) and small helpers
//! for words and numbers (common).

pub mod cli;
pub mod common;
pub mod db;
pub mod failure;
pub mod html;
pub mod http;
pub mod llm;
pub mod paths;
pub mod random;
