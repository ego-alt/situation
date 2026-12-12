//! The server: the routes (web), the page's data as it's published after each round (page),
//! and the loop that fetches the news and makes up Dispatch (job).

pub mod job;
pub mod page;
pub mod web;

pub use web::serve;
