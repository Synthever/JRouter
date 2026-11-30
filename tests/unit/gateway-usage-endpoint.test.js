import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";
import { createNodeSqliteAdapter } from "@/lib/db/adapters/nodeSqliteAdapter.js";
import { TABLES, buildCreateTableSql } from "@/lib/db/schema.js";

const adapterRef = vi.hoisted(() => ({ db: null }));
vi.mock("@/lib/db/driver.js", () => ({ getAdapter: async () => adapterRef.db }));

import { POST, authorize, sanitizeRecord } from "@/app/api/internal/gateway-usage/route.js";

const SECRET = "test-gateway-secret";
let db;

beforeEach(async () => {
  db = await createNodeSqliteAdapter(":memory:");
  adapterRef.db = db;
  for (const [name, table] of Object.entries(TABLES)) db.exec(buildCreateTableSql(name, table));
  process.env.GATEWAY_INTERNAL_SECRET = SECRET;
});

afterEach(() => {
  delete process.env.GATEWAY_INTERNAL_SECRET;
  db.close();
});

function post(body, secret = SECRET) {
  const headers = new Headers({ "content-type": "application/json" });
  if (secret !== null) headers.set("x-gateway-secret", secret);
  return POST(
    new Request("http://127.0.0.1/api/internal/gateway-usage", {
      method: "POST",
      headers,
      body: typeof body === "string" ? body : JSON.stringify(body),
    })
  );
}

function usageRows() {
  return db.all("SELECT provider, model, promptTokens, completionTokens, endpoint FROM usageHistory");
}

describe("gateway usage ingestion", () => {
  it("fails closed when the secret is not configured", async () => {
    delete process.env.GATEWAY_INTERNAL_SECRET;
    const response = await post({ records: [] });
    expect(response.status).toBe(503);
  });

  it("rejects a missing or wrong secret", async () => {
    expect((await post({ records: [] }, null)).status).toBe(401);
    expect((await post({ records: [] }, "wrong")).status).toBe(401);
    expect(usageRows()).toHaveLength(0);
  });

  it("persists a valid record exactly like the in-process path", async () => {
    const response = await post({
      records: [
        {
          provider: "antigravity",
          model: "gemini-3-pro",
          connectionId: "conn-1",
          apiKey: "sk-test",
          endpoint: "/v1/chat/completions",
          tokens: { prompt_tokens: 10, completion_tokens: 4 },
          latency: 1200,
          // Unknown fields must be dropped, not stored.
          somethingElse: "ignored",
        },
      ],
    });
    expect(response.status).toBe(200);
    expect(await response.json()).toEqual({ accepted: 1, rejected: [] });
    expect(usageRows()).toEqual([
      {
        provider: "antigravity",
        model: "gemini-3-pro",
        promptTokens: 10,
        completionTokens: 4,
        endpoint: "/v1/chat/completions",
      },
    ]);
  });

  it("rejects malformed records without failing the batch", async () => {
    const response = await post({
      records: [
        { model: "no-provider", tokens: {} },
        { provider: "openai", model: "", tokens: {} },
        "not-an-object",
        { provider: "openai", model: "gpt-5.1", tokens: { prompt_tokens: 3 } },
      ],
    });
    expect(response.status).toBe(200);
    const body = await response.json();
    expect(body.accepted).toBe(1);
    expect(body.rejected).toHaveLength(3);
    expect(usageRows()).toHaveLength(1);
  });

  it("guards the batch size and the body shape", async () => {
    expect((await post({ records: "nope" })).status).toBe(400);
    expect((await post("{not json")).status).toBe(400);
    const tooMany = Array.from({ length: 201 }, () => ({ provider: "p", model: "m" }));
    expect((await post({ records: tooMany })).status).toBe(413);
  });

  it("whitelists token fields and drops negative or non-finite values", () => {
    const result = sanitizeRecord({
      provider: "p",
      model: "m",
      tokens: {
        prompt_tokens: 5,
        completion_tokens: -1,
        input_tokens: Number.NaN,
        cache_read_input_tokens: 2,
        bogus: 99,
      },
    });
    expect(result.ok).toBe(true);
    expect(result.entry.tokens).toEqual({ prompt_tokens: 5, cache_read_input_tokens: 2 });
  });

  it("only accepts the configured header name", () => {
    const ok = authorize(
      new Request("http://127.0.0.1/x", { headers: { "x-gateway-secret": SECRET } })
    );
    expect(ok.ok).toBe(true);
    const bad = authorize(
      new Request("http://127.0.0.1/x", { headers: { authorization: `Bearer ${SECRET}` } })
    );
    expect(bad.ok).toBe(false);
  });
});
