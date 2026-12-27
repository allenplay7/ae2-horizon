//! Standalone Horizon SDK contracts. Keep the names, order and signatures stable.
use mod_api::{CapabilityKey, ItemCapabilityKey, ServerHost, Transaction};

/// The full ME Interface. Only registered, component-free custom keys.
/// Missing endpoints and unsuccessful calls must never mint resources.
#[mod_api::extension]
pub trait MeResourceGrid: Send + Sync {
    fn count(&self, host: &mut dyn ServerHost, kind: &str, id: &str) -> Option<i64>;
    fn transfer(&self, host: &mut dyn ServerHost, tx: &Transaction, kind: &str,
        id: &str, amount: u32, into_grid: bool, simulate: bool) -> Option<u32>;
}
pub const ME_RESOURCE_GRID: CapabilityKey<dyn MeResourceGrid> =
    CapabilityKey::extension("ae2:resource_grid_v1");

/// A side-aware block or item handler for a single custom resource type.
/// All quantities use raw units. Implementations must honor the caller's transaction.
#[mod_api::extension]
pub trait ResourcePort: Send + Sync {
    fn kind(&self, host: &mut dyn ServerHost) -> String;
    fn slots(&self, host: &mut dyn ServerHost) -> u32;
    fn resource(&self, host: &mut dyn ServerHost, slot: u32) -> String;
    fn amount(&self, host: &mut dyn ServerHost, slot: u32) -> i64;
    fn insert(&self, host: &mut dyn ServerHost, tx: &Transaction, id: &str, amount: u32) -> u32;
    fn extract(&self, host: &mut dyn ServerHost, tx: &Transaction, id: &str, amount: u32) -> u32;
}
pub const RESOURCE_PORT: CapabilityKey<dyn ResourcePort> =
    CapabilityKey::extension("ae2:resource_port_v1");
pub const ITEM_RESOURCE_PORT: ItemCapabilityKey<dyn ResourcePort> =
    ItemCapabilityKey::extension("ae2:item_resource_port_v1");
