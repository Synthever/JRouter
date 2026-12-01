import { describe, it, expect, afterEach } from "vitest";
import "../../tests/translator/registerAll.js";
import { translateRequest } from "../../open-sse/translator/index.js";
import { FORMATS } from "../../open-sse/translator/formats.js";
import { applyThinking } from "../../open-sse/translator/concerns/thinkingUnified.js";
import { cleanJSONSchemaForAntigravity } from "../../open-sse/translator/formats/gemini.js";
import { clearKiroSessionReplayStore } from "../../open-sse/utils/kiroSessionReplay.js";
import { clearSessionStore } from "../../open-sse/utils/sessionManager.js";
import {
  setCatalogSource,
  setLimitOverrideSource,
} from "../../open-sse/providers/capabilities.js";

describe("rust-translator contracts", () => {
  afterEach(() => {
    setLimitOverrideSource(null);
    setCatalogSource(null);
    clearKiroSessionReplayStore();
  });

  it("Review Focus #1: applyThinking and cleanJSONSchemaForAntigravity mutate inputs in-place", () => {
    const body = {
      thinking: { type: "enabled", budget_tokens: 8192 },
      messages: [{ role: "user", content: "hello" }],
    };

    const returned = applyThinking("openai", "gpt-5.1", body);

    expect(returned).toBe(body);
    expect("thinking" in body).toBe(false);
    expect(body.thinking).toBeUndefined();
    expect(body.reasoning_effort).toBe("medium");

    const schema = {
      $schema: "http://json-schema.org/draft-07/schema#",
      type: "object",
      additionalProperties: false,
      properties: {
        name: { type: "string", minLength: 1 },
      },
      required: ["name", "missing"],
    };

    const cleaned = cleanJSONSchemaForAntigravity(schema);

    expect(cleaned).toBe(schema);
    expect("$schema" in schema).toBe(false);
    expect("additionalProperties" in schema).toBe(false);
    expect("minLength" in schema.properties.name).toBe(false);
    expect(schema.required).toEqual(["name"]);
  });

  it("Review Focus #2: runtime limit and catalog overrides affect applyThinking and translateRequest", () => {
    setLimitOverrideSource({
      getLimits: () => ({ contextWindow: 123456, maxOutput: 4321 }),
    });

    const geminiBody = {
      reasoning_effort: "high",
      generationConfig: { maxOutputTokens: 128 },
    };
    applyThinking("gemini", "gemini-2.5-flash", geminiBody, "gemini");
    expect(geminiBody.generationConfig.maxOutputTokens).toBe(4321);

    const claudeOut = translateRequest(
      FORMATS.OPENAI,
      FORMATS.CLAUDE,
      "claude-opus-4-6",
      {
        max_tokens: 50000,
        messages: [{ role: "user", content: "hi" }],
      },
      true,
      { apiKey: "sk-test" },
      "claude"
    );
    expect(claudeOut.max_tokens).toBe(4321);

    setLimitOverrideSource(null);
    setCatalogSource({
      getModalities: () => null,
      getLimits: () => ({ contextWindow: 200000, maxOutput: 5555 }),
    });

    const catalogOut = translateRequest(
      FORMATS.OPENAI,
      FORMATS.CLAUDE,
      "claude-opus-4-6",
      {
        max_tokens: 50000,
        messages: [{ role: "user", content: "hi" }],
      },
      true,
      { apiKey: "sk-test" },
      "claude"
    );
    expect(catalogOut.max_tokens).toBe(5555);
  });

  it("Review Focus #3: Kiro payloads preserve non-enumerable _kiroUpstreamModel and Map _toolNameMap", () => {
    const claudeOut = translateRequest(
      FORMATS.CLAUDE,
      FORMATS.KIRO,
      "claude-sonnet-4.5",
      {
        tools: [
          {
            name: "my.tool/search",
            description: "Search",
            input_schema: { type: "object", properties: {} },
          },
        ],
        messages: [{ role: "user", content: "hello" }],
      },
      true,
      { rawHeaders: { "x-session-id": "contract-kiro-props-1" }, connectionId: "conn-1" },
      "kiro"
    );

    expect(claudeOut._kiroUpstreamModel).toBe("claude-sonnet-4.5");
    expect(Object.getOwnPropertyDescriptor(claudeOut, "_kiroUpstreamModel")?.enumerable).toBe(false);
    expect(claudeOut._toolNameMap).toBeInstanceOf(Map);
    expect(claudeOut._toolNameMap.get("my_tool_search")).toBe("my.tool/search");

    const openaiOut = translateRequest(
      FORMATS.OPENAI,
      FORMATS.KIRO,
      "claude-sonnet-4.5",
      {
        tools: [
          {
            type: "function",
            function: {
              name: "my.tool/search",
              description: "Search",
              parameters: { type: "object", properties: {} },
            },
          },
        ],
        messages: [{ role: "user", content: "hello" }],
      },
      true,
      { rawHeaders: { "x-session-id": "contract-kiro-props-2" }, connectionId: "conn-2" },
      "kiro"
    );

    expect(openaiOut._kiroUpstreamModel).toBe("claude-sonnet-4.5");
    expect(Object.getOwnPropertyDescriptor(openaiOut, "_kiroUpstreamModel")?.enumerable).toBe(false);
    expect(openaiOut._toolNameMap).toBeInstanceOf(Map);
    expect(openaiOut._toolNameMap.get("my_tool_search")).toBe("my.tool/search");
  });

  it("Review Focus #4: clearKiroSessionReplayStore clears frozen replay state across Kiro translations", () => {
    const credentials = {
      rawHeaders: { "x-session-id": "contract-replay-sess-1" },
      connectionId: "conn-contract",
    };

    const turn1 = translateRequest(
      FORMATS.CLAUDE,
      FORMATS.KIRO,
      "claude-sonnet-4.5",
      {
        messages: [{ role: "user", content: "stale-msg0-before-clear" }],
      },
      true,
      credentials,
      "kiro"
    );
    expect(turn1.conversationState.currentMessage.userInputMessage.content).toContain(
      "stale-msg0-before-clear"
    );

    clearKiroSessionReplayStore();

    const turn2 = translateRequest(
      FORMATS.CLAUDE,
      FORMATS.KIRO,
      "claude-sonnet-4.5",
      {
        messages: [
          { role: "user", content: "fresh-msg0-after-clear" },
          { role: "assistant", content: "acknowledged" },
          { role: "user", content: "turn-2" },
        ],
      },
      true,
      credentials,
      "kiro"
    );

    const replayedHistoryContent =
      turn2.conversationState.history[0]?.userInputMessage?.content || "";
    expect(replayedHistoryContent).toContain("fresh-msg0-after-clear");
    expect(replayedHistoryContent).not.toContain("stale-msg0-before-clear");
  });

  it("Review Focus #5: undefined fields and unified sessionManager state stay consistent across Rust/JS", () => {
    const gemBody = {
      request: undefined,
      reasoning_effort: "high",
      messages: [{ role: "user", content: "hi" }],
    };
    applyThinking("gemini", "gemini-2.5-pro", gemBody, "gemini");
    expect(gemBody.request).toBeUndefined();
    expect(gemBody.generationConfig?.thinkingConfig?.thinkingBudget).toBe(24576);

    const schema = {
      type: "object",
      anyOf: undefined,
      properties: {
        name: { type: "string", minLength: undefined },
      },
      required: ["name"],
    };
    cleanJSONSchemaForAntigravity(schema);
    expect(schema.anyOf).toBeUndefined();
    expect(schema.properties.name.type).toBe("string");

    clearSessionStore();
    const credsCross = { connectionId: "conn-unified-1" };
    translateRequest(
      FORMATS.OPENAI,
      FORMATS.CLAUDE,
      "claude-sonnet-4.5",
      { messages: [{ role: "user", content: "hello" }] },
      true,
      credsCross,
      "claude",
      null,
      [],
      "conn-unified-1"
    );
    const credsPass = { connectionId: "conn-unified-1" };
    translateRequest(
      FORMATS.CLAUDE,
      FORMATS.CLAUDE,
      "claude-sonnet-4.5",
      { messages: [{ role: "user", content: "hello" }] },
      true,
      credsPass,
      "claude",
      null,
      [],
      "conn-unified-1"
    );
    expect(credsCross._clientSessionId).toBeTruthy();
    expect(credsPass._clientSessionId).toBe(credsCross._clientSessionId);

    clearSessionStore();
    const credsAfterClear = { connectionId: "conn-unified-1" };
    translateRequest(
      FORMATS.OPENAI,
      FORMATS.CLAUDE,
      "claude-sonnet-4.5",
      { messages: [{ role: "user", content: "hello" }] },
      true,
      credsAfterClear,
      "claude",
      null,
      [],
      "conn-unified-1"
    );
    expect(credsAfterClear._clientSessionId).not.toBe(credsCross._clientSessionId);
  });
});
