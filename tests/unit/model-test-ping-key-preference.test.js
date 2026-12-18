import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  getApiKeys: vi.fn(),
  getConsistentMachineId: vi.fn(),
}));

vi.mock("@/lib/localDb", () => ({
  getApiKeys: mocks.getApiKeys,
}));

vi.mock("@/shared/utils/machineId", () => ({
  getConsistentMachineId: mocks.getConsistentMachineId,
}));

const { pingModelByKind } = await import("@/app/api/models/test/ping");

const originalFetch = global.fetch;

function mockOkFetch() {
  const seen = [];
  global.fetch = vi.fn((url, init) => {
    seen.push({ url: String(url), headers: init?.headers });
    return Promise.resolve(new Response(JSON.stringify({
      choices: [{ message: { role: "assistant", content: "ok" } }],
    }), { status: 200, headers: { "Content-Type": "application/json" } }));
  });
  return seen;
}

describe("dashboard model test internal key selection", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.getConsistentMachineId.mockResolvedValue("cli-token");
  });

  afterEach(() => {
    global.fetch = originalFetch;
  });

  it("skips an earlier user-role key so direct model tests are not 403 role_not_allowed", async () => {
    mocks.getApiKeys.mockResolvedValue([
      { key: "sk-user", isActive: true, role: "user", access: { restricted: false, allow: [] } },
      { key: "sk-owner", isActive: true, role: "owner", access: { restricted: false, allow: [] } },
    ]);
    const seen = mockOkFetch();

    const result = await pingModelByKind("cc/claude-sonnet-5", "llm", "http://127.0.0.1:1");

    expect(result.ok).toBe(true);
    expect(seen).toHaveLength(1);
    expect(seen[0].headers.Authorization).toBe("Bearer sk-owner");
  });

  it("still falls back to a user key when the box has no owner key", async () => {
    mocks.getApiKeys.mockResolvedValue([
      { key: "sk-user", isActive: true, role: "user", access: { restricted: false, allow: [] } },
    ]);
    const seen = mockOkFetch();

    await pingModelByKind("cc/claude-sonnet-5", "llm", "http://127.0.0.1:1");

    expect(seen[0].headers.Authorization).toBe("Bearer sk-user");
  });

  it("prefers an unrestricted owner key over a restricted owner key", async () => {
    mocks.getApiKeys.mockResolvedValue([
      { key: "sk-restricted-owner", isActive: true, role: "owner", access: { restricted: true, allow: ["one"] } },
      { key: "sk-open-owner", isActive: true, role: "owner", access: { restricted: false, allow: [] } },
    ]);
    const seen = mockOkFetch();

    await pingModelByKind("cc/claude-sonnet-5", "llm", "http://127.0.0.1:1");

    expect(seen[0].headers.Authorization).toBe("Bearer sk-open-owner");
  });
});
