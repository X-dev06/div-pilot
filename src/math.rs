///! Accrual math for payroll streams.
///!
///! ## Formula
///!
///! ```text
///! effective_elapsed = clamp(now, start, end) - start - total_paused_duration
///! accrued           = rate_per_second × effective_elapsed
///! withdrawable      = max(0, min(accrued, deposited) - withdrawn)
///! ```
///!
///! ## Pause accounting
///!
///! Each pause records `paused_at = now`.  On resume, the closed interval
///! `[paused_at, now]` is added to `total_paused_duration`.  `withdrawable_at`
///! can be called with `now = paused_at` to get the balance at the moment of
///! pause (the balance frozen while paused).
///!
///! ## Underfunding
///!
///! If `deposited < accrued`, the employee can only withdraw what has been
///! deposited.  The stream remains `Active`; the employer can call `top_up` at
///! any time.  We never panic – we simply clamp and return.
use crate::errors::Error;
use crate::types::Stream;

/// Compute the withdrawable balance for a stream at timestamp `now`.
///
/// Returns `Ok(amount)` where `amount ≥ 0`, or `Error::ArithmeticOverflow` if
/// a checked arithmetic operation fails (requires unrealistically large values,
/// but we guard it unconditionally).
pub fn withdrawable_at(stream: &Stream, now: u64) -> Result<i128, Error> {
    // If the stream is already past its end, clamp `now` to `end_time`.
    let effective_now = now.min(stream.end_time);

    // Before the stream starts there is nothing to withdraw.
    if effective_now <= stream.start_time {
        return Ok(0);
    }

    // Raw elapsed seconds (always ≥ 0 because effective_now > start_time).
    let raw_elapsed: u64 = effective_now - stream.start_time;

    // Subtract paused time, clamping at 0 to avoid underflow.
    // (total_paused_duration could theoretically equal raw_elapsed if the
    // stream was paused for its entire duration.)
    let active_elapsed: u64 = raw_elapsed.saturating_sub(stream.total_paused_duration);

    // Convert to i128 for multiplication with rate.
    let active_elapsed_i128 = active_elapsed as i128;

    // Tokens accrued so far (may exceed `deposited` if underfunded).
    let accrued = stream
        .rate_per_second
        .checked_mul(active_elapsed_i128)
        .ok_or(Error::ArithmeticOverflow)?;

    // Cap at what has actually been deposited.
    let claimable = accrued.min(stream.deposited);

    // Subtract already-withdrawn amount; floor at 0.
    let withdrawable = claimable
        .checked_sub(stream.withdrawn)
        .ok_or(Error::ArithmeticOverflow)?
        .max(0);

    Ok(withdrawable)
}
