//! What the engine learns and knows of meaning: the static embedding (embed) with its
//! tokenizer (wordpiece), and the small models fitted on labelled news (learn).

pub mod embed;
pub mod learn;
pub mod wordpiece;
