import { describe, it, expect } from "vitest";
import { parseClaudeAuthJson } from "@/lib/oauth/claudeAuthImport";

describe("parseClaudeAuthJson", () => {
  it("normalizes the Claude Code credentials wrapper", () => {
    const expiresAt = Date.now() + 60_000;
    const parsed = parseClaudeAuthJson(
      JSON.stringify({
        claudeAiOauth: {
          accessToken: "sk-ant-oat01-abc",
          refreshToken: "sk-ant-ort01-def",
          expiresAt,
          scopes: ["user:inference", "user:profile"],
        },
      })
    );
    expect(parsed.accessToken).toBe("sk-ant-oat01-abc");
    expect(parsed.refreshToken).toBe("sk-ant-ort01-def");
    expect(parsed.expiresAt).toBe(new Date(expiresAt).toISOString());
    expect(parsed.expiresIn).toBeGreaterThan(50);
    expect(parsed.scope).toBe("user:inference user:profile");
  });

  it("accepts a flat snake_case payload and seconds-based expiry", () => {
    const parsed = parseClaudeAuthJson({
      access_token: "tok",
      refresh_token: "ref",
      expires_at: 4_000_000_000,
      scope: "user:inference",
    });
    expect(parsed.accessToken).toBe("tok");
    expect(parsed.refreshToken).toBe("ref");
    expect(parsed.expiresAt).toBe(new Date(4_000_000_000 * 1000).toISOString());
    expect(parsed.scope).toBe("user:inference");
  });

  it("tolerates a missing refresh token and empty scopes", () => {
    const parsed = parseClaudeAuthJson({
      claudeAiOauth: { accessToken: "tok", refreshToken: "", expiresAt: 1797634335626, scopes: [] },
    });
    expect(parsed).toEqual({
      accessToken: "tok",
      refreshToken: null,
      expiresAt: new Date(1797634335626).toISOString(),
      expiresIn: expect.any(Number),
    });
    expect(parsed.scope).toBeUndefined();
  });

  it("rejects missing token and malformed JSON", () => {
    expect(() => parseClaudeAuthJson("{ not json")).toThrow(/not valid JSON/);
    expect(() => parseClaudeAuthJson({ claudeAiOauth: {} })).toThrow(/no accessToken/);
    expect(() => parseClaudeAuthJson("   ")).toThrow(/required/);
  });
});
