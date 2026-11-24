use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::interface::InterfaceSelection;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct Settings {
    pub interface: InterfaceSelection,
    /// 500..=5000, default 1000.
    pub tick_ms: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            interface: InterfaceSelection::All,
            tick_ms: 1000,
        }
    }
}
