---
name: github-issue-and-release-flow
description: >-
  Enforces pos-rust's GitHub Issue-First lifecycle, git/gh.cmd separation, version parity across
  the 5 manifests, Beta-only channel policy, dual release artifacts (Binary Delta + Full Setup),
  CI verification-before-completion, and structured Arabic reporting.
  Use for every task start, commit, push, PR/issue action, release tag, and final report.
---

# GitHub Issue-First & Dual Release Flow (`pos-rust`)

Synthesizes `obra/superpowers` **verification-before-completion** discipline with `pos-rust`'s exact repository governance rules.

## Workflow Steps

1. **Before Any Edit — Open GitHub Issue**
   - Use `gh.cmd issue create -R ABDO-TECK/pos-rust ...` (always in a **separate** command from `git`).
   - Include: scope, affected crates/pages, security impact + `security_*.rs` plan, stress test + `stress_*.rs` plan, zero-regression / sibling-audit plan (Law 8), and acceptance criteria checklist.
   - Reference the issue in commits using `Refs #<num>`.

2. **Version & Channel Discipline**
   - **Stay on Beta (`v0.1.0-beta.x`)** unless the user explicitly asks for `v1.0.0` (`stable`).
   - When bumping a version, keep ALL 5 files identical and verify with `npm run check:version`:
     `VERSION`, `package.json`, `frontend/package.json`, `Cargo.toml`, `src-tauri/tauri.conf.json`.

3. **Dual Release Artifacts (Mandatory on Every Tag)**
   - Verify `.github/workflows/release.yml` produces and uploads ALL of:
     - `POS-Desktop-Setup-<ver>-x64.exe` (full self-contained Inno Setup 6 installer for new users)
     - `POS-Desktop-AppPayload-<ver>-x64.tar.zst` (deterministic tar + zstd -19 app layer)
     - `POS-Desktop-Delta-<prev>-to-<ver>-x64.xdelta` (verified round-trip `xdelta3` binary delta)
     - `update-manifest.json` (hashes, sizes, savings %, `runtime_postgres_sha256`)
     - `pos-cli.exe`
     - `SHA256SUMS.txt` (all artifacts hashed)

4. **Verification Before Completion & Issue Closure**
   - Push to `origin/main` (keeping `HEAD === origin/main`, plus matching tag on releases).
   - Run `gh.cmd run list` / `gh.cmd run watch` and confirm ALL CI jobs are **green** (`Version & Frontend Checks`, `Security & Supply-Chain Audit`, `Rust Format, Clippy, Tests & PostgreSQL 16`).
   - Never assume a step passed; inspect logs on any failure, fix root cause, re-push, re-verify.
   - Post a closing comment with commit SHA, CI run URL, and test evidence, then run `gh.cmd issue close <num>`.

5. **Final Arabic Report Format**
   - Always respond in Arabic with structured sections:
     - **ما تم تنفيذه**
     - **أين توقفنا حالياً**
     - **الخطوة القادمة**
   - Use clickable `file:///` links with forward slashes (`/`).
