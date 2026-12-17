// Dashboard time zone: every usage day/hour is the operator's WIB calendar
// (UTC+7), not the UTC clock the host and the stored timestamps use.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { describe, it, expect, beforeAll, afterAll, vi } from "vitest";
import {
  DAY_MS,
  appDateKey,
  appDateKeyTime,
  appDayLabel,
  appHourLabel,
  appStartOfDay,
} from "@/shared/utils/appTime.js";

const originalDataDir = process.env.DATA_DIR;
let tempDir;
let db;
let usageRepo;

beforeAll(async () => {
  tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "9router-wib-"));
  process.env.DATA_DIR = tempDir;
  vi.resetModules();
  db = await import("@/lib/db/index.js");
  await db.initDb();
  usageRepo = await import("@/lib/db/repos/usageRepo.js");
});

afterAll(() => {
  if (tempDir) fs.rmSync(tempDir, { recursive: true, force: true });
  if (originalDataDir === undefined) delete process.env.DATA_DIR;
  else process.env.DATA_DIR = originalDataDir;
});

describe("appTime helpers", () => {
  it("keys the WIB day, not the UTC day", () => {
    expect(appDateKey("2026-12-17T16:30:00Z")).toBe("2026-12-17");
    expect(appDateKey("2026-12-17T17:30:00Z")).toBe("2026-12-18");
  });

  it("labels hour buckets with WIB wall clock", () => {
    expect(appHourLabel("2026-12-17T17:30:00Z")).toBe("00:00");
    expect(appHourLabel("2026-12-17T04:05:00Z")).toBe("11:00");
    expect(appHourLabel("2026-12-17T16:59:00Z")).toBe("23:00");
  });

  it("starts the WIB day at 17:00 UTC the day before", () => {
    expect(new Date(appStartOfDay("2026-12-17T06:31:00Z")).toISOString()).toBe("2026-12-16T17:00:00.000Z");
    expect(appDateKeyTime("2026-12-18")).toBe(Date.parse("2026-12-17T17:00:00Z"));
    expect(appDayLabel("2026-12-17T17:30:00Z")).toBe("Dec 18");
  });
});

describe("usage rollup and chart use the WIB day", () => {
  it("stores the daily rollup under the WIB date key", async () => {
    const start = appStartOfDay();
    const timestamp = new Date(start + 4 * 3600000 + 5 * 60000).toISOString();
    await usageRepo.saveRequestUsage({
      provider: "test-provider",
      model: "test-model",
      tokens: { prompt_tokens: 100, completion_tokens: 20 },
      timestamp,
    });

    const adapter = await (await import("@/lib/db/driver.js")).getAdapter();
    const keys = adapter.all(`SELECT dateKey FROM usageDaily`).map((r) => r.dateKey);
    expect(keys).toEqual([appDateKey(timestamp)]);
    expect(keys[0]).toBe(appDateKey(Date.now()));
  });

  it("labels the today chart 00:00..23:00 and buckets by WIB hour", async () => {
    const buckets = await usageRepo.getChartData("today");
    expect(buckets).toHaveLength(24);
    expect(buckets[0].label).toBe("00:00");
    expect(buckets[23].label).toBe("23:00");
    // The row written above sits at 04:05 WIB, so it must land in bucket 4 and
    // not shift seven hours backwards into the previous UTC day.
    expect(buckets[4].tokens).toBe(120);
    expect(buckets[4].requests).toBe(1);
    expect(buckets.reduce((sum, b) => sum + b.tokens, 0)).toBe(120);
  });

  it("keeps the 7d day window aligned to WIB midnights", async () => {
    const data = await usageRepo.getChartData("7d");
    expect(data).toHaveLength(7);
    expect(data[6].label).toBe(appDayLabel(appStartOfDay()));
    expect(data[1].label).toBe(appDayLabel(appStartOfDay() - 5 * DAY_MS));
  });

  it("rebuilds legacy UTC-day rollups onto WIB days without changing totals", async () => {
    const adapter = await (await import("@/lib/db/driver.js")).getAdapter();
    // 23:30 WIB Nov 1 and 00:30 WIB Nov 2 share a UTC day but not a WIB day.
    for (const entry of [
      { provider: "p", model: "m", tokens: { prompt_tokens: 10, completion_tokens: 2 }, timestamp: "2026-11-01T16:30:00.000Z" },
      { provider: "p", model: "m", tokens: { prompt_tokens: 20, completion_tokens: 4 }, timestamp: "2026-11-01T17:30:00.000Z" },
    ]) {
      await usageRepo.saveRequestUsage(entry);
    }

    const readDaily = () => {
      const rows = adapter.all(`SELECT dateKey, data FROM usageDaily ORDER BY dateKey ASC`);
      return Object.fromEntries(rows.map((r) => [r.dateKey, roundNumbers(JSON.parse(r.data))]));
    };

    const before = readDaily();
    expect(before["2026-11-01"].promptTokens).toBe(10);
    expect(before["2026-11-02"].promptTokens).toBe(20);

    const migration = (await import("@/lib/db/migrations/005-usage-daily-wib.js")).default;
    adapter.run(`DELETE FROM usageDaily`);
    adapter.transaction(() => migration.up(adapter));

    expect(readDaily()).toEqual(before);
  });
});

/** JSON round-trip with floats rounded, so accumulation order cannot fail a deep compare. */
function roundNumbers(value) {
  if (Array.isArray(value)) return value.map(roundNumbers);
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, roundNumbers(v)]));
  }
  if (typeof value === "number") return Number(value.toFixed(12));
  return value;
}
