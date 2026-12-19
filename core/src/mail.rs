//! Messages between cores. Filled in with the cross-core queues; for now
//! there is nothing to deliver.

/// Handles every message waiting for this core.
pub fn deliver() {}

/// True if a message is waiting for this core.
pub fn waiting() -> bool {
    false
}
