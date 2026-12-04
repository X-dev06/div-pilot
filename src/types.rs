use soroban_sdk::{contracttype, Address};

// ─── Stream status ────────────────────────────────────────────────────────────

/// Lifecycle states of a payroll stream.
#[contracttype]
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StreamStatus {
    /// Accrual is running normally.
    Active,
    /// Employer has paused the stream; no accrual while paused.
    Paused,
    /// Employer cancelled the stream; employee received accrued share, employer
    /// was refunded the remainder.
    Cancelled,
    /// The stream ran to its natural `end_time` and all funds were withdrawn.
    Completed,
}

// ─── Core stream record ────────────────────────────────────────────────────────

/// All persistent data for one payroll stream.
///
/// This struct is stored in persistent storage under `DataKey::Stream(id)` and
/// has its TTL extended on every read and write.
#[contracttype]
#[derive(Clone, Debug)]
pub struct Stream {
    /// Unique, monotonically increasing identifier assigned at creation.
    pub id: u64,

    /// Address of the party funding the stream (must call create/top-up/pause/
    /// resume/cancel).
    pub employer: Address,

    /// Address of the beneficiary (may call withdraw).
    pub employee: Address,

    /// SEP-41-compatible token contract address (e.g. USDC Stellar Asset
    /// Contract).
    pub token: Address,

    /// Tokens accrued per wall-clock second of *active* (non-paused) time.
    pub rate_per_second: i128,

    /// Ledger timestamp at which accrual begins (inclusive).
    pub start_time: u64,

    /// Ledger timestamp at which accrual stops (exclusive: `clamp(now, start,
    /// end)`).
    pub end_time: u64,

    /// Total tokens deposited into the stream (via create + top-ups).
    pub deposited: i128,

    /// Cumulative tokens already transferred to the employee.
    pub withdrawn: i128,

    /// Current lifecycle state.
    pub status: StreamStatus,

    /// Ledger timestamp at which the most-recent pause began.
    /// `None` when the stream is not currently paused.
    pub paused_at: Option<u64>,

    /// Sum of all pause durations in seconds.  Subtracted from elapsed time
    /// when computing accrued balance.
    pub total_paused_duration: u64,
}

// ─── Storage keys ─────────────────────────────────────────────────────────────

/// All storage keys used by the contract.
///
/// Using an enum prevents key-space collisions and gives each entry a stable,
/// human-readable identity in the XDR schema.
#[contracttype]
#[derive(Clone)]
pub enum DataKey {
    /// Instance key: monotonically increasing counter for the next stream id.
    NextStreamId,

    /// Instance key: admin address (set once during `initialize`).
    Admin,

    /// Persistent key: the full `Stream` record for the given id.
    Stream(u64),

    /// Persistent key: list of stream ids associated with an employee address.
    EmployeeStreams(Address),

    /// Persistent key: list of stream ids associated with an employer address.
    EmployerStreams(Address),
}
