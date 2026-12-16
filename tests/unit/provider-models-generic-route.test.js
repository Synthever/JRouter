import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const conn = vi.hoisted(() => ({ value: null }));
vi.mock("@/models", () => ({
  getProviderConnectionById: async () => conn.value,
}));

import * as route from "@/app/api/providers/[id]/models/route.js";

const paramsFor = (id) => ({ params: Promise.resolve({ id }) });
const jsonResponse = (body, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

let fetchMock;

beforeEach(() => {
  fetchMock = vi.fn();
  vi.stubGlobal("fetch", fetchMock);
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("GET /api/providers/[id]/models generic fallback", () => {
  it("derives the list URL from the provider transport and normalizes ids", async () => {
    conn.value = { id: "c1", provider: "blackbox", apiKey: "sk-test", providerSpecificData: {} };
    fetchMock.mockResolvedValue(jsonResponse({ data: [{ id: "deepseek-chat" }, { id: "deepseek-reasoner" }] }));

    const response = await route.GET({ url: "http://localhost/api" }, paramsFor("c1"));
    const body = await response.json();

    expect(response.status).toBe(200);
    expect(body.models).toEqual([{ id: "deepseek-chat" }, { id: "deepseek-reasoner" }]);
    const [url, init] = fetchMock.mock.calls[0];
    expect(String(url)).toBe("https://api.blackbox.ai/v1/models");
    expect(init.headers.Authorization).toBe("Bearer sk-test");
  });

  it("returns the upstream status when the provider refuses the list", async () => {
    conn.value = { id: "c1", provider: "blackbox", apiKey: "sk-test", providerSpecificData: {} };
    fetchMock.mockResolvedValue(new Response("nope", { status: 429 }));

    const response = await route.GET({ url: "http://localhost/api" }, paramsFor("c1"));

    expect(response.status).toBe(429);
    expect((await response.json()).error).toContain("Failed to fetch models: 429");
  });

  it("keeps the old 400 for providers without a derivable base URL", async () => {
    conn.value = { id: "c1", provider: "bedrock", apiKey: "sk-test", providerSpecificData: {} };

    const response = await route.GET({ url: "http://localhost/api" }, paramsFor("c1"));

    expect(response.status).toBe(400);
    expect((await response.json()).error).toBe("Provider bedrock does not support models listing");
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it("honours a connection-level base URL override", async () => {
    conn.value = {
      id: "c1",
      provider: "blackbox",
      apiKey: "sk-test",
      providerSpecificData: { baseUrl: "https://bridge.local/v1/chat/completions" },
    };
    fetchMock.mockResolvedValue(jsonResponse({ data: [{ id: "vendor-model" }] }));

    const response = await route.GET({ url: "http://localhost/api" }, paramsFor("c1"));

    expect((await response.json()).models).toEqual([{ id: "vendor-model" }]);
    expect(String(fetchMock.mock.calls[0][0])).toBe("https://bridge.local/v1/models");
  });
});
