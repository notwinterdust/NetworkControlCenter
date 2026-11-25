//! `InterfaceProvider` combining `sysinfo::Networks` (the interface set) with
//! `if_addrs` (addresses and the loopback flag).

use std::collections::{BTreeMap, BTreeSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use ncc_core::{InterfaceProvider, SourceError};
use ncc_types::{InterfaceId, InterfaceInfo, InterfaceKind};
use sysinfo::Networks;

/// Cheap to clone: the sysinfo handle is shared behind an `Arc`.
#[derive(Clone)]
pub struct SysinfoInterfaceProvider {
    networks: Arc<Mutex<Networks>>,
}

impl SysinfoInterfaceProvider {
    pub fn new() -> Self {
        Self {
            networks: Arc::new(Mutex::new(Networks::new_with_refreshed_list())),
        }
    }
}

impl Default for SysinfoInterfaceProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl InterfaceProvider for SysinfoInterfaceProvider {
    async fn list(&self) -> Result<Vec<InterfaceInfo>, SourceError> {
        // The union of both sources: sysinfo sees interfaces that carry no address yet.
        let mut names: BTreeSet<String> = BTreeSet::new();
        {
            let mut networks = self
                .networks
                .lock()
                .map_err(|_| SourceError::Io("interface provider lock poisoned".to_string()))?;
            networks.refresh_list();
            names.extend(networks.list().keys().cloned());
        }

        let addresses = if_addrs::get_if_addrs()
            .map_err(|err| SourceError::Io(format!("if_addrs: {err}")))?;
        let mut by_name: BTreeMap<String, Vec<if_addrs::Interface>> = BTreeMap::new();
        for interface in addresses {
            names.insert(interface.name.clone());
            by_name
                .entry(interface.name.clone())
                .or_default()
                .push(interface);
        }

        let mut out = Vec::with_capacity(names.len());
        for name in names {
            let entries = by_name.get(&name).map(Vec::as_slice).unwrap_or(&[]);
            let loopback = name == "lo"
                || name == "lo0"
                || entries.iter().any(if_addrs::Interface::is_loopback);
            let mut ips: BTreeSet<String> = BTreeSet::new();
            let mut is_up = false;
            for entry in entries {
                ips.insert(entry.ip().to_string());
                // is_up means "carries at least one routable address", not "admin up".
                if !entry.is_link_local() {
                    is_up = true;
                }
            }
            out.push(InterfaceInfo {
                id: InterfaceId(name.clone()),
                display_name: name,
                // RULE: when unsure => Other, never guess Wifi (sysinfo reports no
                // wireless information, so nothing else can be concluded safely).
                kind: if loopback {
                    InterfaceKind::Loopback
                } else {
                    InterfaceKind::Other
                },
                is_up,
                addresses: ips.into_iter().collect(),
            });
        }
        Ok(out)
    }

    fn interface_for_addr(&self, ip: IpAddr) -> Option<InterfaceId> {
        let addresses = if_addrs::get_if_addrs().ok()?;
        addresses
            .iter()
            .find(|interface| interface.ip() == ip)
            .map(|interface| InterfaceId(interface.name.clone()))
    }
}
