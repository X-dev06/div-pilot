///! Contract event definitions.
///!
///! Each event is a struct annotated with `#[contractevent]`.  The macro
///! generates an `IntoVal` implementation and includes the event in the
///! contract spec so that SDKs can produce strongly-typed bindings.
///!
///! The first topic is always the fixed event-name symbol (auto-derived from
///! the struct name in lower_snake_case by the macro).  Additional `#[topic]`
///! fields appear next.  All other fields land in the event data payload.
///!
///! Publish a stream creation:
///! ```ignore
///! StreamCreated { stream_id, employer, employee, … }.publish(&env);
///! ```
use soroban_sdk::{contractevent, Address, Env};

// ─── Event structs ─────────────────────────────────────────────────────────────

/// Emitted when a new payroll stream is created.
#[contractevent(topics = ["payroll", "create"])]
#[derive(Clone, Debug)]
pub struct StreamCreated {
    /// Globally unique stream identifier.
    #[topic]
    pub stream_id: u64,
    pub employer: Address,
    pub employee: Address,
    pub token: Address,
    pub rate_per_second: i128,
    pub start_time: u64,
    pub end_time: u64,
    pub deposited: i128,
}

/// Emitted when the employer adds funds to an existing stream.
#[contractevent(topics = ["payroll", "topup"])]
#[derive(Clone, Debug)]
pub struct StreamToppedUp {
    #[topic]
    pub stream_id: u64,
    pub employer: Address,
    /// Amount added in this call.
    pub amount: i128,
    /// Total deposited after this top-up.
    pub deposited: i128,
}

/// Emitted when the employee withdraws accrued tokens.
#[contractevent(topics = ["payroll", "withdraw"])]
#[derive(Clone, Debug)]
pub struct StreamWithdrawn {
    #[topic]
    pub stream_id: u64,
    pub employee: Address,
    /// Amount transferred in this call.
    pub amount: i128,
    /// Cumulative withdrawn after this call.
    pub withdrawn: i128,
}

/// Emitted when the employer pauses the stream.
#[contractevent(topics = ["payroll", "pause"])]
#[derive(Clone, Debug)]
pub struct StreamPaused {
    #[topic]
    pub stream_id: u64,
    pub employer: Address,
    pub paused_at: u64,
}

/// Emitted when the employer resumes a paused stream.
#[contractevent(topics = ["payroll", "resume"])]
#[derive(Clone, Debug)]
pub struct StreamResumed {
    #[topic]
    pub stream_id: u64,
    pub employer: Address,
    pub resumed_at: u64,
    /// Cumulative paused seconds after this resume.
    pub total_paused_duration: u64,
}

/// Emitted when the employer cancels the stream.
#[contractevent(topics = ["payroll", "cancel"])]
#[derive(Clone, Debug)]
pub struct StreamCancelled {
    #[topic]
    pub stream_id: u64,
    pub employer: Address,
    pub employee_payout: i128,
    pub employer_refund: i128,
}

// ─── Publish helpers ───────────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
pub fn emit_create(
    env: &Env,
    stream_id: u64,
    employer: &Address,
    employee: &Address,
    token: &Address,
    rate_per_second: i128,
    start_time: u64,
    end_time: u64,
    deposited: i128,
) {
    StreamCreated {
        stream_id,
        employer: employer.clone(),
        employee: employee.clone(),
        token: token.clone(),
        rate_per_second,
        start_time,
        end_time,
        deposited,
    }
    .publish(env);
}

pub fn emit_top_up(env: &Env, stream_id: u64, employer: &Address, amount: i128, deposited: i128) {
    StreamToppedUp {
        stream_id,
        employer: employer.clone(),
        amount,
        deposited,
    }
    .publish(env);
}

pub fn emit_withdraw(
    env: &Env,
    stream_id: u64,
    employee: &Address,
    amount: i128,
    withdrawn: i128,
) {
    StreamWithdrawn {
        stream_id,
        employee: employee.clone(),
        amount,
        withdrawn,
    }
    .publish(env);
}

pub fn emit_pause(env: &Env, stream_id: u64, employer: &Address, paused_at: u64) {
    StreamPaused {
        stream_id,
        employer: employer.clone(),
        paused_at,
    }
    .publish(env);
}

pub fn emit_resume(
    env: &Env,
    stream_id: u64,
    employer: &Address,
    resumed_at: u64,
    total_paused_duration: u64,
) {
    StreamResumed {
        stream_id,
        employer: employer.clone(),
        resumed_at,
        total_paused_duration,
    }
    .publish(env);
}

pub fn emit_cancel(
    env: &Env,
    stream_id: u64,
    employer: &Address,
    employee_payout: i128,
    employer_refund: i128,
) {
    StreamCancelled {
        stream_id,
        employer: employer.clone(),
        employee_payout,
        employer_refund,
    }
    .publish(env);
}
