import { beforeEach, describe, expect, it, vi } from "vitest";

const models = vi.hoisted(() => ({
  getProviderConnectionById: vi.fn(),
  updateProviderConnection: vi.fn(),
  getProxyPoolById: vi.fn(),
  deleteProviderConnection: vi.fn(),
}));
vi.mock("@/models", () => models);
vi.mock("@/lib/db/repos/connectionsRepo.js", () => ({ swapProviderConnectionPriorities: vi.fn() }));
vi.mock("@/lib/providerConnectionResponse", () => ({
  toProviderConnectionResponse: (c) => c,
  usesAwsCredentialForm: () => false,
}));
vi.mock("next/server", () => ({ NextResponse: { json: (body, init = {}) => Response.json(body, init) } }));

import { PUT } from "@/app/api/providers/[id]/route.js";

const request = (body) => new Request("http://localhost/api/providers/A", {
  method: "PUT",
  headers: { "content-type": "application/json" },
  body: JSON.stringify(body),
});
const params = { params: Promise.resolve({ id: "A" }) };

beforeEach(() => {
  vi.clearAllMocks();
  models.getProviderConnectionById.mockResolvedValue({
    id: "A", provider: "openai", authType: "oauth", isActive: true,
    demotedAt: "2026-12-21T08:00:00.000Z",
  });
  models.updateProviderConnection.mockImplementation(async (id, patch) => ({ id, ...patch }));
});

describe("restore a demoted key via PUT", () => {
  it("clears demotedAt when the body sends null", async () => {
    const response = await PUT(request({ demotedAt: null }), params);
    expect(response.status).toBe(200);
    expect(models.updateProviderConnection).toHaveBeenCalledWith("A", { demotedAt: null });
  });

  it.each(["2026-12-21T09:00:00.000Z", "", 0, false])(
    "ignores demotedAt = %j (the flag is server-written)",
    async (value) => {
      const response = await PUT(request({ demotedAt: value }), params);
      expect(response.status).toBe(200);
      expect(models.updateProviderConnection.mock.calls[0][1]).not.toHaveProperty("demotedAt");
    }
  );
});
