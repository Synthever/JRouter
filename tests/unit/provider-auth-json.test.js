import { describe, it, expect } from "vitest";
import { parseProviderAuthJson, formatProviderAuthJson } from "@/lib/oauth/providerAuthJson";

describe("formatProviderAuthJson", () => {
  it("builds the portable object for a non-claude OAuth connection", () => {
    const out = formatProviderAuthJson({
      provider: "codex",
      authType: "oauth",
      name: "Account 1",
      email: "a@example.com",
      accessToken: "tok-access",
      refreshToken: "tok-refresh",
      idToken: "tok-id",
      expiresAt: "2026-12-31T00:00:00.000Z",
      scope: "openid profile",
      providerSpecificData: { chatgptAccountId: "ws-1" },
    });
    expect(out).toEqual({
      provider: "codex",
      authType: "oauth",
      name: "Account 1",
      email: "a@example.com",
      accessToken: "tok-access",
      refreshToken: "tok-refresh",
      idToken: "tok-id",
      expiresAt: "2026-12-31T00:00:00.000Z",
      scope: "openid profile",
      providerSpecificData: { chatgptAccountId: "ws-1" },
    });
  });

  it("keeps the Claude Code credentials file for claude connections", () => {
    const out = formatProviderAuthJson({
      provider: "claude",
      authType: "oauth",
      accessToken: "tok",
      refreshToken: "ref",
      expiresAt: "2026-12-31T00:00:00.000Z",
      scope: "user:inference",
    });
    expect(out).toEqual({
      claudeAiOauth: {
        accessToken: "tok",
        refreshToken: "ref",
        expiresAt: Date.parse("2026-12-31T00:00:00.000Z"),
        scopes: ["user:inference"],
      },
    });
  });

  it("exports the API key for key connections", () => {
    expect(formatProviderAuthJson({ provider: "deepseek", authType: "apikey", name: "Key 1", apiKey: "sk-1" })).toEqual({
      provider: "deepseek",
      authType: "apikey",
      name: "Key 1",
      apiKey: "sk-1",
    });
  });

  it("rejects connections without credentials", () => {
    expect(() => formatProviderAuthJson({ provider: "codex", authType: "oauth" })).toThrow(/no accessToken/);
    expect(() => formatProviderAuthJson({ provider: "deepseek", authType: "apikey" })).toThrow(/no API key/);
  });
});

describe("parseProviderAuthJson", () => {
  it("round-trips a formatted OAuth connection", () => {
    const exported = formatProviderAuthJson({
      provider: "codex",
      authType: "oauth",
      name: "Account 1",
      email: "a@example.com",
      accessToken: "tok-access",
      refreshToken: "tok-refresh",
      idToken: "tok-id",
      expiresAt: "2026-12-31T00:00:00.000Z",
      scope: "openid profile",
      providerSpecificData: { chatgptAccountId: "ws-1" },
    });
    const parsed = parseProviderAuthJson(JSON.stringify(exported));
    expect(parsed.provider).toBe("codex");
    expect(parsed.authType).toBe("oauth");
    expect(parsed.tokens).toMatchObject({
      accessToken: "tok-access",
      refreshToken: "tok-refresh",
      idToken: "tok-id",
      expiresAt: "2026-12-31T00:00:00.000Z",
      scope: "openid profile",
    });
    expect(parsed.tokens.expiresIn).toBeGreaterThan(0);
    expect(parsed.profile).toEqual({ name: "Account 1", email: "a@example.com", displayName: undefined });
    expect(parsed.providerSpecificData).toEqual({ chatgptAccountId: "ws-1" });
  });

  it("accepts an { auth: {...}, connection: {...} } wrapper", () => {
    const parsed = parseProviderAuthJson({
      provider: "cursor",
      connection: { name: "Cursor 1", email: "c@example.com" },
      auth: { accessToken: "tok", refreshToken: "ref", expiresAt: 4_000_000_000 },
    });
    expect(parsed.provider).toBe("cursor");
    expect(parsed.tokens.accessToken).toBe("tok");
    expect(parsed.tokens.expiresAt).toBe(new Date(4_000_000_000 * 1000).toISOString());
    expect(parsed.profile.name).toBe("Cursor 1");
    expect(parsed.profile.email).toBe("c@example.com");
  });

  it("accepts the Claude Code credentials wrapper and labels it claude", () => {
    const parsed = parseProviderAuthJson({
      claudeAiOauth: { accessToken: "tok", refreshToken: "ref", expiresAt: 1797634335626, scopes: ["user:inference"] },
    });
    expect(parsed.provider).toBe("claude");
    expect(parsed.tokens.accessToken).toBe("tok");
    expect(parsed.tokens.scope).toBe("user:inference");
  });

  it("accepts snake_case and scopes arrays", () => {
    const parsed = parseProviderAuthJson({
      access_token: "tok",
      refresh_token: "ref",
      scopes: ["a", "b"],
      provider_specific_data: { chatgptAccountId: "ws-2" },
    });
    expect(parsed.provider).toBeNull();
    expect(parsed.tokens.refreshToken).toBe("ref");
    expect(parsed.tokens.scope).toBe("a b");
    expect(parsed.providerSpecificData).toEqual({ chatgptAccountId: "ws-2" });
  });

  it("rejects malformed input and missing tokens", () => {
    expect(() => parseProviderAuthJson("{ not json")).toThrow(/not valid JSON/);
    expect(() => parseProviderAuthJson("   ")).toThrow(/required/);
    expect(() => parseProviderAuthJson({ provider: "codex" })).toThrow(/no accessToken/);
    expect(() => parseProviderAuthJson([1, 2])).toThrow(/must be an object/);
  });
});
