// Task 1 lands the key-storage interface ahead of its consumers: the HTTP
// client and AI commands arrive in later tasks. Keep the module quiet until
// those call sites exist instead of scattering per-item allows.
#[allow(dead_code)]
pub mod config;
