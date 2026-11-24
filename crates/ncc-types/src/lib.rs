//! Shared DTOs between Rust and TypeScript (ts-rs). NO logic, NO OS code.

pub mod api;
pub mod error;
pub mod events;
pub mod interface;
pub mod process;
pub mod protocol;
pub mod rule;
pub mod settings;
pub mod state;

pub use api::*;
pub use error::*;
pub use events::*;
pub use interface::*;
pub use process::*;
pub use protocol::*;
pub use rule::*;
pub use settings::*;
pub use state::*;
