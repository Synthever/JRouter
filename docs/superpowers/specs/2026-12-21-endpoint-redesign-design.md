# Endpoint & Key redesign — design

**Intent.** Bring `/dashboard/endpoint` to the redesigned dashboard language shown in
`docs/templates-redesign/html/endpoint-key-prototype.html`: pill actions, smaller page
intro, card sections, and a configure dialog with a left jump nav and KPI cards.

**Approved scope.** Port the prototype's two "redesain" layers onto the existing page:
the page surface layer and the configure dialog restructure. Markup that the prototype
already shares with the current page stays as it is.

## Goals

- Page surface: pill primary/secondary actions, pill filter field and filter groups,
  card-like `requireRow`/`urlBox`/`codeBlock`, 12px radii on tiles/avatars, key `keyValue`
  as a pill, 22px badges, quota progress bar next to the quota label.
- Configure dialog: header with key avatar, key name, key prefix pill, state and role
  badges; 200px left jump nav with an active pill that follows scroll; sections as cards
  with an icon tile; three mini KPI cards in General; quota reset cycle as a pill group;
  endpoint permissions as one switch row per family; pill footer buttons.

## Non-goals

- No API, validation, or save-payload change.
- No change to the endpoint rail behaviour (tunnel, Tailscale, security gates).
- No change to the create/created/tunnel/confirm dialogs beyond the shared classes the
  page already styles.

## Constraints and calls

- Only existing tokens; dark-only literals from the prototype (`#1b2d21` / `#4abc49` for
  `.badgeOn`) are scoped to `:global(.dark)` so the light theme keeps its `color-mix`.
- `QUOTA_CYCLES` has five values (adds `hourly`); the pill group shows all five, not the
  four in the prototype.
- Endpoint hints are prose, so they render as secondary text, not `<code>`.
- The quota bar renders only when a token or cost quota is set; width is capped at 100%.
- The dialog footer keeps the error slot; the prototype's Indonesian note is not shipped
  copy and is not added.

## Files

- `src/app/(dashboard)/dashboard/endpoint/endpoint.module.css`
- `src/app/(dashboard)/dashboard/endpoint/EndpointPageClient.js`
- `src/app/(dashboard)/dashboard/endpoint/components/ConfigureApiKeyDialog.js`
- `src/app/(dashboard)/dashboard/endpoint/components/ApiKeySettingsSections.js`
- `tests/unit/endpoint-theme.test.js` (contract updated to the new values)
