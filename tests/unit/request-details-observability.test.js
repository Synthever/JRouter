// Why the Usage → Details tab can stay empty while the dashboard shows
// requests: recording is gated by getObservabilityConfig(), where an env
// ENABLE_REQUEST_LOGS=false used to override the UI "Enable Observability"
// toggle. Details read the requestDetails table; the dashboard reads
// usageHistory, which is always written.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, it, expect, beforeAll, afterAll, beforeEach, vi } from "vitest";

const originalDataDir = process.env.DATA_DIR;
let tempDir;
let db;
let adapter;
let detailRepo;

function setRawSettings(patchObj, removeKeys = []) {
  const row = adapter.get(`SELECT data FROM settings WHERE id = 1`);
  const next = { ...(row ? JSON.parse(row.data) : {}), ...patchObj };
  for (const key of removeKeys) delete next[key];
  adapter.run(
    `INSERT INTO settings(id, data) VALUES(1, ?) ON CONFLICT(id) DO UPDATE SET data = excluded.data`,
    [JSON.stringify(next)]
  );
  detailRepo.__test__.resetObservabilityConfigCache();
}

async function saveAndCount(marker) {
  await db.saveRequestDetail({
    provider: "openai-compatible-chat-x",
    model: marker,
    status: "success",
    tokens: { prompt_tokens: 1, completion_tokens: 1 },
    latency: { ttft: 1, total: 2 },
    request: { messages: [] },
    response: { content: "hi" },
  });
  await new Promise((r) => setTimeout(r, 250));
  const rows = adapter.all(`SELECT COUNT(*) c FROM requestDetails WHERE model = ?`, [marker]);
  return rows[0].c;
}

beforeAll(async () => {
  tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "jrouter-details-obs-"));
  process.env.DATA_DIR = tempDir;
  vi.resetModules();
  db = await import("@/lib/db/index.js");
  detailRepo = await import("@/lib/db/repos/requestDetailsRepo.js");
  await db.initDb();
  const { getAdapter } = await import("@/lib/db/driver.js");
  adapter = await getAdapter();
});

beforeEach(() => {
  delete process.env.ENABLE_REQUEST_LOGS;
  delete process.env.OBSERVABILITY_ENABLED;
  delete process.env.OBSERVABILITY_BATCH_SIZE;
  setRawSettings({ observabilityBatchSize: 1, observabilityFlushIntervalMs: 10 });
});

afterAll(() => {
  if (tempDir) {
    try { fs.rmSync(tempDir, { recursive: true, force: true }); } catch {}
  }
  if (originalDataDir === undefined) delete process.env.DATA_DIR;
  else process.env.DATA_DIR = originalDataDir;
});

describe("observability recording switch", () => {
  it("UI toggle on wins over env ENABLE_REQUEST_LOGS=false", async () => {
    process.env.ENABLE_REQUEST_LOGS = "false";
    setRawSettings({ enableObservability: true });
    expect(await saveAndCount("ui-on-env-off")).toBe(1);
  });

  it("UI toggle off wins over env ENABLE_REQUEST_LOGS=true", async () => {
    process.env.ENABLE_REQUEST_LOGS = "true";
    setRawSettings({ enableObservability: false });
    expect(await saveAndCount("ui-off-env-on")).toBe(0);
  });

  it("untouched toggle → env ENABLE_REQUEST_LOGS decides", async () => {
    process.env.ENABLE_REQUEST_LOGS = "false";
    setRawSettings({}, ["enableObservability"]);
    expect(await saveAndCount("env-off")).toBe(0);

    process.env.ENABLE_REQUEST_LOGS = "true";
    detailRepo.__test__.resetObservabilityConfigCache();
    expect(await saveAndCount("env-on")).toBe(1);
  });

  it("no env at all → OBSERVABILITY_ENABLED decides (on unless 'false')", async () => {
    setRawSettings({}, ["enableObservability"]);
    expect(await saveAndCount("default-on")).toBe(1);

    process.env.OBSERVABILITY_ENABLED = "false";
    detailRepo.__test__.resetObservabilityConfigCache();
    expect(await saveAndCount("default-off")).toBe(0);
  });
});
