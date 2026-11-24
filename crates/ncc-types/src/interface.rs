use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// OS interface name: `eth0`, `Wi-Fi`, `en0`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct InterfaceId(pub String);

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[ts(export, export_to = "../../../src/bindings/")]
pub struct InterfaceInfo {
    pub id: InterfaceId,
    pub display_name: String,
    pub kind: InterfaceKind,
    pub is_up: bool,
    /// IPs as text.
    pub addresses: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export, export_to = "../../../src/bindings/")]
pub enum InterfaceKind {
    Loopback,
    Ethernet,
    Wifi,
    Virtual,
    Other,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, TS)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[ts(export, export_to = "../../../src/bindings/")]
pub enum InterfaceSelection {
    /// Every non-loopback interface.
    All,
    One {
        id: InterfaceId,
    },
}
