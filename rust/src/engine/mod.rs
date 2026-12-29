//! The news engine, one fetch at a time (pipeline): is each article news (news, stage 1),
//! which report one event (cluster, stage 2, or local for Hong Kong's own, then the language
//! model's split and merge, kept in answers), which events are one running story (situations,
//! stage 3), how much each matters (judge, tier) and where it stands (momentum), and the wars
//! Wikipedia lists as ongoing (ongoing). The shapes passed between them are model; text is how
//! they read words.

pub mod answers;
pub mod cluster;
pub mod follows;
pub mod judge;
pub mod local;
pub mod merge;
pub mod model;
pub mod momentum;
pub mod news;
pub mod ongoing;
pub mod pipeline;
pub mod situations;
pub mod split;
pub mod text;
pub mod tier;
