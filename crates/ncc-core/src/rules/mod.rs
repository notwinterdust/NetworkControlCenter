//! Rule storage and matching. No OS code.

pub mod matcher;
mod store;

pub use store::{RuleLoadOutcome, RuleLoadStatus, RuleStore};
