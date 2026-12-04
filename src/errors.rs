use soroban_sdk::contracterror;

/// All contract-level errors returned as `Err(Error::*)`.
///
/// Values are stable – do not renumber them, as on-chain event consumers may
/// depend on the numeric codes.
#[contracterror]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Error {
    // ── input validation ───────────────────────────────────────────────────
    /// `rate_per_second` must be strictly positive.
    InvalidRate = 1,
    /// `end_time` must be strictly after `start_time`.
    InvalidTimeRange = 2,
    /// `amount` argument is zero or negative.
    InvalidAmount = 3,
    /// `employer` and `employee` must be different addresses.
    SameEmployerEmployee = 4,
    /// `start_time` is in the past relative to the current ledger timestamp.
    StartTimeInPast = 5,
    /// The requested withdrawal exceeds the accrued, funded balance.
    InsufficientBalance = 6,

    // ── state machine ──────────────────────────────────────────────────────
    /// Stream does not exist in storage.
    StreamNotFound = 7,
    /// Operation requires the stream to be `Active`, but it is not.
    StreamNotActive = 8,
    /// Operation requires the stream to be `Paused`, but it is not.
    StreamNotPaused = 9,
    /// Stream has already been cancelled.
    StreamCancelled = 10,
    /// Stream has already completed (end_time reached and fully withdrawn).
    StreamCompleted = 11,

    // ── arithmetic ─────────────────────────────────────────────────────────
    /// A checked arithmetic operation overflowed.
    ArithmeticOverflow = 12,

    // ── authorization ──────────────────────────────────────────────────────
    /// Contract has not been initialized yet.
    NotInitialized = 13,
    /// Already initialized.
    AlreadyInitialized = 14,
}
