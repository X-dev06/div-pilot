///! Storage helpers: load/save with automatic TTL extension.
///!
///! Soroban persistent entries expire unless their TTL is refreshed. We call
///! `extend_ttl` on every access so that active streams never disappear from
///! the ledger while they still have funds or are still running.
use soroban_sdk::{Address, Env, Vec};

use crate::types::{DataKey, Stream};

// ─── TTL constants ─────────────────────────────────────────────────────────────
//
// Soroban ledger sequences occur roughly every 5 seconds.
//
// STREAM_TTL_THRESHOLD  – if the remaining TTL (in ledgers) falls below this,
//                          we extend.
// STREAM_TTL_EXTEND_TO  – we extend to this many ledgers from *now* on each
//                          access.
//
// 7 days  = 7 * 24 * 60 * 60 / 5 = 120_960 ledgers
// 30 days = 30 * 24 * 60 * 60 / 5 = 518_400 ledgers

/// Extend when fewer than 7 days of ledgers remain.
pub const STREAM_TTL_THRESHOLD: u32 = 120_960;

/// Extend to 30 days worth of ledgers.
pub const STREAM_TTL_EXTEND_TO: u32 = 518_400;

// ─── Stream CRUD ───────────────────────────────────────────────────────────────

/// Write `stream` to persistent storage and (re-)extend its TTL.
pub fn save_stream(env: &Env, stream: &Stream) {
    let key = DataKey::Stream(stream.id);
    env.storage().persistent().set(&key, stream);
    env.storage()
        .persistent()
        .extend_ttl(&key, STREAM_TTL_THRESHOLD, STREAM_TTL_EXTEND_TO);
}

/// Load a stream, extending its TTL, or return `None` if it does not exist.
pub fn load_stream(env: &Env, stream_id: u64) -> Option<Stream> {
    let key = DataKey::Stream(stream_id);
    let result: Option<Stream> = env.storage().persistent().get(&key);
    if result.is_some() {
        env.storage()
            .persistent()
            .extend_ttl(&key, STREAM_TTL_THRESHOLD, STREAM_TTL_EXTEND_TO);
    }
    result
}

// ─── Next-id counter (instance storage) ───────────────────────────────────────

/// Return the next available stream id and bump the counter.
pub fn next_stream_id(env: &Env) -> u64 {
    let key = DataKey::NextStreamId;
    let id: u64 = env.storage().instance().get(&key).unwrap_or(0u64);
    env.storage().instance().set(&key, &(id + 1));
    id
}

// ─── Index helpers ─────────────────────────────────────────────────────────────

/// Append `stream_id` to the employee's index list (creates the list if absent).
pub fn index_employee(env: &Env, employee: &Address, stream_id: u64) {
    let key = DataKey::EmployeeStreams(employee.clone());
    let mut ids: Vec<u64> = env
        .storage()
        .persistent()
        .get(&key)
        .unwrap_or_else(|| Vec::new(env));
    ids.push_back(stream_id);
    env.storage().persistent().set(&key, &ids);
    env.storage()
        .persistent()
        .extend_ttl(&key, STREAM_TTL_THRESHOLD, STREAM_TTL_EXTEND_TO);
}

/// Append `stream_id` to the employer's index list (creates the list if absent).
pub fn index_employer(env: &Env, employer: &Address, stream_id: u64) {
    let key = DataKey::EmployerStreams(employer.clone());
    let mut ids: Vec<u64> = env
        .storage()
        .persistent()
        .get(&key)
        .unwrap_or_else(|| Vec::new(env));
    ids.push_back(stream_id);
    env.storage().persistent().set(&key, &ids);
    env.storage()
        .persistent()
        .extend_ttl(&key, STREAM_TTL_THRESHOLD, STREAM_TTL_EXTEND_TO);
}

/// Return a page of stream ids for `address` from the employee index.
///
/// `page` is 0-indexed; `page_size` controls how many ids are returned.
/// Returns an empty vec when the page is out of range.
pub fn get_employee_streams(
    env: &Env,
    employee: &Address,
    page: u32,
    page_size: u32,
) -> Vec<u64> {
    let key = DataKey::EmployeeStreams(employee.clone());
    let all: Vec<u64> = env
        .storage()
        .persistent()
        .get(&key)
        .unwrap_or_else(|| Vec::new(env));
    if all.is_empty() {
        return Vec::new(env);
    }
    // Extend TTL so the index doesn't expire while being queried.
    env.storage()
        .persistent()
        .extend_ttl(&key, STREAM_TTL_THRESHOLD, STREAM_TTL_EXTEND_TO);
    paginate(env, &all, page, page_size)
}

/// Return a page of stream ids for `address` from the employer index.
pub fn get_employer_streams(
    env: &Env,
    employer: &Address,
    page: u32,
    page_size: u32,
) -> Vec<u64> {
    let key = DataKey::EmployerStreams(employer.clone());
    let all: Vec<u64> = env
        .storage()
        .persistent()
        .get(&key)
        .unwrap_or_else(|| Vec::new(env));
    if all.is_empty() {
        return Vec::new(env);
    }
    env.storage()
        .persistent()
        .extend_ttl(&key, STREAM_TTL_THRESHOLD, STREAM_TTL_EXTEND_TO);
    paginate(env, &all, page, page_size)
}

// ─── Internal ──────────────────────────────────────────────────────────────────

fn paginate(env: &Env, all: &Vec<u64>, page: u32, page_size: u32) -> Vec<u64> {
    let total = all.len();
    let start = page.saturating_mul(page_size) as u32;
    if start >= total {
        return Vec::new(env);
    }
    let end = (start + page_size).min(total);
    let mut result = Vec::new(env);
    for i in start..end {
        result.push_back(all.get(i).unwrap());
    }
    result
}
