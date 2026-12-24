//! The news engine, one fetch at a time (pipeline): is each article news (news, stage 1),
//! which report one event (cluster, stage 2, checked by the language model in review), which events are one running story
//! (situations, stage 3), how much each matters (score), and the wars Wikipedia lists as
//! ongoing (ongoing). The shapes passed between them are model; text is how they read words.

pub mod cluster;
pub mod model;
pub mod news;
pub mod ongoing;
pub mod pipeline;
pub mod review;
pub mod score;
pub mod situations;
pub mod text;
