import { describe, expect, it, vi } from "vitest";

// The handler persists request details; the guard has nothing to do with the DB.
vi.mock("@/lib/usageDb.js", () => ({
  saveRequestDetail: vi.fn(async () => { }),
  trackPendingRequest: vi.fn(),
}));

const { handleStreamingResponse } = await import("../../open-sse/handlers/chatCore/streamingHandler.js");
const { FORMATS } = await import("../../open-sse/translator/formats.js");

const encoder = new TextEncoder();

function controller() {
  return {
    signal: new AbortController().signal,
    startTime: Date.now(),
    isConnected: () => true,
    handleComplete: vi.fn(),
    handleError: vi.fn(),
    handleDisconnect: vi.fn(),
    abort: vi.fn(),
  };
}

function baseArgs(providerResponse, streamController) {
  return {
    providerResponse,
    provider: "openai",
    model: "gpt-test",
    sourceFormat: FORMATS.OPENAI,
    targetFormat: FORMATS.OPENAI,
    userAgent: "test",
    body: { model: "gpt-test", stream: true, messages: [{ role: "user", content: "hi" }] },
    stream: true,
    translatedBody: {},
    finalBody: {},
    requestStartTime: Date.now(),
    connectionId: "conn-1",
    apiKey: "local",
    clientRawRequest: { endpoint: "/v1/chat/completions", body: {} },
    onRequestSuccess: null,
    reqLogger: null,
    toolNameMap: null,
    customToolNames: null,
    streamController,
    onStreamComplete: vi.fn(),
    streamDetailId: "detail-1",
    pxpipe: null,
    reqTag: "[TEST]",
    log: null,
    credentials: {},
  };
}

async function readAll(response) {
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let text = "";
  while (true) {
    const { value, done } = await reader.read();
    if (done) break;
    text += decoder.decode(value, { stream: true });
  }
  return text + decoder.decode();
}

describe("handleStreamingResponse — empty upstream", () => {
  it("reports a failed result (not a successful empty stream) when the body is empty", async () => {
    const upstream = new Response(new ReadableStream({ start: (c) => c.close() }), {
      status: 200,
      headers: { "content-type": "text/event-stream" },
    });
    const streamController = controller();

    const result = await handleStreamingResponse(baseArgs(upstream, streamController));

    expect(result.success).toBe(false);
    expect(result.status).toBe(502);
    expect(result.error).toMatch(/empty stream/i);
    expect(streamController.handleError).toHaveBeenCalled();
    // No Response is handed back, so the caller's rotation loop can retry.
    expect(result.response).toBeUndefined();
  });

  it("still streams a real response and keeps every frame", async () => {
    const frames = [
      'data: {"choices":[{"delta":{"content":"ok"}}]}\n\n',
      'data: {"choices":[{"delta":{},"finish_reason":"stop"}]}\n\n',
      "data: [DONE]\n\n",
    ];
    const upstream = new Response(
      new ReadableStream({
        start(c) {
          for (const frame of frames) c.enqueue(encoder.encode(frame));
          c.close();
        },
      }),
      { status: 200, headers: { "content-type": "text/event-stream" } },
    );
    const streamController = controller();

    const result = await handleStreamingResponse(baseArgs(upstream, streamController));

    expect(result.success).toBe(true);
    const text = await readAll(result.response);
    // The passthrough re-serialises each event, so assert the payload survives
    // rather than byte equality: content, finish_reason and the [DONE] sentinel.
    expect(text).toContain('"content":"ok"');
    expect(text).toContain('"finish_reason":"stop"');
    expect(text.trimEnd().endsWith("data: [DONE]")).toBe(true);
    expect(streamController.handleError).not.toHaveBeenCalled();
  });
});
