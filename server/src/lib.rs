//! The engine of Block IO as an HTTP service.
//!
//! It is organized like Bia: a module for each thing, with its controller and its service, and `crosscutting` for what
//! all of them need. Start reading at [`App`].

mod app;
mod blob;
mod crosscutting;
mod maintenance;
mod stats;

pub use app::App;
pub use crosscutting::common::{EnvironmentService, LoggerService};
