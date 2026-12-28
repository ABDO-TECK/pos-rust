---
name: react-typescript-strict
description: >-
  Guides development in frontend/ using React 19, TypeScript 5.9 strict mode, Vite 8, Zustand 5,
  IndexedDB offline-first sync, i18next, and the dual Tauri/Web bridge. Use when editing frontend files.
---

# React 19 + TypeScript Strict (`pos-rust/frontend`)

Synthesizes `vercel-labs/agent-skills` (`react-best-practices`) and TypeScript strict safety rules for POS Desktop's offline-first SPA.

## Mandatory Standards
1. **Strict TypeScript (Zero `any`):**
   - Never introduce `any`, unsafe `as` casts without runtime guards, or untyped API payloads.
   - Use discriminated unions for sync states, invoice statuses, and async request states.
2. **Offline-First & Dual Bridge (`bridge.ts`):**
   - Keep all backend/runtime calls compatible with both **Tauri 2 desktop** and **LAN HTTPS browser (mobile/tablet)** modes.
   - Preserve IndexedDB (`idb`) queueing, `idempotency_key` generation on offline sales, and conflict-safe `/api/v1/products/sync` delta cursors.
3. **Security & Performance:**
   - Never render untrusted strings as raw HTML (no `dangerouslySetInnerHTML`).
   - Do not store passwords or sensitive secrets in `localStorage`.
   - Keep POS cashier cart updates snappy: avoid unnecessary full-list re-renders, memoize derived totals safely, and keep bundle size lean.
   - Preserve Arabic (`ar`) and English (`en`) translation keys via `react-i18next` — never hardcode untranslated UI text in new components.
4. **Zero-Regression & Sibling Form Audit (Constitution Law 8):**
   - When fixing a form payload or response-shape mismatch in one page, check sibling forms across all pages so nothing silently fails or regresses.
   - Keep Desktop (Tauri IPC) and browser/LAN fallbacks working together cleanly.
5. **Verification Gate (Local + CI):**
   - `npm run check:version`
   - `npm run frontend:typecheck`
   - `npm run frontend:build`
   - `npm --prefix frontend audit --audit-level=high` (must exit `0`).
