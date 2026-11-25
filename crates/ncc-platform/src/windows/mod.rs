//! Windows backend: WFP enforcement, ETW traffic and spawn sources, and helper
//! installation through the service control manager.

pub mod enforcer;
pub mod helper;
pub mod spawn;
pub mod traffic;
pub mod wfp;

pub use enforcer::{WindowsApplied, WindowsEnforcer};
pub use helper::WindowsHelperInstaller;
pub use spawn::EtwSpawnWatcher;
pub use traffic::EtwTrafficSource;
