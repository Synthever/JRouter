# Endpoint & Key Redesign Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Port the prototype's redesign layers onto `/dashboard/endpoint` (page surface + configure dialog).

**Architecture:** All styling stays in `endpoint.module.css`; the dialog gains a header identity block, a `.configureLayout` wrapper around nav + body, scrollspy on the nav, and section cards driven by a `SECTION_META` map in `ApiKeySettingsSections.js`.

**Tech Stack:** Next.js App Router client components, CSS Modules, Vitest source-text contract tests.

**Spec:** `docs/superpowers/specs/2026-12-21-endpoint-redesign-design.md`

## Global Constraints

- Only tokens defined in `src/app/globals.css`; the only raw literals allowed are the two dark-only badge colours from the prototype, scoped to `:global(.dark)`.
- No API route, request body, validation or success copy changes.
- Tests run from `tests/`: `npx vitest run --config ./vitest.config.js unit/endpoint-theme.test.js`.
- Lint per changed file: `npx eslint <path>` — no new diagnostics.
- No `git add`/`git commit`: the checkout is shared with other agents and the user reviews the working tree.

## Review Focus

- Quota percent when `maxTokensQuota` or `maxCostUsd` is `0` or null — no bar, no NaN width.
- Dialog opened for a paused or expired key — header badge must show Paused/Expired, not Active.
- Scrollspy on a short body where the last section cannot reach the top — the last visible section must be the active one, not an earlier one.
- Endpoint permission with zero families enabled — the existing warning line still renders.
- Long key names and long mini-card numbers — they wrap instead of overflowing the card.

---

### Task 1: Page surface layer

**Files:**
- Modify: `src/app/(dashboard)/dashboard/endpoint/endpoint.module.css`
- Modify: `src/app/(dashboard)/dashboard/endpoint/EndpointPageClient.js`
- Test: `tests/unit/endpoint-theme.test.js`

**Interfaces:**
- Produces: `quotaUsagePercent(key) -> number | null` in `EndpointPageClient.js`; CSS classes `.qwrap`, `.qbar`.

- [x] **Step 1: Update the contract test to the redesigned values** — `.title` clamp(26px, 3vw, 34px), `.panel` padding 22px / radius 16px, `.keyRow` padding 16px 0, `.urlBox` background `var(--bg)`, and add assertions for `.qwrap`/`.qbar`, pill `.page .cta` radius 999px, `.filterPill[aria-pressed="true"]` background `var(--text)`, `.badgeOn` dark override.
- [x] **Step 2: Run the test** — `cd tests && npx vitest run --config ./vitest.config.js unit/endpoint-theme.test.js` → FAIL on the new assertions.
- [x] **Step 3: Add the redesign rules** to `endpoint.module.css` (page surface layer) and the quota bar markup to the key meta row.
- [x] **Step 4: Re-run the test** → PASS.
- [x] **Step 5: `npx eslint` on the modified JS file** → no new diagnostics.

### Task 2: Configure dialog shell

**Files:**
- Modify: `src/app/(dashboard)/dashboard/endpoint/components/ConfigureApiKeyDialog.js`
- Modify: `src/app/(dashboard)/dashboard/endpoint/endpoint.module.css`
- Modify: `src/app/(dashboard)/dashboard/endpoint/EndpointPageClient.js` (pass `avatarTone`)
- Test: `tests/unit/endpoint-theme.test.js`

**Interfaces:**
- Consumes: `quotaUsagePercent` not needed here.
- Produces: `ConfigureApiKeyDialog({ keyId, avatarTone, onClose, onSaved })`; CSS `.configureLayout`, `.configureAvatar`, `.configureTitleBox`, `.configureSub`, `.configureTabOn`.

- [x] **Step 1: Add contract assertions** — header renders `styles.configureSub` with `keyPrefix` and state badge; nav wrapped in `styles.configureLayout`; `aria-current` on the active tab; footer keeps `configureError`.
- [x] **Step 2: Run the test** → FAIL.
- [x] **Step 3: Implement** header identity block, layout wrapper, scrollspy (`activeSection` state, scroll listener computing the last section whose `offsetTop - scrollTop <= 80`), active tab class; CSS for the left nav, 980px dialog, 20px radius, pill footer.
- [x] **Step 4: Re-run the test** → PASS; `npx eslint` clean.

### Task 3: Configure sections

**Files:**
- Modify: `src/app/(dashboard)/dashboard/endpoint/components/ApiKeySettingsSections.js`
- Modify: `src/app/(dashboard)/dashboard/endpoint/endpoint.module.css`
- Test: `tests/unit/endpoint-theme.test.js`

**Interfaces:**
- Consumes: `SettingsSection({ id, title, hint, icon, tone, children })`.
- Produces: CSS `.sectionHead`, `.sectionTile`, `.mini`, `.miniCard`, `.miniCardPlain`, `.epList`, `.epRow`, `.epHint`.

- [x] **Step 1: Add contract assertions** — `SECTION_META` entries carry icon + tone for all seven ids; General renders `.mini` cards with tokens/cost/created; quota cycle renders `QUOTA_CYCLES` as pill buttons; endpoints render `.epRow` rows with `Toggle`.
- [x] **Step 2: Run the test** → FAIL.
- [x] **Step 3: Implement** section card head, mini KPI cards (compact token formatter, cost with 2 decimals, created/last-used dates), pill cycle group replacing the `<select>`, endpoint rows with `Toggle`, and their CSS.
- [x] **Step 4: Re-run the test** → PASS; `npx eslint` clean.

### Task 4: Visual verification

- [ ] **Step 1:** Open `http://localhost:20128/dashboard/endpoint` in the browser, confirm light and dark, desktop and narrow widths, and the configure dialog.
- [ ] **Step 2:** Confirm quota bar, KPI cards, cycle pills and endpoint switches render with no overflow.
