---
name: stress-and-resilience-testing
description: >-
  Designs and verifies concurrency, race-condition, idempotency-storm, load-burst, and resilience
  tests for pos-rust using tokio Barrier/JoinSet and k6-style SLO principles against PostgreSQL 16.
  Use for every new feature, sales/inventory/ledger change, sync endpoint, or performance fix.
---

# Stress, Concurrency & Resilience Testing (`pos-rust`)

Synthesizes **Grafana k6** load/stress/soak testing principles with idiomatic **Rust `tokio`** multi-threaded concurrency tests and **property-based fuzzing (`proptest`)**.

## Core Testing Rules

1. **Test Location & Isolation**
   - Place backend stress suites in `crates/pos-server/tests/stress_*.rs`.
   - Guard PostgreSQL access with `DbConfig::from_env()` (skip gracefully when DB env is absent) and acquire the shared advisory lock `SELECT pg_advisory_lock(7419204999)` at test start to prevent cross-test interference.
   - Clean up seeded rows deterministically before/after each test.

2. **Mandatory Stress Profiles**
   - **Race / Double-Spend Test:** Synchronize `N >= 20` concurrent mutating requests with `Arc<tokio::sync::Barrier>` via `tokio::task::JoinSet`. Verify:
     - Zero `5xx` responses.
     - Exact invariant count (e.g., stock = `5` → exactly `5` succeed, `15` cleanly rejected, final stock = `0`, never negative).
   - **Idempotency Storm Test:** Fire `N >= 25` concurrent identical requests sharing one `idempotency_key` behind a `Barrier`. Verify:
     - Exactly `1` record created in PostgreSQL.
     - Side effects (stock deduction, ledger entry, loyalty job) applied **exactly once**.
     - All successful responses return the same resource ID.
   - **Burst Load & SLO Test:** Fire `N >= 60` concurrent reads across endpoints (`/products`, `/products/sync`, `/categories`, `/reports/summary`). Verify:
     - `100%` return `200 OK` (zero pool starvation/timeouts).
     - Total elapsed time fits the conservative CI SLO budget (e.g., `< 15s` on GitHub Actions runners) so deadlocks and N+1 regressions fail immediately without flaky CI.
   - **Boundary & Malformed Input Resilience:** Test extreme quantities, massive strings, Unicode/Arabic RTL text, empty arrays, and oversized payloads to confirm clean `4xx` rejection without panics or OOM.

3. **Failure Analysis Loop**
   - If a stress test uncovers a race condition, deadlock, negative stock, or pool exhaustion:
     - Do **NOT** weaken the assertion or add arbitrary `sleep()` hacks.
     - Diagnose the root lock order / SQL isolation / `FOR UPDATE` / index cause, fix the production code, and re-run on GitHub Actions.
