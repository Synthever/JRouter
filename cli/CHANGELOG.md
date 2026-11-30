# Changelog

All notable changes to the `@synthever/jrouter` CLI package.

## cli-v1.0.6 (2026-11-30)

- feat(playground): chat-first playground workbench with streaming turns, dual-lane compare mode, JSON API inspector, conversation history/export, and live telemetry cards
- feat(dashboard): redesigned overview, endpoint, provider, CLI tools, proxy pools, live console log, and settings/profile pages with bento stat layouts and card tilt
- feat(combos): combos table with publication controls; publish combos under a custom model-id
- feat(keys): owner/user role control when creating and configuring API keys; user-role keys are limited to published custom model-ids
- feat(antigravity): sync Antigravity & Gemini models with upstream 9router master
- feat(cli): manage provider connections, Backup and Restore from the terminal UI
- fix(opencode): alias declared tool names containing terminal on the free tier
- fix(providers): honour the demotion queue order
- fix(dashboard): single Create button on the combos page; keep the combos table readable on mobile
- fix(db): keep combo visibility, public name and API key role across backup restore
- fix(dashboard): stop the 15s false timeout on reasoning model tests
- chore(deps): upgrade Next.js to 16.4.6 for security advisory and declare pm2 dependency

## cli-v1.0.5 (2026-10-20)

- docs(cli): rewrite README around JRouter's own features — routing/token/operations capabilities instead of an upstream-oriented list
- fix(pwa): unlock manifest orientation so the installed app can rotate

## cli-v1.0.4 (2026-10-19)

- feat(ui): group sidebar navigation with separators
- feat(ui): rename AI group to Chat and move Combo under Providers
- feat(ui): demoted badge + live refresh on connection lists
- ui(providers): icon-only actions for extract keys and one-by-one test
- fix(usage): readable labels for deleted custom compatible nodes

## cli-v1.0.3 (2026-10-19)

- feat(providers): add BeatAPI provider (five free text models, public catalogue fetcher)
- feat(routing): move-on-error demotion — failing keys sort to the back until they succeed (per-provider toggle, default ON)
- feat(routing): sequential pool round-robin v2 — strict 1→2→3→1 rotation over a configurable pool window, demotion-aware
- fix(providers): unwrap BeatAPI catalogue envelope in suggested-models filter

## cli-v1.0.2 (2026-10-18)

- 

## cli-v1.0.1 (2026-10-18)

- (no previous cli-v tag found)

# Changelog
