//! # Payroll Stream — Soroban Smart Contract
//!
//! A production-quality salary-streaming contract for the Stellar network.
//! Employers deposit tokens into a stream that accrues to an employee every
//! second.  The employee can withdraw accrued funds at any time; the employer
//! can pause, resume, or cancel the stream.
//!
//! ## Stream lifecycle
//!
//! ```text
//!  create_stream  ──►  Active
//!                         │
//!                   pause │ ◄── resume
//!                         ▼
//!                       Paused
//!
//!  Any state  ──► cancel  ──►  Cancelled
//!  Active     ──► time >= end_time  ──►  Completed  (set lazily)
//! ```
//!
//! ## Accrual math
//!
//! ```text
//! effective_elapsed = clamp(now, start, end) - start - total_paused_duration
//! accrued           = rate_per_second × effective_elapsed
//! withdrawable      = max(0, min(accrued, deposited) - withdrawn)
//! ```

#![no_std]

mod errors;
mod events;
mod math;
mod storage;
mod types;

#[cfg(test)]
mod test;

pub use errors::Error;
pub use types::{DataKey, Stream, StreamStatus};

use soroban_sdk::{contract, contractimpl, token, Address, Env, Vec};

use events::{
    emit_cancel, emit_create, emit_pause, emit_resume, emit_top_up, emit_withdraw,
};
use math::withdrawable_at;
use storage::{
    get_employee_streams, get_employer_streams, index_employee, index_employer, load_stream,
    next_stream_id, save_stream,
};
use types::DataKey as DK;

// ─── Contract struct ───────────────────────────────────────────────────────────

#[contract]
pub struct PayrollStream;

// ─── Implementation ────────────────────────────────────────────────────────────

#[contractimpl]
impl PayrollStream {
    // ── Admin ────────────────────────────────────────────────────────────────

    /// Initialize the contract, recording `admin` as the upgrade/admin address.
    ///
    /// Must be called exactly once before any other function.  Subsequent calls
    /// return `Error::AlreadyInitialized`.
    pub fn initialize(env: Env, admin: Address) -> Result<(), Error> {
        if env.storage().instance().has(&DK::Admin) {
            return Err(Error::AlreadyInitialized);
        }
        admin.require_auth();
        env.storage().instance().set(&DK::Admin, &admin);
        Ok(())
    }

    // ── Stream creation ───────────────────────────────────────────────────────

    /// Create a new salary stream.
    ///
    /// # Arguments
    ///
    /// * `employer`         – Funder of the stream.  Must sign; will have
    ///   `initial_deposit` tokens transferred from their account.
    /// * `employee`         – Beneficiary.  Must differ from `employer`.
    /// * `token`            – SEP-41-compatible token contract address.
    /// * `rate_per_second`  – Tokens accrued per second of active time (> 0).
    /// * `start_time`       – Unix timestamp (seconds) when accrual begins.
    ///   Must be ≥ the current ledger timestamp.
    /// * `end_time`         – Unix timestamp (seconds) when accrual stops.
    ///   Must be > `start_time`.
    /// * `initial_deposit`  – Tokens deposited immediately.  Must be > 0.
    ///   The employer must have approved this contract (or the token supports
    ///   direct transfer via `transfer`).
    ///
    /// # Returns
    ///
    /// The new stream id.
    pub fn create_stream(
        env: Env,
        employer: Address,
        employee: Address,
        token: Address,
        rate_per_second: i128,
        start_time: u64,
        end_time: u64,
        initial_deposit: i128,
    ) -> Result<u64, Error> {
        // ── Authorization ────────────────────────────────────────────────────
        employer.require_auth();

        // ── Input validation ─────────────────────────────────────────────────
        if rate_per_second <= 0 {
            return Err(Error::InvalidRate);
        }
        if end_time <= start_time {
            return Err(Error::InvalidTimeRange);
        }
        if initial_deposit <= 0 {
            return Err(Error::InvalidAmount);
        }
        if employer == employee {
            return Err(Error::SameEmployerEmployee);
        }
        let now = env.ledger().timestamp();
        if start_time < now {
            return Err(Error::StartTimeInPast);
        }

        // ── Assign id ────────────────────────────────────────────────────────
        let stream_id = next_stream_id(&env);

        // ── Transfer tokens from employer → contract ─────────────────────────
        // We update state BEFORE the transfer to prevent any reentrancy-style
        // issues even though Soroban's single-threaded model makes classic
        // reentrancy impossible.
        let stream = Stream {
            id: stream_id,
            employer: employer.clone(),
            employee: employee.clone(),
            token: token.clone(),
            rate_per_second,
            start_time,
            end_time,
            deposited: initial_deposit,
            withdrawn: 0,
            status: StreamStatus::Active,
            paused_at: None,
            total_paused_duration: 0,
        };
        save_stream(&env, &stream);
        index_employee(&env, &employee, stream_id);
        index_employer(&env, &employer, stream_id);

        // Transfer after state is committed.
        let token_client = token::TokenClient::new(&env, &token);
        token_client.transfer(&employer, &env.current_contract_address(), &initial_deposit);

        // ── Event ────────────────────────────────────────────────────────────
        emit_create(
            &env,
            stream_id,
            &employer,
            &employee,
            &token,
            rate_per_second,
            start_time,
            end_time,
            initial_deposit,
        );

        Ok(stream_id)
    }

    // ── Funding ───────────────────────────────────────────────────────────────

    /// Employer adds more tokens to an existing stream.
    ///
    /// Can be used to fix an underfunded stream before the employee's accrued
    /// balance exceeds the deposit.  The stream may be `Active` or `Paused`;
    /// topping up a `Cancelled` or `Completed` stream is an error.
    pub fn top_up(env: Env, stream_id: u64, amount: i128) -> Result<(), Error> {
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }

        let mut stream = load_stream(&env, stream_id).ok_or(Error::StreamNotFound)?;

        // Reject terminal states.
        if stream.status == StreamStatus::Cancelled {
            return Err(Error::StreamCancelled);
        }
        if stream.status == StreamStatus::Completed {
            return Err(Error::StreamCompleted);
        }

        stream.employer.require_auth();

        // Update deposited amount first (state before transfer).
        stream.deposited = stream
            .deposited
            .checked_add(amount)
            .ok_or(Error::ArithmeticOverflow)?;
        save_stream(&env, &stream);

        let token_client = token::TokenClient::new(&env, &stream.token);
        token_client.transfer(
            &stream.employer,
            &env.current_contract_address(),
            &amount,
        );

        emit_top_up(&env, stream_id, &stream.employer, amount, stream.deposited);

        Ok(())
    }

    // ── Withdrawal ────────────────────────────────────────────────────────────

    /// Employee withdraws up to `amount` tokens from their accrued balance.
    ///
    /// Returns the actual amount transferred (may be less than `amount` if the
    /// deposit is exhausted).
    pub fn withdraw(env: Env, stream_id: u64, amount: i128) -> Result<i128, Error> {
        if amount <= 0 {
            return Err(Error::InvalidAmount);
        }

        let mut stream = load_stream(&env, stream_id).ok_or(Error::StreamNotFound)?;

        if stream.status == StreamStatus::Cancelled {
            return Err(Error::StreamCancelled);
        }

        stream.employee.require_auth();

        let now = env.ledger().timestamp();
        let available = withdrawable_at(&stream, now)?;

        if available <= 0 {
            return Err(Error::InsufficientBalance);
        }

        // Clamp the requested amount to what is actually available.
        let actual = amount.min(available);

        // ── Update state BEFORE the token transfer ────────────────────────────
        stream.withdrawn = stream
            .withdrawn
            .checked_add(actual)
            .ok_or(Error::ArithmeticOverflow)?;

        // Lazily mark the stream as Completed if end_time has passed and the
        // employee has now withdrawn everything that will ever accrue.
        //
        // Total active seconds = wall-clock duration − total_paused_duration.
        // We subtract paused time before computing the max-accrual ceiling so
        // that streams with pauses can still reach Completed status.
        if now >= stream.end_time {
            let wall_duration = (stream.end_time - stream.start_time) as i128;
            let active_duration = wall_duration
                .saturating_sub(stream.total_paused_duration as i128)
                .max(0);
            let max_accrual = stream
                .rate_per_second
                .saturating_mul(active_duration);
            if stream.withdrawn >= stream.deposited.min(max_accrual) {
                stream.status = StreamStatus::Completed;
            }
        }

        save_stream(&env, &stream);

        // Transfer tokens from contract → employee.
        let token_client = token::TokenClient::new(&env, &stream.token);
        token_client.transfer(
            &env.current_contract_address(),
            &stream.employee,
            &actual,
        );

        emit_withdraw(&env, stream_id, &stream.employee, actual, stream.withdrawn);

        Ok(actual)
    }

    /// Withdraw the full accrued balance.  Convenience wrapper around
    /// `withdraw`.
    pub fn withdraw_max(env: Env, stream_id: u64) -> Result<i128, Error> {
        let stream = load_stream(&env, stream_id).ok_or(Error::StreamNotFound)?;

        if stream.status == StreamStatus::Cancelled {
            return Err(Error::StreamCancelled);
        }

        let now = env.ledger().timestamp();
        let available = withdrawable_at(&stream, now)?;

        if available <= 0 {
            return Err(Error::InsufficientBalance);
        }

        // Delegate to `withdraw` with the full available amount.
        Self::withdraw(env, stream_id, available)
    }

    // ── Employer controls ─────────────────────────────────────────────────────

    /// Pause an active stream.
    ///
    /// Accrual stops from the moment of the pause.  The employee's balance is
    /// frozen at the value it held at `paused_at`.
    pub fn pause(env: Env, stream_id: u64) -> Result<(), Error> {
        let mut stream = load_stream(&env, stream_id).ok_or(Error::StreamNotFound)?;

        stream.employer.require_auth();

        if stream.status == StreamStatus::Cancelled {
            return Err(Error::StreamCancelled);
        }
        if stream.status == StreamStatus::Completed {
            return Err(Error::StreamCompleted);
        }
        if stream.status == StreamStatus::Paused {
            return Err(Error::StreamNotActive);
        }

        let now = env.ledger().timestamp();
        stream.status = StreamStatus::Paused;
        stream.paused_at = Some(now);
        save_stream(&env, &stream);

        emit_pause(&env, stream_id, &stream.employer, now);

        Ok(())
    }

    /// Resume a paused stream.
    ///
    /// Adds the duration of the most-recent pause to `total_paused_duration`
    /// so that accrual resumes from where it left off.
    pub fn resume(env: Env, stream_id: u64) -> Result<(), Error> {
        let mut stream = load_stream(&env, stream_id).ok_or(Error::StreamNotFound)?;

        stream.employer.require_auth();

        if stream.status == StreamStatus::Cancelled {
            return Err(Error::StreamCancelled);
        }
        if stream.status == StreamStatus::Completed {
            return Err(Error::StreamCompleted);
        }
        if stream.status != StreamStatus::Paused {
            return Err(Error::StreamNotPaused);
        }

        let now = env.ledger().timestamp();

        // Accumulate the pause duration.
        let paused_at = stream.paused_at.unwrap_or(now);
        let pause_duration = now.saturating_sub(paused_at);
        stream.total_paused_duration = stream
            .total_paused_duration
            .checked_add(pause_duration)
            .ok_or(Error::ArithmeticOverflow)?;

        stream.status = StreamStatus::Active;
        stream.paused_at = None;
        save_stream(&env, &stream);

        emit_resume(
            &env,
            stream_id,
            &stream.employer,
            now,
            stream.total_paused_duration,
        );

        Ok(())
    }

    /// Cancel the stream.
    ///
    /// Pays the employee their accrued-but-not-yet-withdrawn balance, then
    /// refunds the remaining deposit to the employer.  If the stream is
    /// currently paused, `now` is treated as `paused_at` (no additional
    /// accrual since the pause started).
    pub fn cancel(env: Env, stream_id: u64) -> Result<(), Error> {
        let mut stream = load_stream(&env, stream_id).ok_or(Error::StreamNotFound)?;

        stream.employer.require_auth();

        if stream.status == StreamStatus::Cancelled {
            return Err(Error::StreamCancelled);
        }
        if stream.status == StreamStatus::Completed {
            return Err(Error::StreamCompleted);
        }

        // For a paused stream, compute accrual as of `paused_at` (no further
        // accrual should be granted for time the stream was paused).
        let now = if stream.status == StreamStatus::Paused {
            stream.paused_at.unwrap_or_else(|| env.ledger().timestamp())
        } else {
            env.ledger().timestamp()
        };

        let employee_payout = withdrawable_at(&stream, now)?;

        // Remaining deposit after employee is paid out.
        let employer_refund = stream
            .deposited
            .checked_sub(stream.withdrawn)
            .ok_or(Error::ArithmeticOverflow)?
            .checked_sub(employee_payout)
            .ok_or(Error::ArithmeticOverflow)?
            .max(0);

        // ── Update state BEFORE transfers ─────────────────────────────────────
        stream.status = StreamStatus::Cancelled;
        stream.withdrawn = stream
            .withdrawn
            .checked_add(employee_payout)
            .ok_or(Error::ArithmeticOverflow)?;
        save_stream(&env, &stream);

        let token_client = token::TokenClient::new(&env, &stream.token);
        let contract_addr = env.current_contract_address();

        // Pay the employee their accrued share (may be 0 if nothing has
        // accrued yet or the balance has already been withdrawn).
        if employee_payout > 0 {
            token_client.transfer(&contract_addr, &stream.employee, &employee_payout);
        }

        // Refund the employer (may be 0 if deposit was exhausted).
        if employer_refund > 0 {
            token_client.transfer(&contract_addr, &stream.employer, &employer_refund);
        }

        emit_cancel(
            &env,
            stream_id,
            &stream.employer,
            employee_payout,
            employer_refund,
        );

        Ok(())
    }

    // ── View functions ────────────────────────────────────────────────────────

    /// Return the full stream record.
    pub fn get_stream(env: Env, stream_id: u64) -> Result<Stream, Error> {
        load_stream(&env, stream_id).ok_or(Error::StreamNotFound)
    }

    /// Return the amount the employee can withdraw right now.
    ///
    /// Returns 0 for paused streams (no additional accrual since `paused_at`)
    /// and for streams that haven't started yet.
    pub fn withdrawable_balance(env: Env, stream_id: u64) -> Result<i128, Error> {
        let stream = load_stream(&env, stream_id).ok_or(Error::StreamNotFound)?;

        if stream.status == StreamStatus::Cancelled {
            return Ok(0);
        }

        // For paused streams, report balance as of `paused_at`.
        let now = if stream.status == StreamStatus::Paused {
            stream.paused_at.unwrap_or_else(|| env.ledger().timestamp())
        } else {
            env.ledger().timestamp()
        };

        withdrawable_at(&stream, now)
    }

    /// Return a page of stream ids for which `employee` is the beneficiary.
    ///
    /// `page` is 0-indexed, `page_size` is the maximum number of ids returned.
    pub fn streams_by_employee(
        env: Env,
        employee: Address,
        page: u32,
        page_size: u32,
    ) -> Vec<u64> {
        get_employee_streams(&env, &employee, page, page_size)
    }

    /// Return a page of stream ids that `employer` has created.
    pub fn streams_by_employer(
        env: Env,
        employer: Address,
        page: u32,
        page_size: u32,
    ) -> Vec<u64> {
        get_employer_streams(&env, &employer, page, page_size)
    }
}
