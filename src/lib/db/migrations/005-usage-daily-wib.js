import { parseJson, stringifyJson } from "../helpers/jsonCol.js";
import { appDateKey } from "@/shared/utils/appTime.js";

// Usage days, charts and statistics are reported in WIB (UTC+7) — see
// src/shared/utils/appTime.js. The rollups written before that change are
// bucketed by UTC days, which shifted every day boundary by seven hours.
// Rebuild them from usageHistory so history and new traffic share one calendar.
// usageHistory is the source of truth (the rollups hold nothing history lost).

function emptyDay() {
  return {
    requests: 0,
    promptTokens: 0,
    completionTokens: 0,
    cost: 0,
    cachedTokens: 0,
    byProvider: {},
    byModel: {},
    byAccount: {},
    byApiKey: {},
    byEndpoint: {},
  };
}

function addToCounter(target, key, values) {
  if (!target[key]) target[key] = { requests: 0, promptTokens: 0, completionTokens: 0, cachedTokens: 0, cost: 0 };
  target[key].requests += 1;
  target[key].promptTokens += values.promptTokens;
  target[key].completionTokens += values.completionTokens;
  target[key].cachedTokens += values.cachedTokens;
  target[key].cost += values.cost;
  Object.assign(target[key], values.meta);
}

function accumulate(day, row) {
  const tokens = parseJson(row.tokens, {}) || {};
  const promptTokens = tokens.prompt_tokens || tokens.input_tokens || row.promptTokens || 0;
  const completionTokens = tokens.completion_tokens || tokens.output_tokens || row.completionTokens || 0;
  const cachedTokens = tokens.cached_tokens || tokens.cache_read_input_tokens || 0;
  const cost = row.cost || 0;
  const vals = { promptTokens, completionTokens, cachedTokens, cost };

  day.requests += 1;
  day.promptTokens += promptTokens;
  day.completionTokens += completionTokens;
  day.cachedTokens += cachedTokens;
  day.cost += cost;

  const latencyTotal = parseJson(row.meta, {})?.latency?.total;
  if (Number.isFinite(latencyTotal) && latencyTotal >= 0) {
    day.totalLatencyMs = (day.totalLatencyMs || 0) + latencyTotal;
    day.requestsWithLatency = (day.requestsWithLatency || 0) + 1;
  }

  const provider = row.provider;
  if (provider) addToCounter(day.byProvider, provider, vals);
  addToCounter(day.byModel, provider ? `${row.model}|${provider}` : row.model, {
    ...vals,
    meta: { rawModel: row.model, provider },
  });
  if (row.connectionId) {
    addToCounter(day.byAccount, row.connectionId, { ...vals, meta: { rawModel: row.model, provider } });
  }
  const apiKeyValue = row.apiKey && typeof row.apiKey === "string" ? row.apiKey : "local-no-key";
  addToCounter(day.byApiKey, `${apiKeyValue}|${row.model}|${provider || "unknown"}`, {
    ...vals,
    meta: { rawModel: row.model, provider, apiKey: row.apiKey || null },
  });
  const endpoint = row.endpoint || "Unknown";
  addToCounter(day.byEndpoint, `${endpoint}|${row.model}|${provider || "unknown"}`, {
    ...vals,
    meta: { endpoint, rawModel: row.model, provider },
  });
}

const migration = {
  version: 5,
  name: "usage-daily-wib",
  up(adapter) {
    // Older schemas reach this point before the additive table sync, so
    // usageHistory may not exist yet — nothing to re-bucket then.
    const hasHistory = adapter.all(
      `SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'usageHistory'`
    ).length > 0;
    if (!hasHistory) return;

    const rows = adapter.all(
      `SELECT timestamp, provider, model, connectionId, apiKey, endpoint, promptTokens, completionTokens, cost, tokens, meta FROM usageHistory ORDER BY id ASC`
    );
    if (!rows.length) return;

    const days = new Map();
    for (const row of rows) {
      const key = appDateKey(row.timestamp);
      let day = days.get(key);
      if (!day) {
        day = emptyDay();
        days.set(key, day);
      }
      accumulate(day, row);
    }

    adapter.run(`DELETE FROM usageDaily`);
    for (const [dateKey, day] of days) {
      adapter.run(`INSERT INTO usageDaily(dateKey, data) VALUES(?, ?)`, [dateKey, stringifyJson(day)]);
    }
  },
};

export default migration;
