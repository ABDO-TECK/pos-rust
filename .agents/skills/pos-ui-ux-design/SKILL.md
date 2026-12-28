---
name: pos-ui-ux-design
description: >-
  Enforces POS Desktop's extracted visual identity, Arabic RTL ergonomics, Light/Dark themes,
  80mm/A4 high-contrast thermal printing, responsive breakpoints, and intentional UI/UX craft.
  Use when designing, modifying, or reviewing any UI page, CSS style, modal, receipt, or splash screen.
---

# POS Desktop UI/UX & Visual Identity (`pos-rust`)

Synthesizes `anthropics/skills` (`frontend-design`), `nextlevelbuilder/ui-ux-pro-max-skill`, and the exact brand system documented in [docs/VISUAL_IDENTITY.md](../../../docs/VISUAL_IDENTITY.md).

## Non-Negotiable Visual Tokens
- **Direction & Typography:** `<html lang="ar" dir="rtl">`, offline-first font stack `'Tajawal', 'Segoe UI', Tahoma, sans-serif` (zero external CDN dependencies). Desktop `15px`, mobile `14px`, `line-height: 1.6`.
- **Brand Palette:**
  - Primary: `#22c55e` (hover/dark: `#16a34a`)
  - Secondary: `#3b82f6` (`#2563eb`)
  - Danger: `#ef4444` (`#dc2626`)
  - Warning: `#f59e0b`
  - Sidebar / Mobile Header / Splash: `#1a1d2e` (border `#2d3147`)
  - Light theme: `--bg: #f9fafb`, `--surface: #ffffff`, `--border: #e5e7eb`, `--text: #111827`, `--text-muted: #6b7280`.
  - Dark theme (`html[data-theme="dark"]`, stored in `pos_ui_theme`): `--bg: #0f1419`, `--surface: #1a1f2e`, `--border: #2d3548`, `--text: #f3f4f6`, `--text-muted: #9ca3af`.

## Cashier & Layout Craft
- **No generic AI slop:** Maintain intentional spacing, crisp hierarchy, tabular numeric alignment (`font-variant-numeric: tabular-nums; direction: ltr; unicode-bidi: isolate;` for money/dates in ledgers), and instant visual feedback.
- **Responsive Breakpoints:**
  - `>= 1024px`: Fixed sidebar `220px`, POS cart `340px`.
  - `<= 1023px`: `56px` mobile header + slide-out RTL drawer (`260px`, max `88vw`).
  - `<= 767px`: Bottom POS tabs, stacked filter bars, hide `.hide-mobile`.
- **Thermal Print (80mm / A4):** Pure `#000000` on `#ffffff`, RTL `unicode-bidi: embed`, `1.5pt solid #000`, dashed `2px` total divider, high font weights (`700`–`900`), `.no-print` hidden.
- **Ergonomics & Accessibility:** Support keyboard shortcuts and barcode scanner rapid entry, clear focus rings (`0 0 0 3px rgba(34,197,94,.22)`), accessible labels, and respect `prefers-reduced-motion: reduce`.
