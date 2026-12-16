import { beforeEach, describe, expect, it, vi } from "vitest";

const state = vi.hoisted(() => ({ custom: [], added: [], disabled: [], addReturns: true }));

vi.mock("@/models", () => ({
  getCustomModels: async () => state.custom,
  addCustomModel: async ({ providerAlias, id, type }) => {
    state.added.push({ providerAlias, id, type });
    return state.addReturns;
  },
}));

vi.mock("@/lib/disabledModelsDb", () => ({
  disableModels: async (providerAlias, ids) => {
    state.disabled.push({ providerAlias, ids });
  },
}));

import * as route from "@/app/api/models/custom/import/route.js";

const request = (body) => ({ json: async () => body });
const params = { params: Promise.resolve({}) };

beforeEach(() => {
  state.custom = [];
  state.added = [];
  state.disabled = [];
  state.addReturns = true;
});

describe("POST /api/models/custom/import", () => {
  it("requires a provider alias", async () => {
    const response = await route.POST(request({ ids: ["a"] }), params);
    expect(response.status).toBe(400);
  });

  it("requires at least one id", async () => {
    const response = await route.POST(request({ providerAlias: "oc", ids: [] }), params);
    expect(response.status).toBe(400);
  });

  it("adds new rows, skips known ones, and disables the imported rows by default", async () => {
    state.custom = [{ providerAlias: "oc", id: "known", type: "llm" }];

    const response = await route.POST(
      request({ providerAlias: "oc", ids: ["known", "fresh", " fresh ", ""] }),
      params
    );
    const body = await response.json();

    expect(body).toMatchObject({ success: true, added: 1, skipped: 1, ids: ["fresh"] });
    expect(state.added).toEqual([{ providerAlias: "oc", id: "fresh", type: "llm" }]);
    expect(state.disabled).toEqual([{ providerAlias: "oc", ids: ["fresh"] }]);
  });

  it("leaves imported rows enabled when the caller asks for it", async () => {
    const response = await route.POST(
      request({ providerAlias: "oc", ids: ["fresh"], enable: true }),
      params
    );
    expect((await response.json()).added).toBe(1);
    expect(state.disabled).toEqual([]);
  });

  it("does not touch the disabled list when every id already exists", async () => {
    state.custom = [{ providerAlias: "oc", id: "known", type: "llm" }];

    const response = await route.POST(request({ providerAlias: "oc", ids: ["known"] }), params);

    expect((await response.json()).added).toBe(0);
    expect(state.disabled).toEqual([]);
  });
});
