# Restore a Demoted Key Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task (small change — run it in this session). Steps use checkbox (`- [ ]`) syntax.

**Goal:** A demoted key gets an explicit Restore action that clears `demotedAt`, so the row returns to its curated priority position and its arrows work again.

**Architecture:** `PUT /api/providers/[id]` gains one rule: `demotedAt` is written only when the incoming value is exactly `null`. Both connection lists render a small Restore button next to the existing `⬇ demoted` badge; the click clears the flag through that route and clears it in local state.

**Tech Stack:** Next.js App Router (JS), React client components, SQLite repo layer, Vitest in the `tests/` package.

**Spec:** `docs/superpowers/specs/2026-12-21-restore-demoted-key-design.md`

## Global Constraints

- `demotedAt` clears only for the literal `null`. Any other value (ISO string, `""`, `0`, `false`) is ignored: the flag is server-written.
- No change to `src/sse/services/demotion.js`, the automatic demote/clear rules in `auth.js`, or the `PATCH` swap route.
- Restore clears only `demotedAt`. `testStatus`, `lastError`, `lastErrorAt`, and model locks stay untouched.
- No confirmation dialog and no warning copy. Button label is exactly `Restore`; tooltip is exactly `Clear demoted status and return this key to its priority position`.
- Show the button only when `connection.demotedAt` is set and `connection.isActive !== false` — the same rule as the badge.
- Run tests from the `tests/` package: `cd tests && npx vitest run unit/<file>.test.js`.
- Lint only touched files: `node node_modules/eslint/bin/eslint.js <paths>` from the repo root.
- Do not run `npm run build` (the user runs the production build). Do not commit (shared checkout; changes stay unstaged).

## Review Focus

1. `PUT` with `demotedAt` as a timestamp, `""`, `0`, or `false` must not write the field — pinned by Task 1 tests.
2. A disabled connection that still carries `demotedAt` shows no Restore button — pinned in the Task 4 smoke checklist.
3. Both connection lists offer the action: provider page (`ConnectionRow.js`) and media-provider card (`ConnectionsCard.js`) — Task 2, Task 3, Task 4.
4. A failed Restore request (HTTP 500) leaves the demoted badge in place and surfaces an error notification — pinned in Task 4.
5. Demote toggle OFF (overlay off): a demoted row still shows badge and Restore, the list keeps plain priority order — pinned in Task 4.

---

### Task 1: `PUT /api/providers/[id]` clears `demotedAt` on `null`

**Files:**
- Create: `tests/unit/restore-demoted-route.test.js`
- Modify: `src/app/api/providers/[id]/route.js` (inside `PUT`, after the `lastErrorAt` line ~137)

**Interfaces:**
- Produces: `PUT /api/providers/[id]` body `{ demotedAt: null }` → `updateProviderConnection(id, { demotedAt: null })`; returns `200 { connection }`.

- [ ] **Step 1: Write the failing test**

```js
import { beforeEach, describe, expect, it, vi } from "vitest";

const models = vi.hoisted(() => ({
  getProviderConnectionById: vi.fn(),
  updateProviderConnection: vi.fn(),
  getProxyPoolById: vi.fn(),
  deleteProviderConnection: vi.fn(),
}));
vi.mock("@/models", () => models);
vi.mock("@/lib/db/repos/connectionsRepo.js", () => ({ swapProviderConnectionPriorities: vi.fn() }));
vi.mock("@/lib/providerConnectionResponse", () => ({
  toProviderConnectionResponse: (c) => c,
  usesAwsCredentialForm: () => false,
}));
vi.mock("next/server", () => ({ NextResponse: { json: (body, init = {}) => Response.json(body, init) } }));

import { PUT } from "@/app/api/providers/[id]/route.js";

const request = (body) => new Request("http://localhost/api/providers/A", {
  method: "PUT",
  headers: { "content-type": "application/json" },
  body: JSON.stringify(body),
});
const params = { params: Promise.resolve({ id: "A" }) };

beforeEach(() => {
  vi.clearAllMocks();
  models.getProviderConnectionById.mockResolvedValue({
    id: "A", provider: "openai", authType: "oauth", isActive: true,
    demotedAt: "2026-12-21T08:00:00.000Z",
  });
  models.updateProviderConnection.mockImplementation(async (id, patch) => ({ id, ...patch }));
});

describe("restore a demoted key via PUT", () => {
  it("clears demotedAt when the body sends null", async () => {
    const response = await PUT(request({ demotedAt: null }), params);
    expect(response.status).toBe(200);
    expect(models.updateProviderConnection).toHaveBeenCalledWith("A", { demotedAt: null });
  });

  it.each(["2026-12-21T09:00:00.000Z", "", 0, false])(
    "ignores demotedAt = %j (the flag is server-written)",
    async (value) => {
      const response = await PUT(request({ demotedAt: value }), params);
      expect(response.status).toBe(200);
      expect(models.updateProviderConnection.mock.calls[0][1]).not.toHaveProperty("demotedAt");
    }
  );
});
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cd tests && npx vitest run unit/restore-demoted-route.test.js`
Expected: FAIL — the `null` case sees `{}` passed instead of `{ demotedAt: null }`.

- [ ] **Step 3: Implement the rule in `PUT` in `src/app/api/providers/[id]/route.js`**

After `if (lastErrorAt !== undefined) updateData.lastErrorAt = lastErrorAt;` add:

```js
    // Restore action: demotedAt is server-written, so the client may only clear it.
    if (body.demotedAt === null) updateData.demotedAt = null;
```

- [ ] **Step 4: Run test to verify it passes**

Run: `cd tests && npx vitest run unit/restore-demoted-route.test.js unit/provider-priority-route.test.js unit/demotion-overlay-contract.test.js`
Expected: PASS (all three files).

- [ ] **Step 5: Lint the touched files**

Run: `node node_modules/eslint/bin/eslint.js src/app/api/providers/\[id\]/route.js tests/unit/restore-demoted-route.test.js`
Expected: no errors.

---

### Task 2: Restore button in the provider-page connection row

**Files:**
- Modify: `src/app/(dashboard)/dashboard/providers/[id]/ConnectionRow.js` (signature line 11, badge block lines 222-230, `propTypes` lines 360-390)
- Modify: `src/app/(dashboard)/dashboard/providers/[id]/page.js` (new handler after `handleUpdateConnectionStatus` ~1030; prop on `<ConnectionRow>` in `connectionsList` ~1224)
- Modify: `src/app/(dashboard)/dashboard/providers/providers.module.css` (new `.connRestore` after `.connBadgeText` ~1052)

**Interfaces:**
- Consumes: `PUT /api/providers/[id]` rule from Task 1.
- Produces: `ConnectionRow` accepts `onRestoreDemotion` (optional function); `page.js` defines `handleRestoreDemotion(id)`.

- [ ] **Step 1: Add the `onRestoreDemotion` prop to `ConnectionRow`**

Extend the destructured props with `onRestoreDemotion = null`. In the `.connBadges` block, after the existing `connection.demotedAt && !isOff` badge span, add:

```jsx
            {connection.demotedAt && !isOff && onRestoreDemotion && (
              <button
                type="button"
                onClick={onRestoreDemotion}
                className={styles.connRestore}
                title="Clear demoted status and return this key to its priority position"
                aria-label={`Restore ${displayName} from demoted`}
              >
                Restore
              </button>
            )}
```

In `ConnectionRow.propTypes` add `demotedAt: PropTypes.string,` to the `connection` shape and `onRestoreDemotion: PropTypes.func,` after `onDelete`.

- [ ] **Step 2: Add the styles**

In `providers.module.css` after `.connBadgeText`:

```css
.connRestore {
  padding: 1px 8px;
  border: 1px solid var(--line);
  border-radius: 999px;
  background: transparent;
  color: var(--text-2);
  font: inherit;
  font-size: 11px;
  line-height: 1.6;
  cursor: pointer;
}

.connRestore:hover {
  background: var(--surface-2);
  color: var(--text);
}
```

- [ ] **Step 3: Add the handler and wire the prop in `page.js`**

After `handleUpdateConnectionStatus`:

```js
  const handleRestoreDemotion = async (id) => {
    try {
      const res = await fetch(`/api/providers/${id}`, {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ demotedAt: null }),
      });
      if (!res.ok) throw new Error("Failed to restore key");
      setConnections(prev => prev.map(c => c.id === id ? { ...c, demotedAt: null } : c));
    } catch (error) {
      useNotificationStore.getState().error(error.message);
    }
  };
```

In `connectionsList`, on `<ConnectionRow>` next to `onToggleActive` add:

```jsx
                onRestoreDemotion={() => handleRestoreDemotion(conn.id)}
```

- [ ] **Step 4: Lint the touched files**

Run: `node node_modules/eslint/bin/eslint.js "src/app/(dashboard)/dashboard/providers/[id]/page.js" "src/app/(dashboard)/dashboard/providers/[id]/ConnectionRow.js"`
Expected: no new errors.

---

### Task 3: Restore button in the media-provider connections card

**Files:**
- Modify: `src/app/(dashboard)/dashboard/providers/components/ConnectionsCard.js` (imports ~1-10, card-local `ConnectionRow` ~37, badge block ~146-153, handlers ~500, map ~590)
- Modify: `src/app/(dashboard)/dashboard/media-providers/media-providers.module.css` (new `.demoteRestore` after `.demoted` ~700)

**Interfaces:**
- Consumes: `PUT /api/providers/[id]` rule from Task 1; notification store `@/store/notificationStore` (`useNotificationStore.getState().error(message)`).
- Produces: card-local `ConnectionRow` accepts `onRestoreDemotion`; `ConnectionsCard` defines `handleRestoreDemotion(id)`.

- [ ] **Step 1: Render the button in the card-local `ConnectionRow`**

Add `useNotificationStore` import: `import { useNotificationStore } from "@/store/notificationStore";`. Extend the local `ConnectionRow` props with `onRestoreDemotion`. After the `connection.demotedAt && connection.isActive !== false` demoted span, render the same button markup as Task 2, using `className={styles.demoteRestore}`, label `Restore`, and the same `title`; `aria-label={`Restore ${displayName} from demoted`}`.

- [ ] **Step 2: Add the styles**

In `media-providers.module.css` after `.demoted`:

```css
.demoteRestore {
  padding: 2px 8px;
  border: 1px solid var(--line);
  border-radius: var(--r1);
  background: transparent;
  color: var(--text-2);
  font-family: var(--mp-mono);
  font-size: 10px;
  cursor: pointer;
}

.demoteRestore:hover {
  background: var(--surface-2);
  color: var(--text);
}
```

- [ ] **Step 3: Add the handler and wire the prop in `ConnectionsCard`**

Next to `handleToggleActive`:

```js
  const handleRestoreDemotion = async (id) => {
    try {
      const res = await fetch(`/api/providers/${id}`, {
        method: "PUT",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ demotedAt: null }),
      });
      if (!res.ok) throw new Error("Failed to restore key");
      setConnections((prev) => prev.map((c) => c.id === id ? { ...c, demotedAt: null } : c));
    } catch (e) {
      useNotificationStore.getState().error(e.message);
    }
  };
```

In the `displayedConnections.map` render, pass `onRestoreDemotion={() => handleRestoreDemotion(conn.id)}` to `<ConnectionRow>`.

- [ ] **Step 4: Lint the touched files**

Run: `node node_modules/eslint/bin/eslint.js "src/app/(dashboard)/dashboard/providers/components/ConnectionsCard.js"`
Expected: no new errors.

---

### Task 4: Dev-server smoke check

**Files:** none (verification only).

**Interfaces:**
- Consumes: everything from Tasks 1-3.

- [ ] **Step 1: Start (or reuse) the dev server**

Run: `npm run dev` from the repo root; it listens on port 20128. If port 20128 already answers, reuse the running instance.

- [ ] **Step 2: Mint a session cookie for localhost**

Read the instance secret from `%APPDATA%/jrouter/jwt-secret` and sign `{authenticated:true}` with HS256 (base64url header/payload + `crypto.createHmac("sha256", secret)` digest, no library). Write the token to a scratch file under `$TMPDIR`; read it inside `browser_exec` (never print it). In a named `browser_exec` session, `cdp('Network.enable')` then `cdp('Network.setCookie', name='auth_token', value=<token>, domain='localhost', path='/', secure=False)`.

- [ ] **Step 3: Assert the checklist in the browser**

Open the provider page that earlier showed demoted rows (`/dashboard/providers/<id>`, the one with `18 in routing order`) and check:

1. Each `⬇ demoted` row shows a `Restore` button; healthy rows do not; disabled rows (`isActive === false`) do not.
2. Click `Restore` on one demoted row → its `demotedAt` clears via `PUT /api/providers/<connId>` → the row moves from the demoted group to its priority position (its `#N` matches its place among healthy keys) and the badge disappears; the list count stays the same.
3. After that click the row's arrows reflect the healthy group again (↑ enabled unless it is the first healthy row).
4. Open a media provider's connections card (`/dashboard/media-providers/<kind>/<id>`) and confirm the button + click behave the same.
5. Failure path: with DevTools request blocking or an overridden `fetch`, force the PUT to return 500 → the badge stays and an error notification appears.

- [ ] **Step 4: Re-run the focused tests once more**

Run: `cd tests && npx vitest run unit/restore-demoted-route.test.js unit/provider-priority-route.test.js unit/demotion-overlay-contract.test.js unit/demotion-selection.test.js unit/demoted-badge.test.js`
Expected: PASS.

- [ ] **Step 5: Report**

List changed files, test output, and the smoke results. Leave the changes unstaged (no commit) unless the user asks.
