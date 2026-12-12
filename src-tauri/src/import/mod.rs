//! Importing notes from other tools.
//!
//! Each source lives in its own module. Import is strictly one-way and
//! read-only on the source: the app never writes into another application's
//! data, and a failed import must leave the existing library untouched.

pub mod snt;
