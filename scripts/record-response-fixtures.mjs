#!/usr/bin/env node
// Record response-translation fixtures from the JavaScript translators.
//
// The Rust ports in `rust/jrouter-core/src/response/` must produce exactly what
// `open-sse/translator/index.js` produces for the same upstream chunk sequence.
// This script is the recording half of that oracle: it feeds provider-shaped
// events through the JS `translateResponse` and writes
//
//   tests/fixtures/response-translation.json
//
// which `rust/jrouter-core/tests/response_parity.rs` replays against the Rust
// dispatcher. `Date.now` is pinned so ids and `created` are deterministic.
//
// Usage: node --import ./scripts/register-alias.mjs scripts/record-response-fixtures.mjs
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const PINNED_NOW_MS = 1_700_000_000_000;
Date.now = () => PINNED_NOW_MS;

const { translateResponse, initState } = await import("../open-sse/translator/index.js");

const __dirname = dirname(fileURLToPath(import.meta.url));
const outFile = resolve(__dirname, "../tests/fixtures/response-translation.json");

// Chunks must be snapshotted per event, exactly like `formatSSE` serializing
// them on the wire. The JS translators keep references to objects they mutate
// later (e.g. a tool_call whose `arguments` grows across deltas), so appending
// them without cloning would record the *final* value at every position.
const snapshot = (chunks) => chunks.map((chunk) => JSON.parse(JSON.stringify(chunk)));

function runStream(upstream, client, events) {
  const state = initState(upstream);
  const all = [];
  const emit = (out) => {
    if (Array.isArray(out)) all.push(...snapshot(out));
    else if (out) all.push(...snapshot([out]));
  };
  for (const event of events) {
    emit(translateResponse(upstream, client, event, state));
    // A null flush asks the translator to finish.
    emit(translateResponse(upstream, client, null, state));
  }
  return all;
}

const CASES = [];

function record(name, upstream, client, events) {
  CASES.push({ name, upstream, client, events, expected: runStream(upstream, client, events) });
}

// ---------------------------------------------------------------- Claude upstream
record("claude->openai text+thinking+tool_use", "claude", "openai", [
  { type: "message_start", message: { id: "msg_1", model: "claude-opus-4-6", usage: { input_tokens: 10, cache_read_input_tokens: 3, cache_creation_input_tokens: 2 } } },
  { type: "content_block_start", index: 0, content_block: { type: "thinking" } },
  { type: "content_block_delta", index: 0, delta: { type: "thinking_delta", thinking: "let me think" } },
  { type: "content_block_stop", index: 0 },
  { type: "content_block_start", index: 1, content_block: { type: "text" } },
  { type: "content_block_delta", index: 1, delta: { type: "text_delta", text: "Hello" } },
  { type: "content_block_stop", index: 1 },
  { type: "content_block_start", index: 2, content_block: { type: "tool_use", id: "tu_1", name: "get_weather" } },
  { type: "content_block_delta", index: 2, delta: { type: "input_json_delta", partial_json: '{"city"' } },
  { type: "content_block_delta", index: 2, delta: { type: "input_json_delta", partial_json: ':"NYC"}' } },
  { type: "content_block_stop", index: 2 },
  { type: "message_delta", delta: { stop_reason: "tool_use" }, usage: { output_tokens: 5 } },
  { type: "message_stop" },
]);

record("claude->openai server_tool_use is skipped", "claude", "openai", [
  { type: "message_start", message: { id: "msg_2", model: "claude-opus-4-6" } },
  { type: "content_block_start", index: 0, content_block: { type: "server_tool_use", name: "web_search" } },
  { type: "content_block_delta", index: 0, delta: { type: "text_delta", text: "searching" } },
  { type: "content_block_stop", index: 0 },
  { type: "content_block_start", index: 1, content_block: { type: "text" } },
  { type: "content_block_delta", index: 1, delta: { type: "text_delta", text: "answer" } },
  { type: "message_delta", delta: { stop_reason: "end_turn" }, usage: { output_tokens: 2 } },
  { type: "message_stop" },
]);

record("claude->openai refusal", "claude", "openai", [
  { type: "message_start", message: { id: "msg_3", model: "claude-opus-4-6", usage: { input_tokens: 4 } } },
  { type: "message_delta", delta: { stop_reason: "refusal", stop_details: { explanation: "policy" } }, usage: { output_tokens: 0 } },
  { type: "message_stop" },
]);

// ---------------------------------------------------------------- Gemini upstream
record("gemini->openai text+thought+functionCall+usage", "gemini", "openai", [
  { candidates: [{ content: { parts: [{ text: "thinking part", thought: true }] } }], responseId: "resp_1", modelVersion: "gemini-3-pro" },
  { candidates: [{ content: { parts: [{ text: "Answer" }] } }] },
  { candidates: [{ content: { parts: [{ functionCall: { name: "search", args: { q: "x" } } }] } }] },
  { candidates: [{ finishReason: "STOP" }], usageMetadata: { promptTokenCount: 8, candidatesTokenCount: 4, thoughtsTokenCount: 2, totalTokenCount: 14, cachedContentTokenCount: 1 } },
]);

record("gemini->openai image output", "gemini", "openai", [
  { candidates: [{ content: { parts: [{ inlineData: { mimeType: "image/png", data: "BASE64DATA" } }] } }], responseId: "resp_2", modelVersion: "gemini-3-flash-image" },
  { candidates: [{ finishReason: "STOP" }] },
]);

record("antigravity->openai envelope + signature", "antigravity", "openai", [
  {
    response: {
      candidates: [{ content: { parts: [
        { thoughtSignature: "sig-1" },
        { text: "hello", thoughtSignature: "sig-1" },
        { functionCall: { name: "tool_a", args: { a: 1 } }, thoughtSignature: "sig-1" },
      ] } }],
      responseId: "resp_3",
      modelVersion: "gemini-3-pro",
    },
  },
  { response: { candidates: [{ finishReason: "MAX_TOKENS" }], usageMetadata: { promptTokenCount: 3, totalTokenCount: 9 } } },
]);

// ---------------------------------------------------------------- OpenAI upstream
record("openai->claude text + tool_calls + usage + finish", "openai", "claude", [
  { id: "chatcmpl-1", object: "chat.completion.chunk", created: 1, model: "gpt-5.1", choices: [{ index: 0, delta: { role: "assistant" }, finish_reason: null }] },
  { id: "chatcmpl-1", object: "chat.completion.chunk", created: 1, model: "gpt-5.1", choices: [{ index: 0, delta: { content: "Hi" }, finish_reason: null }] },
  { id: "chatcmpl-1", object: "chat.completion.chunk", created: 1, model: "gpt-5.1", choices: [{ index: 0, delta: { tool_calls: [{ index: 0, id: "call_1", type: "function", function: { name: "read_file", arguments: "" } }] }, finish_reason: null }] },
  { id: "chatcmpl-1", object: "chat.completion.chunk", created: 1, model: "gpt-5.1", choices: [{ index: 0, delta: { tool_calls: [{ index: 0, function: { arguments: '{"path"' } }] }, finish_reason: null }] },
  { id: "chatcmpl-1", object: "chat.completion.chunk", created: 1, model: "gpt-5.1", choices: [{ index: 0, delta: { tool_calls: [{ index: 0, function: { arguments: ':"a.js"}' } }] }, finish_reason: null }] },
  { id: "chatcmpl-1", object: "chat.completion.chunk", created: 1, model: "gpt-5.1", choices: [{ index: 0, delta: {}, finish_reason: "tool_calls" }], usage: { prompt_tokens: 10, completion_tokens: 5, total_tokens: 15 } },
]);

record("openai->antigravity text + finish", "openai", "antigravity", [
  { id: "chatcmpl-2", object: "chat.completion.chunk", created: 1, model: "gemini-3-pro", choices: [{ index: 0, delta: { role: "assistant" }, finish_reason: null }] },
  { id: "chatcmpl-2", object: "chat.completion.chunk", created: 1, model: "gemini-3-pro", choices: [{ index: 0, delta: { content: "Hello there" }, finish_reason: null }] },
  { id: "chatcmpl-2", object: "chat.completion.chunk", created: 1, model: "gemini-3-pro", choices: [{ index: 0, delta: {}, finish_reason: "stop" }] },
]);

// ---------------------------------------------------------------- Kiro upstream
record("kiro->openai events text+reasoning+tool+usage", "kiro", "openai", [
  { _eventType: "assistantResponseEvent", assistantResponseEvent: { content: "Hel" } },
  { _eventType: "reasoningContentEvent", reasoningContentEvent: { text: "thinking" } },
  { _eventType: "assistantResponseEvent", assistantResponseEvent: { content: "lo" } },
  { _eventType: "toolUseEvent", toolUseEvent: { toolUseId: "tu_1", name: "read_file", input: { path: "a.js" } } },
  { _eventType: "usageEvent", usageEvent: { inputTokens: 10, outputTokens: 4 } },
  { _eventType: "messageStopEvent" },
]);

record("kiro->claude from openai-shaped chunks", "kiro", "claude", [
  { id: "chatcmpl-1", object: "chat.completion.chunk", created: 1, model: "claude-sonnet-4.5", choices: [{ index: 0, delta: { role: "assistant" }, finish_reason: null }] },
  { id: "chatcmpl-1", object: "chat.completion.chunk", created: 1, model: "claude-sonnet-4.5", choices: [{ index: 0, delta: { reasoning_content: "hmm" }, finish_reason: null }] },
  { id: "chatcmpl-1", object: "chat.completion.chunk", created: 1, model: "claude-sonnet-4.5", choices: [{ index: 0, delta: { content: "Hi" }, finish_reason: null }] },
  { id: "chatcmpl-1", object: "chat.completion.chunk", created: 1, model: "claude-sonnet-4.5", choices: [{ index: 0, delta: {}, finish_reason: "stop" }], usage: { prompt_tokens: 10, completion_tokens: 4, total_tokens: 14 } },
]);

// ---------------------------------------------------------------- Responses API
// The OpenAI → Responses direction is deliberately NOT recorded: the JS
// translator reads `state.msgItemAdded` and friends, which `initState(upstream)`
// only creates for an `openai-responses` upstream. Production never builds that
// state for an OpenAI-chat upstream (see `open-sse/utils/stream.js`), so there is
// no shipped behaviour to diff against.

record("responses->openai text deltas + completed", "openai-responses", "openai", [
  { type: "response.output_text.delta", delta: "Hel" },
  { type: "response.output_text.delta", delta: "lo" },
  { type: "response.output_text.done" },
  {
    type: "response.completed",
    response: { usage: { input_tokens: 10, output_tokens: 4, total_tokens: 14, input_tokens_details: { cached_tokens: 2 } } },
  },
]);

mkdirSync(dirname(outFile), { recursive: true });
writeFileSync(outFile, `${JSON.stringify({ pinnedNowMs: PINNED_NOW_MS, cases: CASES }, null, 2)}\n`);
console.log(`Recorded ${CASES.length} response-translation cases -> ${outFile}`);
for (const c of CASES) {
  console.log(`  ${c.name}: ${c.expected.length} chunks (${c.upstream} -> ${c.client})`);
}
