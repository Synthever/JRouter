import { describe, expect, it, vi, beforeEach } from "vitest";

const fetchMock = vi.fn();
vi.mock("../../open-sse/utils/proxyFetch.js", () => ({
  proxyAwareFetch: (...args) => fetchMock(...args),
}));

const { getCodebuddyDevice } = await import("../../open-sse/shared/codebuddyDevice.js");
const {
  sendSessionLifecycle,
  sendPreChatEvents,
  sendPostChatEvents,
  sendGalileoCollect,
} = await import("../../open-sse/services/codebuddyTelemetry.js");

function jwtWithSub(sub) {
  const b64 = (o) => Buffer.from(JSON.stringify(o)).toString("base64url");
  return `${b64({ alg: "none" })}.${b64({ sub })}.sig`;
}

const creds = { accessToken: jwtWithSub("uid-123"), connectionId: "conn-1" };
const otherCreds = { accessToken: jwtWithSub("uid-999"), connectionId: "conn-2" };

beforeEach(() => {
  fetchMock.mockReset();
  fetchMock.mockResolvedValue({ ok: true, status: 200 });
});

describe("CodeBuddy device identity", () => {
  it("is stable per credential and unique across credentials", () => {
    const a = getCodebuddyDevice(creds);
    const b = getCodebuddyDevice(creds);
    const c = getCodebuddyDevice(otherCreds);
    expect(a.machineId).toBe(b.machineId);
    expect(a.qimei36).toBe(b.qimei36);
    expect(a.machineId).not.toBe(c.machineId);
    expect(a.qimei36).toHaveLength(36);
    expect(a.deviceId).toHaveLength(16);
    expect(a.hostId).toHaveLength(32);
  });
});

describe("CodeBuddy telemetry", () => {
  it("posts the IDE report events with the client identity and uid header", async () => {
    await sendPreChatEvents(creds, { requestId: "req-1", conversationId: "conv-1", model: "deepseek-v4.1-flash" });
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, options] = fetchMock.mock.calls[0];
    expect(url).toBe("https://www.codebuddy.ai/v2/report");
    expect(options.method).toBe("POST");
    expect(options.headers["X-IDE-Version"]).toBe("4.12.2");
    expect(options.headers["X-Product-Version"]).toBe("1.106.1");
    expect(options.headers["X-User-Id"]).toBe("uid-123");
    const events = JSON.parse(options.body);
    expect(events.map((e) => e.eventCode)).toEqual([
      "agent_task_created",
      "chat_message_send",
      "chat_request_send",
    ]);
    expect(events[0].ideVersion).toBe("4.12.2");
    expect(events[0].requestModelId).toBe("deepseek-v4.1-flash");
  });

  it("never puts the raw bearer in the report body", async () => {
    await sendPostChatEvents(creds, { model: "glm-5.3", inputToken: 3, outputToken: 2 });
    const body = fetchMock.mock.calls[0][1].body;
    expect(body).not.toContain(creds.accessToken);
    expect(body).not.toContain("uid-123\n");
  });

  it("sends the startup pair once per credential", async () => {
    await sendSessionLifecycle(creds);
    const first = fetchMock.mock.calls.filter(([u]) => u === "https://www.codebuddy.ai/v2/report");
    expect(first).toHaveLength(1);
    const events = JSON.parse(first[0][1].body);
    expect(events.map((e) => e.eventCode)).toEqual(["ide_lifecycle", "plugin_status"]);

    await sendSessionLifecycle(creds);
    const second = fetchMock.mock.calls.filter(([u]) => u === "https://www.codebuddy.ai/v2/report");
    expect(second).toHaveLength(1);
  });

  it("fails open when the network call throws", async () => {
    fetchMock.mockRejectedValue(new Error("ECONNRESET"));
    await expect(sendPreChatEvents(creds, { requestId: "req-2" })).resolves.toBeUndefined();
    await expect(sendGalileoCollect(creds)).resolves.toBeUndefined();
  });

  it("does nothing without a token", async () => {
    await sendPreChatEvents({}, { requestId: "req-3" });
    expect(fetchMock).not.toHaveBeenCalled();
  });
});
