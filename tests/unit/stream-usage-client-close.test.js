import { describe, expect, it } from "vitest";

import { createSSEStream } from "../../open-sse/utils/stream.js";
import { FORMATS } from "../../open-sse/translator/formats.js";

const contentChunk = JSON.stringify({
  id: "chatcmpl-1",
  object: "chat.completion.chunk",
  choices: [{ index: 0, delta: { content: "OK" }, finish_reason: null }],
});
const finishChunk = JSON.stringify({
  id: "chatcmpl-1",
  object: "chat.completion.chunk",
  choices: [{ index: 0, delta: {}, finish_reason: "stop" }],
  usage: { prompt_tokens: 11, completion_tokens: 7, total_tokens: 18 },
});
const upstreamDone = `data: ${contentChunk}\n\ndata: ${finishChunk}\n\ndata: [DONE]\n\n`;

function upstreamOf(input, { keepOpen = false } = {}) {
  const encoder = new TextEncoder();
  return new ReadableStream({
    start(controller) {
      controller.enqueue(encoder.encode(input));
      if (!keepOpen) controller.close();
    },
  });
}

function passthrough(upstream, calls) {
  return upstream.pipeThrough(
    createSSEStream({
      mode: "passthrough",
      provider: "openai-compatible-chat-test",
      model: "river/deepseek-ai/DeepSeek-V4.1-Flash-1214",
      body: { messages: [{ role: "user", content: "hi" }] },
      onStreamComplete: (content, usage) => calls.push({ content, usage }),
    }),
  );
}

describe("usage when the client closes on the [DONE] sentinel", () => {
  // OpenAI-compatible clients stop reading at `data: [DONE]` and close the HTTP
  // connection. That cancels the transform reader, so flush() never runs; usage
  // must be recorded the moment the sentinel is forwarded, not at upstream EOF.
  it("records usage without waiting for upstream EOF / flush()", async () => {
    const calls = [];
    // The upstream keeps the connection open after [DONE], like providers that
    // wait for the client to hang up.
    const reader = passthrough(upstreamOf(upstreamDone, { keepOpen: true }), calls).getReader();
    const decoder = new TextDecoder();
    let text = "";
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      text += decoder.decode(value, { stream: true });
      if (text.includes("data: [DONE]")) break;
    }

    // Client closes right after the sentinel: no more reads, no flush().
    await reader.cancel();

    expect(text).toContain("data: [DONE]");
    expect(calls).toHaveLength(1);
    expect(calls[0].content).toEqual({ content: "OK", thinking: "" });
    expect(calls[0].usage).toMatchObject({ prompt_tokens: 11, completion_tokens: 7 });
  });

  it("emits a single [DONE] when the whole stream is consumed", async () => {
    const calls = [];
    const reader = passthrough(upstreamOf(upstreamDone), calls).getReader();
    const decoder = new TextDecoder();
    let text = "";
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      text += decoder.decode(value, { stream: true });
    }
    text += decoder.decode();

    expect(text.match(/data: \[DONE\]/g)).toHaveLength(1);
    expect(calls).toHaveLength(1);
  });
});
