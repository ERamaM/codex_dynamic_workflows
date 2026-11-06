//! Durable per-run data and ownership; no processes or network.

mod error;
mod events;
mod journal;
mod lock;
mod paths;
mod sink;
pub use error::StoreError;
pub use events::{append_event, read_events};
pub use journal::{Journal, JournalEntry, StoredOutcome, read_journal};
pub use lock::RunLock;
pub use paths::{RunDir, state_root};
pub use sink::RunSink;

#[cfg(test)]
mod tests;
