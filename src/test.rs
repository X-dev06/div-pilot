//! Integration tests for the PayrollStream contract.
//!
//! Each test covers a distinct scenario.  All use the Soroban test environment
//! (`soroban_sdk::Env::default()`) and a Stellar Asset Contract registered via
//! `env.register_stellar_asset_contract_v2`.
//!
//! ## Generated client conventions (soroban-sdk v30)
//!
//! For a contract function `fn foo() -> Result<T, Error>`:
//!
//! | Call style          | Returns                                              | Panics on error? |
//! |---------------------|------------------------------------------------------|-----------------|
//! | `client.foo()`      | `T`                                                  | Yes             |
//! | `client.try_foo()`  | `Result<Result<T, ConvErr>, Result<Error, InvokeErr>>`| No              |
//!
//! Happy-path tests call `client.foo()` directly.
//! Error-path tests call `client.try_foo()` and match `Ok(Err(e))`.

#![cfg(test)]

extern crate std;

use soroban_sdk::{
    testutils::{Address as _, Ledger, MockAuth, MockAuthInvoke},
    token::{StellarAssetClient, TokenClient},
    Address, Env, IntoVal,
};

use crate::{Error, PayrollStream, PayrollStreamClient, StreamStatus};

// ─── Test helpers ──────────────────────────────────────────────────────────────

/// Convenience wrapper around the test environment and a deployed payroll
/// contract instance.
struct TestEnv {
    env: Env,
    contract: Address,
    token_id: Address,
    employer: Address,
    employee: Address,
}

impl TestEnv {
    /// Create a fresh environment with a SAC token, the payroll contract, and
    /// two distinct address accounts.
    fn new() -> Self {
        let env = Env::default();
        env.mock_all_auths();

        // Set the initial ledger timestamp to something non-zero so that
        // "start_time >= now" validations make sense.
        env.ledger().with_mut(|l| {
            l.timestamp = 1_000_000;
            l.sequence_number = 1_000;
        });

        let employer = Address::generate(&env);
        let employee = Address::generate(&env);

        // Register a Stellar Asset Contract.  The admin is the issuer address.
        let sac_admin = Address::generate(&env);
        let sac = env.register_stellar_asset_contract_v2(sac_admin.clone());
        let token_id = sac.address();

        // Mint a large supply so the employer can fund streams.
        let sac_client = StellarAssetClient::new(&env, &token_id);
        sac_client.mint(&employer, &1_000_000_000i128);

        // Register the payroll contract and initialize it.
        let contract = env.register(PayrollStream, ());
        let client = PayrollStreamClient::new(&env, &contract);
        let admin = Address::generate(&env);
        client.initialize(&admin);

        Self {
            env,
            contract,
            token_id,
            employer,
            employee,
        }
    }

    fn client(&self) -> PayrollStreamClient<'_> {
        PayrollStreamClient::new(&self.env, &self.contract)
    }

    fn token(&self) -> TokenClient<'_> {
        TokenClient::new(&self.env, &self.token_id)
    }

    fn now(&self) -> u64 {
        self.env.ledger().timestamp()
    }

    /// Advance the ledger by `secs` seconds.
    fn advance(&self, secs: u64) {
        let ts = self.env.ledger().timestamp() + secs;
        // Approximate: 1 ledger ≈ 5 seconds.
        let seq = self.env.ledger().get().sequence_number + (secs / 5) as u32 + 1;
        self.env.ledger().with_mut(|l| {
            l.timestamp = ts;
            l.sequence_number = seq;
        });
    }

    /// Create a stream starting `start_offset` seconds from now, running for
    /// `duration` seconds at `rate` tokens/second.
    fn create_stream(&self, rate: i128, start_offset: u64, duration: u64, deposit: i128) -> u64 {
        let now = self.now();
        self.client().create_stream(
            &self.employer,
            &self.employee,
            &self.token_id,
            &rate,
            &(now + start_offset),
            &(now + start_offset + duration),
            &deposit,
        )
    }
}

// ─── Helper: extract the Error value from a try_ call ─────────────────────────
//
// try_foo() returns Result<Result<T, ConvErr>, Result<Error, InvokeError>>.
// A contract-level error comes back as Ok(Err(Ok(e))).
fn expect_contract_error<T>(
    result: Result<Result<T, impl core::fmt::Debug>, Result<Error, soroban_sdk::InvokeError>>,
    expected: Error,
) {
    match result {
        Ok(Err(_conv)) => panic!("unexpected conversion error"),
        Err(Ok(e)) => assert_eq!(e, expected),
        Err(Err(ie)) => panic!("unexpected invoke error: {:?}", ie),
        Ok(Ok(_)) => panic!("expected error {:?} but got Ok", expected),
    }
}

// ─── 1. Happy path: create → advance → withdraw ────────────────────────────────

#[test]
fn test_happy_path_withdraw() {
    let t = TestEnv::new();
    let client = t.client();

    // 10 tokens/sec, starts immediately (offset = 0), runs for 100 s, funded
    // for 1 000 tokens (exactly what will accrue over the full duration).
    let stream_id = t.create_stream(10, 0, 100, 1_000);

    // Advance 30 seconds.
    t.advance(30);

    let available = client.withdrawable_balance(&stream_id);
    // 30 s × 10 tokens = 300 tokens
    assert_eq!(available, 300);

    let withdrawn = client.withdraw(&stream_id, &300);
    assert_eq!(withdrawn, 300);

    // Verify on-chain state.
    let stream = client.get_stream(&stream_id);
    assert_eq!(stream.withdrawn, 300);
    assert_eq!(stream.status, StreamStatus::Active);

    // Balance is now 0 immediately after withdrawal.
    let avail_after = client.withdrawable_balance(&stream_id);
    assert_eq!(avail_after, 0);

    // Employer balance decreased by the deposit amount.
    let employer_balance = t.token().balance(&t.employer);
    assert_eq!(employer_balance, 1_000_000_000i128 - 1_000i128);

    // Employee balance increased by withdrawal.
    let employee_balance = t.token().balance(&t.employee);
    assert_eq!(employee_balance, 300);
}

// ─── 2. Partial withdrawals across multiple calls ──────────────────────────────

#[test]
fn test_partial_withdrawals() {
    let t = TestEnv::new();
    let client = t.client();

    let stream_id = t.create_stream(5, 0, 200, 1_000);

    // t=10: 10 × 5 = 50 accrued
    t.advance(10);
    let w1 = client.withdraw(&stream_id, &50);
    assert_eq!(w1, 50);

    // t=20: another 10 × 5 = 50 accrued
    t.advance(10);
    let available = client.withdrawable_balance(&stream_id);
    assert_eq!(available, 50);
    let w2 = client.withdraw(&stream_id, &50);
    assert_eq!(w2, 50);

    // t=40: another 20 × 5 = 100 accrued
    t.advance(20);
    let w3 = client.withdraw_max(&stream_id);
    assert_eq!(w3, 100);

    let stream = client.get_stream(&stream_id);
    assert_eq!(stream.withdrawn, 200);

    let employee_balance = t.token().balance(&t.employee);
    assert_eq!(employee_balance, 200);
}

// ─── 3. Pause and resume with correct accrual exclusion ───────────────────────

#[test]
fn test_pause_resume_accrual() {
    let t = TestEnv::new();
    let client = t.client();

    // 10 tokens/sec for 200 seconds, 2 000 deposited.
    let stream_id = t.create_stream(10, 0, 200, 2_000);

    // Accrue for 20 s, then pause.
    t.advance(20);
    client.pause(&stream_id);

    let stream = client.get_stream(&stream_id);
    assert_eq!(stream.status, StreamStatus::Paused);

    // The withdrawable balance should be 200 and frozen.
    let bal_at_pause = client.withdrawable_balance(&stream_id);
    assert_eq!(bal_at_pause, 200);

    // Advance 30 more seconds while paused – balance must NOT grow.
    t.advance(30);
    let bal_still_paused = client.withdrawable_balance(&stream_id);
    assert_eq!(bal_still_paused, 200);

    // Resume; the 30-second pause is added to total_paused_duration.
    client.resume(&stream_id);
    let stream = client.get_stream(&stream_id);
    assert_eq!(stream.status, StreamStatus::Active);
    assert_eq!(stream.total_paused_duration, 30);

    // Advance another 10 s.  Should accrue 100 more (10 more active seconds).
    t.advance(10);
    let bal_after = client.withdrawable_balance(&stream_id);
    // 20 s before pause + 10 s after resume = 30 active s × 10 = 300
    assert_eq!(bal_after, 300);

    // Withdraw all.
    let w = client.withdraw_max(&stream_id);
    assert_eq!(w, 300);

    let employee_balance = t.token().balance(&t.employee);
    assert_eq!(employee_balance, 300);
}

// ─── 4. Cancel mid-stream with correct split ──────────────────────────────────

#[test]
fn test_cancel_mid_stream() {
    let t = TestEnv::new();
    let client = t.client();

    // 10 tokens/sec, 100 s duration, 1 000 deposited.
    let stream_id = t.create_stream(10, 0, 100, 1_000);

    let employer_initial = t.token().balance(&t.employer);

    // Accrue for 40 s, then cancel.
    t.advance(40);
    client.cancel(&stream_id);

    // Employee should have received 400; employer refunded 600.
    let employee_balance = t.token().balance(&t.employee);
    assert_eq!(employee_balance, 400);

    let employer_final = t.token().balance(&t.employer);
    assert_eq!(employer_final, employer_initial + 600);

    let stream = client.get_stream(&stream_id);
    assert_eq!(stream.status, StreamStatus::Cancelled);
    assert_eq!(stream.withdrawn, 400);
}

// ─── 4b. Cancel a paused stream ───────────────────────────────────────────────

#[test]
fn test_cancel_while_paused() {
    let t = TestEnv::new();
    let client = t.client();

    let stream_id = t.create_stream(10, 0, 200, 2_000);

    // 20 s of accrual, then pause.
    t.advance(20);
    client.pause(&stream_id);

    // 60 more seconds elapse while paused.
    t.advance(60);

    // Cancel while paused.  Employee should get exactly 200 (not more).
    client.cancel(&stream_id);

    let employee_balance = t.token().balance(&t.employee);
    // Only 20 active seconds × 10 = 200
    assert_eq!(employee_balance, 200);

    let employer_balance = t.token().balance(&t.employer);
    // 2000 deposited – 200 employee payout = 1800 refunded.
    // Employer started with 1_000_000_000 and deposited 2000.
    assert_eq!(
        employer_balance,
        1_000_000_000i128 - 2_000i128 + 1_800i128
    );
}

// ─── 5. Underfunded stream and top-up ─────────────────────────────────────────

#[test]
fn test_underfunded_stream() {
    let t = TestEnv::new();
    let client = t.client();

    // 10 tokens/sec, 100 s duration.  But only 300 deposited (covers 30 s).
    let stream_id = t.create_stream(10, 0, 100, 300);

    // Advance to 50 s – 500 accrued but only 300 deposited.
    t.advance(50);

    let available = client.withdrawable_balance(&stream_id);
    // Should be capped at 300 (the deposit).
    assert_eq!(available, 300);

    // Withdraw the capped amount – this should succeed.
    let w = client.withdraw_max(&stream_id);
    assert_eq!(w, 300);

    // Stream still active but balance is 0.
    let stream = client.get_stream(&stream_id);
    assert_eq!(stream.status, StreamStatus::Active);
    let avail_after = client.withdrawable_balance(&stream_id);
    assert_eq!(avail_after, 0);

    // Employer tops up with 500 more.
    client.top_up(&stream_id, &500);

    let stream = client.get_stream(&stream_id);
    assert_eq!(stream.deposited, 800);

    // Now advance another 30 s (t=80 total).
    // 80 total active s × 10 = 800 accrued; 300 previously withdrawn;
    // deposited is now 800; so withdrawable = min(800, 800) - 300 = 500.
    t.advance(30);
    let avail_topped_up = client.withdrawable_balance(&stream_id);
    assert_eq!(avail_topped_up, 500);

    let w2 = client.withdraw_max(&stream_id);
    assert_eq!(w2, 500);

    let employee_balance = t.token().balance(&t.employee);
    assert_eq!(employee_balance, 800);
}

// ─── 6. Unauthorized callers ──────────────────────────────────────────────────

#[test]
fn test_unauthorized_pause() {
    let env = Env::default();
    env.ledger().with_mut(|l| {
        l.timestamp = 1_000_000;
        l.sequence_number = 1_000;
    });

    let employer = Address::generate(&env);
    let employee = Address::generate(&env);
    let rando = Address::generate(&env);

    let sac_admin = Address::generate(&env);
    let sac = env.register_stellar_asset_contract_v2(sac_admin.clone());
    let token_id = sac.address();

    // Mock all auths for setup only.
    env.mock_all_auths();

    let sac_client = StellarAssetClient::new(&env, &token_id);
    sac_client.mint(&employer, &1_000_000_000i128);

    let contract = env.register(PayrollStream, ());
    let client = PayrollStreamClient::new(&env, &contract);
    let admin = Address::generate(&env);
    client.initialize(&admin);

    let now = env.ledger().timestamp();
    let stream_id = client.create_stream(
        &employer,
        &employee,
        &token_id,
        &10i128,
        &now,
        &(now + 100),
        &1_000i128,
    );

    // Now restrict auths – only rando is authorized, not employer.
    env.mock_auths(&[MockAuth {
        address: &rando,
        invoke: &MockAuthInvoke {
            contract: &contract,
            fn_name: "pause",
            args: (stream_id,).into_val(&env),
            sub_invokes: &[],
        },
    }]);

    // The contract calls employer.require_auth(), which rando cannot satisfy.
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        client.pause(&stream_id)
    }));
    assert!(result.is_err(), "expected auth failure panic");
}

#[test]
fn test_unauthorized_withdraw() {
    let env = Env::default();
    env.ledger().with_mut(|l| {
        l.timestamp = 1_000_000;
        l.sequence_number = 1_000;
    });

    let employer = Address::generate(&env);
    let employee = Address::generate(&env);
    let rando = Address::generate(&env);

    let sac_admin = Address::generate(&env);
    let sac = env.register_stellar_asset_contract_v2(sac_admin.clone());
    let token_id = sac.address();

    env.mock_all_auths();

    let sac_client = StellarAssetClient::new(&env, &token_id);
    sac_client.mint(&employer, &1_000_000_000i128);

    let contract = env.register(PayrollStream, ());
    let client = PayrollStreamClient::new(&env, &contract);
    let admin = Address::generate(&env);
    client.initialize(&admin);

    let now = env.ledger().timestamp();
    let stream_id = client.create_stream(
        &employer,
        &employee,
        &token_id,
        &10i128,
        &now,
        &(now + 100),
        &1_000i128,
    );

    env.ledger().with_mut(|l| l.timestamp += 50);

    // Rando attempts to withdraw.
    env.mock_auths(&[MockAuth {
        address: &rando,
        invoke: &MockAuthInvoke {
            contract: &contract,
            fn_name: "withdraw",
            args: (stream_id, 100i128).into_val(&env),
            sub_invokes: &[],
        },
    }]);

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        client.withdraw(&stream_id, &100i128)
    }));
    assert!(result.is_err(), "expected auth failure panic");
}

// ─── 7. Invalid input errors ──────────────────────────────────────────────────

#[test]
fn test_invalid_inputs() {
    let t = TestEnv::new();
    let client = t.client();
    let now = t.now();

    // rate = 0
    let r = client.try_create_stream(
        &t.employer, &t.employee, &t.token_id,
        &0i128, &now, &(now + 100), &1_000i128,
    );
    expect_contract_error(r, Error::InvalidRate);

    // negative rate
    let r = client.try_create_stream(
        &t.employer, &t.employee, &t.token_id,
        &-1i128, &now, &(now + 100), &1_000i128,
    );
    expect_contract_error(r, Error::InvalidRate);

    // end_time == start_time
    let r = client.try_create_stream(
        &t.employer, &t.employee, &t.token_id,
        &10i128, &now, &now, &1_000i128,
    );
    expect_contract_error(r, Error::InvalidTimeRange);

    // end_time < start_time
    let r = client.try_create_stream(
        &t.employer, &t.employee, &t.token_id,
        &10i128, &(now + 100), &now, &1_000i128,
    );
    expect_contract_error(r, Error::InvalidTimeRange);

    // amount = 0
    let r = client.try_create_stream(
        &t.employer, &t.employee, &t.token_id,
        &10i128, &now, &(now + 100), &0i128,
    );
    expect_contract_error(r, Error::InvalidAmount);

    // employer == employee
    let r = client.try_create_stream(
        &t.employer, &t.employer, &t.token_id,
        &10i128, &now, &(now + 100), &1_000i128,
    );
    expect_contract_error(r, Error::SameEmployerEmployee);

    // start_time in the past
    let r = client.try_create_stream(
        &t.employer, &t.employee, &t.token_id,
        &10i128, &(now - 10), &(now + 100), &1_000i128,
    );
    expect_contract_error(r, Error::StartTimeInPast);
}

#[test]
fn test_withdraw_zero_amount() {
    let t = TestEnv::new();
    let client = t.client();
    let stream_id = t.create_stream(10, 0, 100, 1_000);
    t.advance(10);
    let r = client.try_withdraw(&stream_id, &0i128);
    expect_contract_error(r, Error::InvalidAmount);
}

#[test]
fn test_withdraw_before_start() {
    let t = TestEnv::new();
    let client = t.client();

    // Stream starts 50 s in the future.
    let stream_id = t.create_stream(10, 50, 100, 1_000);

    // Advance only 20 s (still before start).
    t.advance(20);
    let r = client.try_withdraw(&stream_id, &1i128);
    expect_contract_error(r, Error::InsufficientBalance);
}

// ─── 8. Withdrawal after end_time is capped ───────────────────────────────────

#[test]
fn test_withdrawal_capped_at_end_time() {
    let t = TestEnv::new();
    let client = t.client();

    // 10 tokens/sec, 50 s stream, 500 deposited (exact).
    let stream_id = t.create_stream(10, 0, 50, 500);

    // Advance 200 s past the end of the stream.
    t.advance(200);

    let available = client.withdrawable_balance(&stream_id);
    // Should be capped at 500 (50 s × 10), not 2 000 (200 s × 10).
    assert_eq!(available, 500);

    let w = client.withdraw_max(&stream_id);
    assert_eq!(w, 500);

    let stream = client.get_stream(&stream_id);
    assert_eq!(stream.withdrawn, 500);
    // Stream should be Completed after withdrawing everything.
    assert_eq!(stream.status, StreamStatus::Completed);
}

// ─── 9. Stream not found ──────────────────────────────────────────────────────

#[test]
fn test_stream_not_found() {
    let t = TestEnv::new();
    let client = t.client();
    let r = client.try_get_stream(&999u64);
    expect_contract_error(r, Error::StreamNotFound);
}

// ─── 10. Double-pause / double-resume errors ──────────────────────────────────

#[test]
fn test_double_pause() {
    let t = TestEnv::new();
    let client = t.client();
    let stream_id = t.create_stream(10, 0, 100, 1_000);
    t.advance(10);
    client.pause(&stream_id);
    let r = client.try_pause(&stream_id);
    expect_contract_error(r, Error::StreamNotActive);
}

#[test]
fn test_double_resume() {
    let t = TestEnv::new();
    let client = t.client();
    let stream_id = t.create_stream(10, 0, 100, 1_000);
    t.advance(10);
    // Stream is Active; resuming an active stream should fail.
    let r = client.try_resume(&stream_id);
    expect_contract_error(r, Error::StreamNotPaused);
}

// ─── 11. Operations on cancelled streams ─────────────────────────────────────

#[test]
fn test_operations_on_cancelled_stream() {
    let t = TestEnv::new();
    let client = t.client();
    let stream_id = t.create_stream(10, 0, 100, 1_000);
    t.advance(20);
    client.cancel(&stream_id);

    expect_contract_error(client.try_top_up(&stream_id, &100i128), Error::StreamCancelled);
    expect_contract_error(client.try_pause(&stream_id), Error::StreamCancelled);
    expect_contract_error(client.try_resume(&stream_id), Error::StreamCancelled);
    expect_contract_error(client.try_cancel(&stream_id), Error::StreamCancelled);
    expect_contract_error(client.try_withdraw(&stream_id, &1i128), Error::StreamCancelled);
}

// ─── 12. Paginated index queries ──────────────────────────────────────────────

#[test]
fn test_index_pagination() {
    let t = TestEnv::new();
    let client = t.client();

    // Create 5 streams.
    for _ in 0..5 {
        t.create_stream(1, 0, 1_000, 100);
    }

    let page0 = client.streams_by_employee(&t.employee, &0u32, &3u32);
    assert_eq!(page0.len(), 3);

    let page1 = client.streams_by_employee(&t.employee, &1u32, &3u32);
    assert_eq!(page1.len(), 2);

    let all_employer = client.streams_by_employer(&t.employer, &0u32, &10u32);
    assert_eq!(all_employer.len(), 5);
}

// ─── 13. Already initialized ─────────────────────────────────────────────────

#[test]
fn test_already_initialized() {
    let t = TestEnv::new();
    let admin2 = Address::generate(&t.env);
    let r = t.client().try_initialize(&admin2);
    expect_contract_error(r, Error::AlreadyInitialized);
}

// ─── 14. Multiple pauses accumulate correctly ─────────────────────────────────

#[test]
fn test_multiple_pauses() {
    let t = TestEnv::new();
    let client = t.client();

    // 10 tokens/sec, 500 s, 5 000 deposited.
    let stream_id = t.create_stream(10, 0, 500, 5_000);

    // Active 10 s, then pause 20 s, resume, active 10 s, pause 30 s, resume.
    t.advance(10); // active elapsed = 10
    client.pause(&stream_id);
    t.advance(20); // 20 s paused
    client.resume(&stream_id);
    t.advance(10); // active elapsed = 20
    client.pause(&stream_id);
    t.advance(30); // 30 s paused
    client.resume(&stream_id);
    t.advance(10); // active elapsed = 30

    let stream = client.get_stream(&stream_id);
    assert_eq!(stream.total_paused_duration, 50);

    // 30 active s × 10 tokens = 300
    let available = client.withdrawable_balance(&stream_id);
    assert_eq!(available, 300);
}

// ─── 15. Top-up increases deposit, not withdrawn ─────────────────────────────

#[test]
fn test_top_up_state() {
    let t = TestEnv::new();
    let client = t.client();

    let stream_id = t.create_stream(10, 0, 100, 500);

    client.top_up(&stream_id, &500);

    let stream = client.get_stream(&stream_id);
    assert_eq!(stream.deposited, 1_000);
    assert_eq!(stream.withdrawn, 0);
}

// ─── 16. Withdraw larger than available returns actual ────────────────────────

#[test]
fn test_withdraw_clamps_to_available() {
    let t = TestEnv::new();
    let client = t.client();

    let stream_id = t.create_stream(10, 0, 100, 1_000);
    t.advance(5); // 50 accrued

    // Ask for 1 000 but only 50 is available.
    let actual = client.withdraw(&stream_id, &1_000i128);
    assert_eq!(actual, 50);
}

// ─── 17. Withdraw exactly the accrued amount works fine ───────────────────────

#[test]
fn test_withdraw_exact() {
    let t = TestEnv::new();
    let client = t.client();

    let stream_id = t.create_stream(10, 0, 100, 1_000);
    t.advance(10); // 100 accrued

    let actual = client.withdraw(&stream_id, &100i128);
    assert_eq!(actual, 100);

    // Nothing left immediately after.
    let r = client.try_withdraw(&stream_id, &1i128);
    expect_contract_error(r, Error::InsufficientBalance);
}

// ─── 18. Stream with future start time accrues correctly ─────────────────────

#[test]
fn test_future_start_time() {
    let t = TestEnv::new();
    let client = t.client();

    // Stream starts 50 s in the future.
    let stream_id = t.create_stream(10, 50, 100, 1_000);

    // Advance 70 s total.  Active elapsed = 70 - 50 = 20 s.
    t.advance(70);
    let available = client.withdrawable_balance(&stream_id);
    assert_eq!(available, 200);
}

// ─── 19. Completed stream returns 0 for withdrawable_balance ─────────────────

#[test]
fn test_completed_withdrawable_is_zero() {
    let t = TestEnv::new();
    let client = t.client();

    let stream_id = t.create_stream(10, 0, 50, 500);
    t.advance(200);

    // First max withdrawal completes the stream.
    client.withdraw_max(&stream_id);

    // After completion, withdrawable_balance should be 0.
    let avail = client.withdrawable_balance(&stream_id);
    assert_eq!(avail, 0);
}

// ─── 20. Cancel before start refunds everything to employer ──────────────────

#[test]
fn test_cancel_before_start() {
    let t = TestEnv::new();
    let client = t.client();

    let employer_initial = t.token().balance(&t.employer);

    // Stream starts 50 s in the future; cancel at t=0.
    let stream_id = t.create_stream(10, 50, 100, 1_000);

    client.cancel(&stream_id);

    // Employee gets nothing.
    assert_eq!(t.token().balance(&t.employee), 0);
    // Employer gets full refund.
    assert_eq!(t.token().balance(&t.employer), employer_initial);
}

// ─── 21. Withdraw after partial cancel payout ─────────────────────────────────

#[test]
fn test_cancel_with_prior_withdrawal() {
    let t = TestEnv::new();
    let client = t.client();

    // 10 tokens/sec, 100 s, 1 000 deposited.
    let stream_id = t.create_stream(10, 0, 100, 1_000);

    // Employee withdraws 200 at t=20.
    t.advance(20);
    let w = client.withdraw(&stream_id, &200);
    assert_eq!(w, 200);

    // Employer cancels at t=50.
    t.advance(30); // now t=50 from stream start
    client.cancel(&stream_id);

    // At cancel: 50 active s × 10 = 500 accrued; 200 already withdrawn;
    // employee should receive 300 more; employer refunds 500.
    let employee_balance = t.token().balance(&t.employee);
    assert_eq!(employee_balance, 500); // 200 + 300

    let employer_balance = t.token().balance(&t.employer);
    // Started with 1_000_000_000 - 1_000 (deposit) = 999_000_000; now +500 refund.
    assert_eq!(employer_balance, 1_000_000_000i128 - 1_000i128 + 500i128);
}

// ─── 22. streams_by_employee for unknown address returns empty ────────────────

#[test]
fn test_index_empty_for_unknown_address() {
    let t = TestEnv::new();
    let client = t.client();
    let stranger = Address::generate(&t.env);
    let result = client.streams_by_employee(&stranger, &0u32, &10u32);
    assert_eq!(result.len(), 0);
}

// ─── 23. Completed transition after pause ─────────────────────────────────────
//
// Regression test for the completion check: a stream that had a pause should
// still reach Completed status after end_time, not get stuck in Active.

#[test]
fn test_completed_after_pause() {
    let t = TestEnv::new();
    let client = t.client();

    // 10 tokens/sec, 100 s duration, 2 000 deposited (over-funded).
    let stream_id = t.create_stream(10, 0, 100, 2_000);

    // Active 40 s, then pause 10 s, resume, active 60 s (past end_time).
    // Active duration = 100 − 10 = 90 s; total accrual = 900.
    t.advance(40);
    client.pause(&stream_id);
    t.advance(10);
    client.resume(&stream_id);
    // Advance to 60 s after the stream end (100 more from t=50).
    t.advance(100);

    // Should accrue exactly 90 s × 10 = 900.
    let available = client.withdrawable_balance(&stream_id);
    assert_eq!(available, 900);

    // Withdraw everything — the stream should become Completed.
    let w = client.withdraw_max(&stream_id);
    assert_eq!(w, 900);

    let stream = client.get_stream(&stream_id);
    assert_eq!(stream.status, StreamStatus::Completed);
}

// ─── 24. Rate math: 1 token/sec for 86 400 s (one day) ───────────────────────
#[test]
fn test_one_day_stream() {
    let t = TestEnv::new();
    let client = t.client();

    let one_day = 86_400u64;
    let stream_id = t.create_stream(1, 0, one_day, one_day as i128);

    // Advance half a day.
    t.advance(one_day / 2);
    let available = client.withdrawable_balance(&stream_id);
    assert_eq!(available, (one_day / 2) as i128);

    // Advance to end.
    t.advance(one_day / 2);
    let available_full = client.withdrawable_balance(&stream_id);
    assert_eq!(available_full, one_day as i128);
}
