//! Delivery and bounded watches scoped to an explicitly hosted Codex session.
mod delivery;
mod envelope;
mod session;
pub use delivery::{CodexQueueDelivery, Delivery, DeliveryError};
pub use envelope::{wrap_external_event, wrap_scheduled_prompt};
pub use session::{HostEndpoint, SessionHost, SessionRef};
