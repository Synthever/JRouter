import { describe, expect, it } from "vitest";
import { deriveModelsUrl, isAnthropicWire, normalizeModelEntries } from "../../src/shared/utils/modelList.js";

describe("deriveModelsUrl", () => {
  it("rewrites an OpenAI-style inference URL to the model list", () => {
    expect(deriveModelsUrl("https://api.deepseek.com/v1/chat/completions")).toBe("https://api.deepseek.com/v1/models");
    expect(deriveModelsUrl("https://openrouter.ai/api/v1/chat/completions")).toBe("https://openrouter.ai/api/v1/models");
  });

  it("rewrites anthropic-style and responses-style endpoints", () => {
    expect(deriveModelsUrl("https://api.anthropic.com/v1/messages")).toBe("https://api.anthropic.com/v1/models");
    expect(deriveModelsUrl("https://api.openai.com/v1/responses")).toBe("https://api.openai.com/v1/models");
  });

  it("keeps a base URL that already points at the API root", () => {
    expect(deriveModelsUrl("https://api.example.com/v1")).toBe("https://api.example.com/v1/models");
    expect(deriveModelsUrl("https://api.example.com/v1/")).toBe("https://api.example.com/v1/models");
  });

  it("keeps a base URL that already points at the model list", () => {
    expect(deriveModelsUrl("https://generativelanguage.googleapis.com/v1beta/models"))
      .toBe("https://generativelanguage.googleapis.com/v1beta/models");
  });

  it("refuses to guess when the base URL is templated or missing", () => {
    expect(deriveModelsUrl("https://bedrock-runtime.{region}.amazonaws.com")).toBeNull();
    expect(deriveModelsUrl("")).toBeNull();
    expect(deriveModelsUrl(null)).toBeNull();
    expect(deriveModelsUrl("not a url")).toBeNull();
  });

  it("refuses non-inference endpoints instead of appending /models to them", () => {
    expect(deriveModelsUrl("https://api.deepgram.com/v1/listen")).toBeNull();
    expect(deriveModelsUrl("https://gitlab.com/api/v4")).toBeNull();
    expect(deriveModelsUrl("https://api.commandcode.ai/alpha/generate")).toBeNull();
  });
});

describe("normalizeModelEntries", () => {
  it("reads OpenAI and Anthropic envelopes", () => {
    expect(normalizeModelEntries({ data: [{ id: "gpt-4o" }, { id: "gpt-4o-mini", display_name: "4o mini" }] }))
      .toEqual([{ id: "gpt-4o" }, { id: "gpt-4o-mini", name: "4o mini" }]);
  });

  it("strips the Gemini models/ prefix and deduplicates", () => {
    expect(normalizeModelEntries({ models: [
      { name: "models/gemini-2.5-pro", displayName: "Gemini 2.5 Pro" },
      { name: "models/gemini-2.5-pro" },
      { id: "gemini-2.5-flash" },
    ] }))
      .toEqual([
        { id: "gemini-2.5-pro", name: "Gemini 2.5 Pro" },
        { id: "gemini-2.5-flash" },
      ]);
  });

  it("accepts a bare array of strings and drops junk", () => {
    expect(normalizeModelEntries([" mistral-large ", "", null, { nope: 1 }]))
      .toEqual([{ id: "mistral-large" }]);
  });

  it("returns an empty list for unknown payloads", () => {
    expect(normalizeModelEntries({ error: "unauthorized" })).toEqual([]);
    expect(normalizeModelEntries(null)).toEqual([]);
  });
});

describe("isAnthropicWire", () => {
  it("detects the messages endpoint", () => {
    expect(isAnthropicWire("https://api.anthropic.com/v1/messages")).toBe(true);
    expect(isAnthropicWire("https://api.example.com/v1/chat/completions")).toBe(false);
  });
});
