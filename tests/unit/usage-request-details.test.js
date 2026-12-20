// Usage → Details rows come from usageHistory (same table as the dashboard's
// Latest requests panel) so both views list identical requests, and the
// provider filter options come from that same table.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, it, expect, beforeAll, afterAll, vi } from "vitest";

const originalDataDir = process.env.DATA_DIR;
let tempDir;
let db;

async function addUsage(entry) {
  await db.saveRequestUsage({
    provider: "openai-compatible-chat-lam",
    model: "river/deepseek-ai/DeepSeek-V4.1-Flash-1017",
    tokens: { prompt_tokens: 100, completion_tokens: 5, cached_tokens: 20 },
    latency: { ttft: 40, total: 120 },
    ...entry,
  });
}

beforeAll(async () => {
  tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "jrouter-usage-details-"));
  process.env.DATA_DIR = tempDir;
  vi.resetModules();
  db = await import("@/lib/db/index.js");
  await db.initDb();

  await addUsage({ timestamp: "2026-12-18T10:00:00.000Z" });
  await addUsage({ timestamp: "2026-12-19T10:00:00.000Z", provider: "openai-compatible-chat-other", model: "glm-5.3-flash", latency: { total: 90 } });
  await addUsage({ timestamp: "2026-12-20T10:00:00.000Z" });
});

afterAll(() => {
  if (tempDir) {
    try { fs.rmSync(tempDir, { recursive: true, force: true }); } catch {}
  }
  if (originalDataDir === undefined) delete process.env.DATA_DIR;
  else process.env.DATA_DIR = originalDataDir;
});

describe("getUsageRequestDetails", () => {
  it("lists newest first with totalItems from usageHistory", async () => {
    const res = await db.getUsageRequestDetails({ page: 1, pageSize: 20 });
    expect(res.pagination.totalItems).toBe(3);
    expect(res.details.map((d) => d.timestamp)).toEqual([
      "2026-12-20T10:00:00.000Z",
      "2026-12-19T10:00:00.000Z",
      "2026-12-18T10:00:00.000Z",
    ]);
  });

  it("maps tokens and latency from the stored columns/JSON", async () => {
    const res = await db.getUsageRequestDetails({ page: 1, pageSize: 1 });
    const row = res.details[0];
    expect(row.tokens).toMatchObject({ prompt_tokens: 100, completion_tokens: 5, cached_tokens: 20 });
    expect(row.latency).toEqual({ ttft: 40, total: 120 });
    expect(row.model).toBe("river/deepseek-ai/DeepSeek-V4.1-Flash-1017");
    expect(row.provider).toBe("openai-compatible-chat-lam");
  });

  it("missing ttft in meta → null, not 0 or undefined", async () => {
    const res = await db.getUsageRequestDetails({ provider: "openai-compatible-chat-other" });
    expect(res.details).toHaveLength(1);
    expect(res.details[0].latency).toEqual({ ttft: null, total: 90 });
  });

  it("provider filter narrows rows and total", async () => {
    const res = await db.getUsageRequestDetails({ provider: "openai-compatible-chat-lam" });
    expect(res.pagination.totalItems).toBe(2);
    expect(res.details.every((d) => d.provider === "openai-compatible-chat-lam")).toBe(true);
  });

  it("date range filter is inclusive on ISO timestamps", async () => {
    const res = await db.getUsageRequestDetails({
      startDate: "2026-12-18T10:00:00.000Z",
      endDate: "2026-12-19T10:00:00.000Z",
    });
    expect(res.pagination.totalItems).toBe(2);
  });

  it("filter + stale page past the last page → empty list, valid meta", async () => {
    const res = await db.getUsageRequestDetails({ page: 5, pageSize: 20, provider: "openai-compatible-chat-other" });
    expect(res.details).toEqual([]);
    expect(res.pagination.totalItems).toBe(1);
    expect(res.pagination.hasNext).toBe(false);
  });
});

describe("getDistinctUsageProviders", () => {
  it("returns the providers present in usageHistory, sorted", async () => {
    const list = await db.getDistinctUsageProviders();
    expect(list).toEqual(["openai-compatible-chat-lam", "openai-compatible-chat-other"]);
  });
});
