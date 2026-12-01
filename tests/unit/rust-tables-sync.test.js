import { describe, it, expect } from "vitest";
import { readFileSync, existsSync } from "node:fs";
import {
  DEFAULT_CAPABILITIES,
  MODEL_CAPABILITIES,
  PROVIDER_CAPABILITIES,
  PATTERN_CAPABILITIES,
  COMMANDCODE_TEXT_ONLY,
  PATTERN_THINKING,
} from "../../open-sse/providers/capabilitiesData.js";
import { PROVIDERS } from "../../open-sse/providers/index.js";
import { getProviderModels } from "../../open-sse/config/providerModels.js";
import {
  DEFAULT_THINKING_AG_SIGNATURE,
  DEFAULT_THINKING_GEMINI_CLI_SIGNATURE,
  DEFAULT_THINKING_VERTEX_SIGNATURE,
} from "../../open-sse/config/defaultThinkingSignature.js";
import { CLAUDE_SYSTEM_PROMPT, CLAUDE_TOOL_SUFFIX } from "../../open-sse/config/appConstants.js";
import { CLAUDE_CLI_VERSION } from "../../open-sse/providers/shared.js";
import { KIRO_AGENTIC_SYSTEM_PROMPT } from "../../open-sse/config/kiroConstants.js";
import { AI_PROVIDERS, ALIAS_TO_ID, ID_TO_ALIAS } from "../../src/shared/constants/providers.js";
import { PROVIDERS } from "../../open-sse/providers/index.js";
import { PROVIDER_MODELS } from "../../open-sse/config/providerModels.js";

describe("rust table sync", () => {
  it("keeps jrouter-core embedded data in sync with JS tables", () => {
    const capsPath = new URL("../../rust/jrouter-core/data/capabilities.json", import.meta.url);
    const provPath = new URL("../../rust/jrouter-core/data/providers.json", import.meta.url);
    const constPath = new URL("../../rust/jrouter-core/data/constants.json", import.meta.url);
    expect(existsSync(capsPath)).toBe(true);
    expect(existsSync(provPath)).toBe(true);
    expect(existsSync(constPath)).toBe(true);

    const caps = JSON.parse(readFileSync(capsPath, "utf8"));
    const prov = JSON.parse(readFileSync(provPath, "utf8"));
    const constants = JSON.parse(readFileSync(constPath, "utf8"));

    expect(caps.DEFAULT_CAPABILITIES).toEqual(DEFAULT_CAPABILITIES);
    expect(caps.MODEL_CAPABILITIES).toEqual(MODEL_CAPABILITIES);
    expect(caps.PROVIDER_CAPABILITIES).toEqual(PROVIDER_CAPABILITIES);
    expect(caps.PATTERN_CAPABILITIES).toEqual(PATTERN_CAPABILITIES);
    expect(caps.COMMANDCODE_TEXT_ONLY).toEqual([...COMMANDCODE_TEXT_ONLY]);
    expect(caps.PATTERN_THINKING).toEqual(PATTERN_THINKING);

    expect(prov.thinkingFormat.openai).toBe(PROVIDERS.openai?.thinkingFormat ?? null);
    for (const [id, p] of Object.entries(PROVIDERS)) {
      expect(prov.thinkingFormat[id]).toBe(p.thinkingFormat ?? null);
      expect(prov.preserveCacheControl[id]).toBe(!!p.quirks?.preserveCacheControl);
      expect(prov.cloakToolsOnOAuth[id]).toBe(!!p.quirks?.cloakToolsOnOAuth);
    }
    const codexLevels = Object.fromEntries(
      getProviderModels("cx")
        .filter((m) => Array.isArray(m.thinkingLevels))
        .map((m) => [m.id, m.thinkingLevels])
    );
    expect(prov.codexModelThinkingLevels).toEqual(codexLevels);

    expect(constants.DEFAULT_THINKING_AG_SIGNATURE).toBe(DEFAULT_THINKING_AG_SIGNATURE);
    expect(constants.DEFAULT_THINKING_GEMINI_CLI_SIGNATURE).toBe(DEFAULT_THINKING_GEMINI_CLI_SIGNATURE);
    expect(constants.DEFAULT_THINKING_VERTEX_SIGNATURE).toBe(DEFAULT_THINKING_VERTEX_SIGNATURE);
    expect(constants.CLAUDE_SYSTEM_PROMPT).toBe(CLAUDE_SYSTEM_PROMPT);
    expect(constants.CLAUDE_TOOL_SUFFIX).toBe(CLAUDE_TOOL_SUFFIX);
    expect(constants.CLAUDE_CLI_VERSION).toBe(CLAUDE_CLI_VERSION);
    expect(constants.KIRO_CONSTANTS.KIRO_AGENTIC_SYSTEM_PROMPT).toBe(KIRO_AGENTIC_SYSTEM_PROMPT);
  });

  it("keeps the Axum gateway catalog in sync with the provider registries", () => {
    const catalogPath = new URL(
      "../../rust/jrouter-gateway/data/catalog.json",
      import.meta.url
    );
    expect(existsSync(catalogPath)).toBe(true);
    const committed = JSON.parse(readFileSync(catalogPath, "utf8"));

    const providers = {};
    for (const [id, p] of Object.entries(AI_PROVIDERS)) {
      providers[id] = {
        alias: p.alias ?? null,
        kinds:
          Array.isArray(p.serviceKinds) && p.serviceKinds.length > 0 ? p.serviceKinds : null,
        search: Boolean(p.searchConfig),
        fetch: Boolean(p.fetchConfig),
        noAuth: Boolean(p.noAuth),
        passthrough: Boolean(p.passthroughModels),
      };
    }
    const providerModels = {};
    for (const [alias, models] of Object.entries(PROVIDER_MODELS)) {
      providerModels[alias] = models.map((m) => {
        const kind = m.kind || m.type;
        return kind ? { id: m.id, k: kind } : { id: m.id };
      });
    }

    expect(committed.providers).toEqual(providers);
    expect(committed.providerModels).toEqual(providerModels);
    expect(committed.aliasToId).toEqual(ALIAS_TO_ID);
    expect(committed.idToAlias).toEqual(ID_TO_ALIAS);
  });

  it("keeps the gateway transport table in sync with the provider registry", () => {
    const transportsPath = new URL(
      "../../rust/jrouter-gateway/data/transports.json",
      import.meta.url
    );
    expect(existsSync(transportsPath)).toBe(true);
    const committed = JSON.parse(readFileSync(transportsPath, "utf8")).transports;

    const DEFAULT_AUTH = { combined: true, header: "Authorization", scheme: "bearer" };
    const expected = {};
    for (const [id, provider] of Object.entries(PROVIDERS)) {
      const candidates =
        Array.isArray(provider.transports) && provider.transports.length
          ? provider.transports
          : [provider];
      const transport = candidates.find((t) => t.format === "openai");
      if (!transport) continue;
      const url =
        transport.baseUrl ||
        (Array.isArray(transport.baseUrls) ? transport.baseUrls[0] : null);
      if (!url) continue;
      expected[id] = {
        format: transport.format,
        url,
        headers: transport.headers || null,
        auth: transport.auth || DEFAULT_AUTH,
      };
    }

    expect(committed).toEqual(expected);
  });
});
