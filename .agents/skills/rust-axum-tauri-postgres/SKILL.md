---
name: rust-axum-tauri-postgres
description: >-
  Guides idiomatic, safe development across the pos-rust Cargo workspace (pos-core, pos-db,
  pos-server, pos-runtime, pos-cli, src-tauri) with Axum 0.8, SQLx 0.8, PostgreSQL 16, and Tauri 2.
  Use when editing any Rust file, SQL migration, Tauri config, or Windows runtime script.
---

# Rust + Axum + SQLx + PostgreSQL 16 + Tauri 2 (`pos-rust`)

Synthesizes `mindrally/skills` (`tauri-development`), `supabase/agent-skills` (`postgres-best-practices`), and Rust production engineering rules.

## Architecture Boundaries
- `crates/pos-core`: Pure domain types, permissions, password hashing (Argon2id), error envelopes, version/channel detection. Keep lean (no DB/HTTP bloat).
- `crates/pos-db`: PostgreSQL 16 pool, migrations (`migrations/*.sql`), seeds, `job_queue` (`FOR UPDATE SKIP LOCKED`), SQL backup export/import.
- `crates/pos-server`: Axum 0.8 router, middleware (`auth`, `csrf`, `headers`, `rate_limit`), REST routes, SSE (`LISTEN/NOTIFY`), Arabic RTL PDF (`krilla`), `LanHttpsServer`.
- `crates/pos-runtime`: Portable PostgreSQL lifecycle, TLS certs (`rcgen`/`rustls`), Windows Firewall, QZ signing, atomic backup/restore, updater helpers.
- `crates/pos-cli`: Headless CLI (`version`, `status`, `migrate`, `seed`, `verify-db`, `process-jobs`).
- `src-tauri`: Thin Tauri 2 shell, minimal capabilities, splash/recovery orchestration, strictly typed IPC commands.

## Mandatory Coding Standards
1. **Zero Unjustified Panics:** No `unwrap()`/`expect()` on runtime input, I/O, DB, or HTTP data in production code. Use `Result` + `ApiError`/`AppError` with clear Arabic user messages and safe logging.
2. **PostgreSQL 16 & SQLx Safety:**
   - Parameterized queries only (`$1`, `$2`). Never concatenate user input into SQL strings.
   - Multi-step money/inventory/ledger operations MUST run inside an explicit transaction with row locks (`FOR UPDATE`) where needed to prevent races.
   - Keep migrations additive, reversible, properly indexed, and compatible with embedded PostgreSQL 16.9 (`--no-locale`, UTF-8, `pg_trgm`).
   - Do not use `OVERRIDING SYSTEM VALUE` in SQL backup dumps; keep `parent_product_id NULLS FIRST, id ASC` ordering.
3. **Windows Runtime Hygiene:**
   - Always apply `CREATE_NO_WINDOW` to spawned Windows child processes (`postgres.exe`, `pg_ctl.exe`, `initdb.exe`, `netsh`).
   - Clean up stale `postmaster.pid` safely before starting portable PostgreSQL.
   - Preserve `C:\ProgramData\POS System` data across upgrades/uninstalls (`Flags: uninsneveruninstall`).
4. **Tauri 2 IPC Security:**
   - Validate every IPC payload in Rust as untrusted input.
   - Keep `src-tauri/tauri.conf.json` CSP tight; avoid wildcard permissions.
5. **Zero-Regression & Sibling Audit (Constitution Law 8):**
   - Never break existing API contracts, auth/CSRF flows, or backup/restore compatibility when fixing or adding features.
   - When fixing a deserialization/validation/contract bug in one handler, audit all sibling route handlers (`products`, `categories`, `customers`, `suppliers`, `purchases`, `sales`, `expenses`, `inventory`, `users`, `branches`, `settings`, `loyalty`) in the same Issue.
   - Accept flexible JSON types (`Option<Value>` with shared parsers) when frontend forms may submit numeric IDs/flags as strings or `0`/`1`.
6. **Verification Gate:**
   - Remember `rustc`/`cargo`/`psql` run on **GitHub Actions** (not assumed local).
   - Always keep code compliant with `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace`.
