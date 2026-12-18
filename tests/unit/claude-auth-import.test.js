import { describe, it, expect } from "vitest";
import { parseClaudeAuthJson, formatClaudeAuthJson } from "@/lib/oauth/claudeAuthImport";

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

describe("formatClaudeAuthJson", () => {
  it("round-trips a stored connection through the Claude Code wrapper", () => {
    const expiresAt = "2026-12-31T00:00:00.000Z";
    const exported = formatClaudeAuthJson({
      accessToken: "***",
      refreshToken: "***",
      expiresAt,
      scope: "user:inference user:profile",
    });
    expect(exported).toEqual({
      claudeAiOauth: {
        accessToken: "***",
        refreshToken: "***",
        expiresAt: Date.parse(expiresAt),
        scopes: ["user:inference", "user:profile"],
      },
    });

    const reimported = parseClaudeAuthJson(JSON.stringify(exported));
    expect(reimported.accessToken).toBe("***");
    expect(reimported.refreshToken).toBe("***");
    expect(reimported.expiresAt).toBe(expiresAt);
    expect(reimported.scope).toBe("user:inference user:profile");
  });

  it("omits a missing refresh token and tolerates missing scope/expiry", () => {
    expect(formatClaudeAuthJson({ accessToken: "tok", refreshToken: null, scopes: [] })).toEqual({
      claudeAiOauth: { accessToken: "tok", scopes: [] },
    });
  });

  it("rejects a connection without an access token", () => {
    expect(() => formatClaudeAuthJson({ refreshToken: "ref" })).toThrow(/no accessToken/);
    expect(() => formatClaudeAuthJson(null)).toThrow(/no accessToken/);
  });
});
