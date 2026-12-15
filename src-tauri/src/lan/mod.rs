//! Mobile capture: an opt-in page on the local network.
//!
//! The phone has no app, no account and no cloud: it opens `http://<this
//! machine>:17600/` on the same Wi-Fi, types a one-time pairing code, and sends
//! plain text. Everything else about this module is a limit on that sentence:
//!
//! - **Off by default**, and it only listens on one interface's IPv4 address —
//!   never `0.0.0.0`, never IPv6.
//! - Requests from outside that address's subnet are refused before routing.
//! - A one-time pairing code buys a session token; without a live token the
//!   write endpoint refuses everything.
//! - Only ordinary plaintext is accepted. Content that claims to be encrypted,
//!   or that looks like key material, is rejected with a reason (the same rule
//!   the inbox applies) instead of being written to disk.
//! - Bodies are size-capped and writes are rate-limited per address, so a
//!   device on the same network cannot use the page as a bulk write channel.
//! - It is plain HTTP on purpose: a self-signed certificate only produces
//!   warnings on a phone. The page says so, in both languages.
//!
//! Notes are not written by a second code path: the text is dropped into
//! `inbox/` and the ordinary inbox sweep turns it into a note (see
//! `core::inbox::import_lan_capture`), so identity and duplicate detection are
//! shared with every other external writer.

mod addr;
mod page;
mod server;
#[cfg(test)]
mod tests;

pub use addr::discover;
pub use server::{LanServer, NoteSink};

use serde::Serialize;

/// What the settings screen shows about the LAN page.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanStatus {
    pub enabled: bool,
    /// `192.168.1.5:17600`; empty while the page is off.
    pub address: String,
    /// `http://192.168.1.5:17600/`; empty while the page is off.
    pub url: String,
    /// The one-time code, absent once a device has used it.
    pub pairing_code: Option<String>,
    /// Devices holding a session token right now.
    pub devices: usize,
    /// Local time of the last note written from the page.
    pub last_write: Option<String>,
}

impl LanStatus {
    /// The status to report while the page is not listening.
    pub fn off() -> Self {
        Self {
            enabled: false,
            address: String::new(),
            url: String::new(),
            pairing_code: None,
            devices: 0,
            last_write: None,
        }
    }
}
