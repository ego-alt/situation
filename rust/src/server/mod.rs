//! The server: the routes (web), the page's data as it's published after each round (page),
//! and the loop that fetches the news and makes up Dispatch (job).

pub mod job;
pub mod page;
pub mod web;

pub use web::serve;

/// The port the server listens on unless told otherwise (the image's, and the health check's).
pub const PORT: u16 = 8000;

