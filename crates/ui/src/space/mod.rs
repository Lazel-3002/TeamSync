//! Groups and PC-hosted servers: signed/encrypted event logs over MQTT,
//! IndexedDB persistence, and their views (port of js/space + js/ui).

pub mod crypto;
pub mod dm_e2ee;
pub mod store;
pub mod groups;
pub mod servers;
pub mod group_view;
pub mod server_view;
pub mod server_dialogs;
