# Payroll Stream — Soroban Smart Contract

A production-quality salary-streaming contract for the Stellar network, similar in
spirit to [Sablier](https://sablier.com/).  Employers deposit any SEP-41 token (e.g.
USDC via the Stellar Asset Contract) into a stream; the employee's earnings accrue
every second and can be withdrawn at any time.

---

## Stream lifecycle

```
  initialize(admin)
        │
  create_stream(employer, employee, token, rate, start, end, deposit)
        │
        ▼
   ┌─────────┐    pause()    ┌────────┐
   │  Active │ ──────────── ► │ Paused │
   │         │ ◄──────────── │        │
   └────┬────┘   resume()   └────────┘
        │
        │  cancel()   ───►  Cancelled  (employee paid; employer refunded)
        │
        │  time ≥ end_time + all withdrawn  ───►  Completed  (set lazily)
```

### Status transitions

| From      | To        | Triggered by          |
|-----------|-----------|-----------------------|
| Active    | Paused    | `pause()`             |
| Paused    | Active    | `resume()`            |
| Active    | Cancelled | `cancel()`            |
| Paused    | Cancelled | `cancel()`            |
| Active    | Completed | lazily in `withdraw*` |

---

## Accrual formula

```
effective_elapsed = clamp(now, start_time, end_time) - start_time
                    - total_paused_duration

accrued           = rate_per_second × effective_elapsed

withdrawable      = max(0,  min(accrued, deposited)  -  withdrawn)
```

**Key properties:**
- Paused time is never counted toward accrual.
- Accrual stops at `end_time` even if the employee hasn't withdrawn yet.
- If the deposit is exhausted (`deposited < accrued`), the employee can only
  withdraw what was deposited.  The stream remains `Active`; the employer can
  call `top_up` at any time to fix the shortfall.

---

## Functions

| Function | Auth required | Description |
|---|---|---|
| `initialize(admin)` | admin | One-time setup. |
| `create_stream(employer, employee, token, rate_per_second, start_time, end_time, initial_deposit)` | employer | Creates and funds a new stream. Returns the stream id. |
| `top_up(stream_id, amount)` | employer | Adds more tokens to an existing active/paused stream. |
| `withdraw(stream_id, amount)` | employee | Withdraws up to `amount` tokens (clamped to accrued balance). Returns actual amount. |
| `withdraw_max(stream_id)` | employee | Withdraws the full available balance. |
| `pause(stream_id)` | employer | Halts accrual. |
| `resume(stream_id)` | employer | Resumes accrual. |
| `cancel(stream_id)` | employer | Pays the employee their accrued share; refunds the rest to the employer. |
| `get_stream(stream_id)` | — | Returns the full `Stream` record. |
| `withdrawable_balance(stream_id)` | — | View: tokens the employee can withdraw right now. |
| `streams_by_employee(address, page, page_size)` | — | Paginated list of stream ids for an employee. |
| `streams_by_employer(address, page, page_size)` | — | Paginated list of stream ids for an employer. |

---

## Error codes

| Code | Name | Meaning |
|---|---|---|
| 1 | `InvalidRate` | `rate_per_second ≤ 0` |
| 2 | `InvalidTimeRange` | `end_time ≤ start_time` |
| 3 | `InvalidAmount` | amount argument ≤ 0 |
| 4 | `SameEmployerEmployee` | employer and employee are the same address |
| 5 | `StartTimeInPast` | `start_time < current ledger timestamp` |
| 6 | `InsufficientBalance` | nothing available to withdraw yet |
| 7 | `StreamNotFound` | stream id does not exist |
| 8 | `StreamNotActive` | operation requires `Active` status |
| 9 | `StreamNotPaused` | operation requires `Paused` status |
| 10 | `StreamCancelled` | stream was already cancelled |
| 11 | `StreamCompleted` | stream already completed |
| 12 | `ArithmeticOverflow` | a checked arithmetic operation overflowed |
| 13 | `NotInitialized` | contract has not been initialized |
| 14 | `AlreadyInitialized` | `initialize` called more than once |

---

## Project structure

```
payroll_stream/
├── Cargo.toml
└── src/
    ├── lib.rs        — contract entry points and #[contractimpl]
    ├── types.rs      — Stream struct, StreamStatus, DataKey
    ├── errors.rs     — #[contracterror] Error enum
    ├── math.rs       — withdrawable_at() accrual logic
    ├── storage.rs    — load/save helpers with TTL extension
    ├── events.rs     — #[contractevent] definitions and publish helpers
    └── test.rs       — 28 integration tests
```

---

## Building

### Prerequisites

- Rust 1.91+ with the `wasm32v1-none` target:
  ```bash
  rustup target add wasm32v1-none
  ```
- `stellar-cli` v30+:
  ```bash
  cargo install stellar-cli --version "^30" --locked
  ```

### Compile

```bash
# Run tests (uses native target, no stellar-cli needed)
cargo test

# Build the optimised WASM (requires stellar-cli ≥ v30 or the env-var workaround)
STELLAR_CLI_VERSION=30.0.1 cargo build --release --target wasm32v1-none

# Or, once stellar-cli is on PATH:
stellar contract build
```

The optimised artifact lands at:
`target/wasm32v1-none/release/payroll_stream.wasm`

---

## Deploying to Testnet

```bash
# 1. Add the Testnet network
stellar network add testnet \
  --rpc-url https://soroban-testnet.stellar.org \
  --network-passphrase "Test SDF Network ; September 2015"

# 2. Create (or import) a key pair and fund it via friendbot
stellar keys generate alice --network testnet --fund

# 3. Deploy the WASM
stellar contract deploy \
  --wasm target/wasm32v1-none/release/payroll_stream.wasm \
  --source alice \
  --network testnet

# 4. Initialize (replace <CONTRACT_ID> and <ADMIN_ADDRESS>)
stellar contract invoke \
  --id <CONTRACT_ID> \
  --source alice \
  --network testnet \
  -- initialize \
  --admin <ADMIN_ADDRESS>

# 5. Create a stream (requires the employer to have approved the contract
#    to spend the token, or use a SAC that supports direct transfer)
stellar contract invoke \
  --id <CONTRACT_ID> \
  --source alice \
  --network testnet \
  -- create_stream \
  --employer <EMPLOYER_ADDRESS> \
  --employee <EMPLOYEE_ADDRESS> \
  --token <TOKEN_CONTRACT_ID> \
  --rate_per_second 10 \
  --start_time <UNIX_TS_NOW> \
  --end_time <UNIX_TS_FUTURE> \
  --initial_deposit 1000
```

---

## Assumptions

1. **Token standard** — The token contract must implement SEP-41 (`transfer`,
   `balance`).  USDC and other native Stellar Asset Contracts work out of the box.

2. **Ledger timestamps** — Soroban exposes `env.ledger().timestamp()` which is set
   by validators.  It is accurate to within one ledger close (~5 s) and cannot be
   manipulated by contract callers.

3. **Accrual granularity** — Accrual is in whole seconds.  Sub-second overpayment
   is not possible, but up to one second of under-payment could occur at the
   boundaries.

4. **`start_time` == now** — A stream whose `start_time` equals the current ledger
   timestamp is accepted.  Accrual begins at the first ledger close after the
   transaction lands.

5. **Paused-at cancel** — When a stream is cancelled while paused, the employee
   receives their balance as of `paused_at`, not the current wall time.  This is
   intentional: no accrual should be granted for time spent paused.

6. **No fee mechanism** — The contract does not currently take a protocol fee.  An
   admin address is stored for future upgrade/governance purposes.

---

## Known limitations

- **No streaming refund on cancel** — The cancel function makes two token
  transfers in one transaction (employee payout + employer refund).  On a highly
  congested network, the transaction fee may be proportionally larger than expected.

- **Index never shrinks** — The employer/employee stream-id lists grow monotonically.
  Cancelled or completed streams remain in the index.  Callers should handle
  terminal-state streams gracefully when iterating.

- **No upgrade mechanism** — The admin address is stored but no `upgrade` function
  is implemented.  Adding one requires `env.update_current_contract_wasm()` and
  additional governance logic.

- **No streaming of native XLM** — Only SAC/SEP-41 tokens are supported.  Native
  XLM would require the `StellarAssetClient` admin path.

- **Maximum stream duration** — With `rate_per_second = i128::MAX` and
  `duration = u64::MAX`, `rate × duration` overflows `i128`.  The contract returns
  `Error::ArithmeticOverflow` rather than panicking, but callers should keep rates
  and durations within sensible bounds.
