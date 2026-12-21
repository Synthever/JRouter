# Restore a demoted key — design

Status: awaiting approval (2026-12-21)
Size: small change

**Intent.** An operator who has fixed a demoted key must be able to release the
demotion flag, so the key returns to its curated priority position in routing order and
its up/down arrows work again.

## How it works today

- `demotedAt` (ISO string on the connection row) is written by `markAccountUnavailable`
  and cleared by `clearAccountError` on the key's next success.
- `applyDemotionOverlay()` (`src/sse/services/demotion.js`) always sorts healthy keys
  first, demoted keys after, oldest failure first. `reorderTarget()` returns `null` for
  a step across that boundary, so a demoted row's up arrow is disabled at the top of the
  demoted group — including the topmost demoted row, which can never reach a healthy row.
- `PUT /api/providers/[id]` does not accept `demotedAt`. `PATCH` is swap-only (its route
  test asserts that it ignores `demotedAt`).

## Approaches

- **A — explicit Restore button (chosen).** A demoted row gets a Restore action that
  clears `demotedAt`. The row re-sorts to its priority position; arrows work normally.
  Predictable: nothing hidden happens behind an arrow click.
- **B — arrows cross the boundary.** The up arrow on a demoted row also clears
  `demotedAt`. Faster, but one arrow click silently changes routing status.

## Design

**API.** `PUT /api/providers/[id]` honors `demotedAt` only when the value is exactly
`null`, and writes `demotedAt: null` through `updateProviderConnection`. Any other
value is ignored: the flag is written by the server, never by the client. No new route;
`PATCH` stays swap-only.

**UI.** Both connection lists show the action: `ConnectionRow.js` (provider page) and
`ConnectionsCard.js` (media-provider page). Next to the existing "⬇ demoted" badge, an
active demoted row gets a small **Restore** button (title: *Clear demoted status and
return this key to its priority position*).

- Click → `PUT /api/providers/[id]` with `{ demotedAt: null }`.
- On 200 the local connection gets `demotedAt: null`, so `applyDemotionOverlay()`
  places it at its curated priority position and the page shows no demoted badge.
- On failure the existing notification store shows the error; the row is unchanged.
- No confirmation dialog and no warning: the operator confirms the key is already
  fixed. If it is still broken, the next failure demotes it again through the normal
  path.

## Non-goals

- No change to `demotion.js`, the automatic demote/clear rules, or `PATCH` swap.
- No reset of `testStatus`, `lastError`, or model locks: Restore only lifts the flag.
  The next success clears the error state as it does today.
- No bulk restore, no keyboard shortcut.

## Tests

- New `tests/unit/restore-demoted-route.test.js`: `PUT { demotedAt: null }` forwards
  `demotedAt: null` to `updateProviderConnection`; `PUT { demotedAt: "<iso>" }` does not
  write `demotedAt`.
- Existing demotion tests (`demotion-overlay-contract`, `demotion-selection`,
  `demoted-badge`, `provider-priority-route`) must keep passing unchanged.
