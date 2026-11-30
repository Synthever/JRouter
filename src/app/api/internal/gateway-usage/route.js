import { saveRequestUsage } from "@/lib/db";

// Usage records produced by the Axum /v1 gateway.
//
// The gateway serves inference outside Next.js but must not write SQLite (the
// app owns every write). It posts each finished request here and this route
// persists it through the same `saveRequestUsage` the in-process path uses, so
// dashboards, daily rollups and lifetime counters stay identical.
//
// Scope note: requests whose API key carries a quota or a restricted policy are
// answered by Next.js itself (the gateway proxies them), so no quota accounting
// is skipped here. That is why this route deliberately does NOT build an
// apiKeyPolicy context.

export const runtime = "nodejs";

const MAX_RECORDS = 200;
const SECRET_HEADER = "x-gateway-secret";
const SECRET_ENV = "GATEWAY_INTERNAL_SECRET";

/**
 * Fail closed: without a configured secret the endpoint refuses every call, so a
 * deployment that forgets the env var cannot be written to by anyone.
 */
export function authorize(request) {
  const secret = process.env[SECRET_ENV];
  if (!secret) {
    return { ok: false, status: 503, message: "Gateway usage ingestion is not configured." };
  }
  if (request.headers.get(SECRET_HEADER) !== secret) {
    return { ok: false, status: 401, message: "Invalid gateway secret." };
  }
  return { ok: true };
}

const TOKEN_FIELDS = [
  "prompt_tokens",
  "completion_tokens",
  "input_tokens",
  "output_tokens",
  "cache_read_input_tokens",
  "cache_creation_input_tokens",
  "cached_tokens",
  "reasoning_tokens",
];

function finiteOrNull(value) {
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

/** Whitelist the fields `saveRequestUsage` understands; drop everything else. */
export function sanitizeRecord(record) {
  if (!record || typeof record !== "object" || Array.isArray(record)) {
    return { ok: false, reason: "record must be an object" };
  }
  const provider = typeof record.provider === "string" ? record.provider.trim() : "";
  const model = typeof record.model === "string" ? record.model.trim() : "";
  if (!provider) return { ok: false, reason: "provider is required" };
  if (!model) return { ok: false, reason: "model is required" };

  const tokens = {};
  const source = record.tokens;
  if (source && typeof source === "object" && !Array.isArray(source)) {
    for (const field of TOKEN_FIELDS) {
      const value = finiteOrNull(source[field]);
      if (value !== null && value >= 0) tokens[field] = value;
    }
  }

  const entry = {
    provider,
    model,
    tokens,
    timestamp: typeof record.timestamp === "string" ? record.timestamp : new Date().toISOString(),
    endpoint: typeof record.endpoint === "string" ? record.endpoint : null,
  };
  if (typeof record.connectionId === "string" && record.connectionId) {
    entry.connectionId = record.connectionId;
  }
  if (typeof record.apiKey === "string" && record.apiKey) entry.apiKey = record.apiKey;
  if (typeof record.status === "string" && record.status) entry.status = record.status;
  const latency = finiteOrNull(record.latency);
  if (latency !== null && latency >= 0) entry.latency = latency;
  return { ok: true, entry };
}

export async function POST(request) {
  const auth = authorize(request);
  if (!auth.ok) {
    return Response.json({ error: { message: auth.message } }, { status: auth.status });
  }

  let payload;
  try {
    payload = await request.json();
  } catch {
    return Response.json(
      { error: { message: "Invalid JSON body." } },
      { status: 400 }
    );
  }

  const records = Array.isArray(payload?.records) ? payload.records : null;
  if (!records) {
    return Response.json(
      { error: { message: "`records` must be an array." } },
      { status: 400 }
    );
  }
  if (records.length > MAX_RECORDS) {
    return Response.json(
      { error: { message: `At most ${MAX_RECORDS} records per call.` } },
      { status: 413 }
    );
  }

  const rejected = [];
  const accepted = [];
  records.forEach((record, index) => {
    const result = sanitizeRecord(record);
    if (result.ok) accepted.push(result.entry);
    else rejected.push({ index, reason: result.reason });
  });

  const settled = await Promise.allSettled(accepted.map((entry) => saveRequestUsage(entry)));
  settled.forEach((outcome, index) => {
    if (outcome.status === "rejected") {
      rejected.push({ index, reason: String(outcome.reason?.message || outcome.reason) });
    }
  });

  return Response.json({
    accepted: settled.filter((s) => s.status === "fulfilled").length,
    rejected,
  });
}
