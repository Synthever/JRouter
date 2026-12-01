import { describe, expect, it, vi } from "vitest";

import { guardEmptyUpstream } from "../../open-sse/utils/streamHandler.js";

const encoder = new TextEncoder();

function streamOf(chunks, { closeAfterMs = 0 } = {}) {
  return new ReadableStream({
    async start(controller) {
      for (const chunk of chunks) controller.enqueue(typeof chunk === "string" ? encoder.encode(chunk) : chunk);
      if (closeAfterMs) await new Promise((r) => setTimeout(r, closeAfterMs));
      controller.close();
    },
  });
}

function neverEndingStream() {
  return new ReadableStream({
    start(controller) {
      // Keep the stream open: an upstream that accepted the request and then
      // sends nothing at all is exactly the stall case.
      controller.enqueue(encoder.encode(""));
    },
  });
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

describe("guardEmptyUpstream", () => {
  it("flags a 200 whose body closes without a single byte", async () => {
    const response = new Response(streamOf([]), { status: 200, headers: { "content-type": "text/event-stream" } });

    const result = await guardEmptyUpstream(response, { timeoutMs: 100 });

    expect(result.empty).toBe(true);
    expect(result.response).toBeUndefined();
  });

  it("treats a whitespace-only body as empty", async () => {
    const response = new Response(streamOf(["\n\n", "   \r\n"]), { status: 200 });

    const result = await guardEmptyUpstream(response, { timeoutMs: 100 });

    expect(result.empty).toBe(true);
  });

  it("treats a missing body as empty", async () => {
    const response = new Response(null, { status: 200 });

    const result = await guardEmptyUpstream(response);

    expect(result.empty).toBe(true);
  });

  it("flags an upstream that never sends anything before the timeout", async () => {
    const response = new Response(neverEndingStream(), { status: 200 });

    const result = await guardEmptyUpstream(response, { timeoutMs: 60 });

    expect(result.empty).toBe(true);
    expect(result.timedOut).toBe(true);
  });

  it("replays the peeked bytes and keeps the rest of the stream intact", async () => {
    const response = new Response(
      streamOf(["data: {\"a\":1}\n\n", "data: {\"a\":2}\n\n", "data: [DONE]\n\n"]),
      { status: 200, headers: { "content-type": "text/event-stream" } },
    );

    const result = await guardEmptyUpstream(response, { timeoutMs: 200 });

    expect(result.empty).toBe(false);
    expect(result.response.status).toBe(200);
    expect(result.response.headers.get("content-type")).toBe("text/event-stream");
    await expect(readAll(result.response)).resolves.toBe(
      "data: {\"a\":1}\n\ndata: {\"a\":2}\n\ndata: [DONE]\n\n",
    );
  });

  it("keeps leading whitespace chunks when it has to read past them", async () => {
    const response = new Response(streamOf(["\n", "\n", "data: {\"x\":true}\n\n"]), { status: 200 });

    const result = await guardEmptyUpstream(response, { timeoutMs: 200 });

    expect(result.empty).toBe(false);
    await expect(readAll(result.response)).resolves.toBe("\n\ndata: {\"x\":true}\n\n");
  });
});
