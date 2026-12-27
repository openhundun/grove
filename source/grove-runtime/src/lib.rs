//! Read-only Git and filesystem operations behind the typed request boundary, plus the explicit fetch action.
pub mod bus;
mod fetch;
mod fs;
mod git;
pub use fetch::fetch_all;
pub use git::ignored_directories;
