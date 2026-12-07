// 11128 is overloaded: the channel/WAF refusal ("request illegal" /
// "conversation id missing") is an account+IP block, so it must cool the
// connection down instead of being re-fired forever. The body-shape variant
// ("first message is not system prompt") is request-scoped and must not.
import { describe, it, expect } from "vitest";
import { checkFallbackError } from "open-sse/services/accountFallback.js";

describe("codebuddy-intl 11128 backoff", () => {
  it.each(["request illegal", "conversation id missing"])(
    "backs the connection off on %s",
    (text) => {
      const result = checkFallbackError(400, text, 0, "codebuddy-intl");
      expect(result.shouldFallback).toBe(true);
      expect(result.cooldownMs).toBeGreaterThan(0);
      expect(result.newBackoffLevel).toBe(1);
    },
  );

  it("parks a risk-restricted account for the full 30-minute cooldown", () => {
    const body = '{"code":11140,"msg":"request illegal","displayMsg":{"en":"Your account has been restricted due to unusual activity"}}';
    const result = checkFallbackError(403, body, 0, "codebuddy-intl");
    expect(result.shouldFallback).toBe(true);
    expect(result.cooldownMs).toBe(30 * 60 * 1000);
  });

  it("keeps the body-shape 11128 request-scoped", () => {
    const result = checkFallbackError(400, "first message is not system prompt", 0, "codebuddy-intl");
    expect(result).toMatchObject({ shouldFallback: false, cooldownMs: 0, requestScoped: true });
  });

  it("does not apply the rule to other providers", () => {
    const result = checkFallbackError(400, "request illegal", 0, "openai");
    expect(result).toMatchObject({ shouldFallback: false, cooldownMs: 0, requestScoped: true });
  });
});
