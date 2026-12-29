//! The commands run on the Mac on a copy of the database, never by the server: fitting and
//! checking the news model and the grouping (train), data for the Python tools (export), the pipeline's
//! recorded outputs (parity), the labelled ground truth (groundtruth) and how a grouping is
//! scored against it (metrics).

pub mod export;
pub mod groundtruth;
pub mod metrics;
pub mod parity;
pub mod train;
