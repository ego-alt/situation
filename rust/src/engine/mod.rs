//! The news engine, one fetch at a time (pipeline): is each article news (news, stage 1),
//! which report one event (cluster, stage 2, checked by the language model in review;
//! local for Hong Kong's own), which events are one running story (situations, stage 3), how
//! much each matters (judge, tier) and where it stands (momentum), and the wars Wikipedia lists as ongoing (ongoing). The shapes passed between them are model; text is how they read words.

pub mod cluster;
pub mod judge;
pub mod local;
pub mod model;
pub mod momentum;
pub mod news;
pub mod ongoing;
pub mod pipeline;
pub mod review;
pub mod situations;
pub mod text;
pub mod tier;
