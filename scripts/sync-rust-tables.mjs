import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import {
  DEFAULT_CAPABILITIES,
  MODEL_CAPABILITIES,
  PROVIDER_CAPABILITIES,
  PATTERN_CAPABILITIES,
  COMMANDCODE_TEXT_ONLY,
  PATTERN_THINKING,
} from "../open-sse/providers/capabilitiesData.js";
import { PROVIDERS } from "../open-sse/providers/index.js";
import { getProviderModels } from "../open-sse/config/providerModels.js";
import {
  KIRO_AGENTIC_SUFFIX,
  KIRO_THINKING_SUFFIX,
  KIRO_TOOL_NAME_MAX_LENGTH,
  KIRO_TOOL_DESCRIPTION_MAX_LENGTH,
  KIRO_TOOL_ID_MAX_LENGTH,
  KIRO_CODEWHISPERER_TARGET,
  KIRO_DEFAULT_PROFILE_ARNS,
  KIRO_DEFAULT_PROFILE_ARN,
  KIRO_THINKING_BUDGET_DEFAULT,
  KIRO_AGENTIC_SYSTEM_PROMPT,
} from "../open-sse/config/kiroConstants.js";
import {
  DEFAULT_THINKING_CLAUDE_SIGNATURE,
  DEFAULT_THINKING_AG_SIGNATURE,
  DEFAULT_THINKING_GEMINI_CLI_SIGNATURE,
  DEFAULT_THINKING_VERTEX_SIGNATURE,
  DEFAULT_THINKING_TEXT,
} from "../open-sse/config/defaultThinkingSignature.js";
import {
  CLAUDE_SYSTEM_PROMPT,
  CLAUDE_TOOL_SUFFIX,
  CC_DEFAULT_TOOLS,
} from "../open-sse/config/appConstants.js";
import { CLAUDE_CLI_VERSION } from "../open-sse/providers/shared.js";
import { cloakClaudeTools } from "../open-sse/utils/claudeCloaking.js";
import { EFFORT_LEVELS, LEVEL_TO_BUDGET } from "../open-sse/translator/concerns/thinking.js";

const __dirname = dirname(fileURLToPath(import.meta.url));
const outDir = resolve(__dirname, "../rust/jrouter-core/data");
mkdirSync(outDir, { recursive: true });

// 1. capabilities.json
const capabilitiesData = {
  DEFAULT_CAPABILITIES,
  MODEL_CAPABILITIES,
  PROVIDER_CAPABILITIES,
  PATTERN_CAPABILITIES,
  COMMANDCODE_TEXT_ONLY: [...COMMANDCODE_TEXT_ONLY],
  PATTERN_THINKING,
};

// 2. providers.json
const thinkingFormat = {};
const preserveCacheControl = {};
const cloakToolsOnOAuth = {};

for (const [id, p] of Object.entries(PROVIDERS)) {
  thinkingFormat[id] = p?.thinkingFormat ?? null;
  preserveCacheControl[id] = !!p?.quirks?.preserveCacheControl;
  cloakToolsOnOAuth[id] = !!p?.quirks?.cloakToolsOnOAuth;
}

const codexModelThinkingLevels = {};
for (const entry of getProviderModels("cx")) {
  if (entry?.id && Array.isArray(entry.thinkingLevels)) {
    codexModelThinkingLevels[entry.id] = entry.thinkingLevels;
  }
}

const providersData = {
  thinkingFormat,
  preserveCacheControl,
  cloakToolsOnOAuth,
  codexModelThinkingLevels,
};

// 3. constants.json
// Extract CC_DECOY_TOOLS directly from cloakClaudeTools so there is zero drift.
const probeCloak = cloakClaudeTools({
  tools: [{ name: "__probe", input_schema: { type: "object", properties: {} } }],
});
const CC_DECOY_TOOLS = (probeCloak.body?.tools || []).slice(1);

const constantsData = {
  DEFAULT_THINKING_CLAUDE_SIGNATURE,
  DEFAULT_THINKING_AG_SIGNATURE,
  DEFAULT_THINKING_GEMINI_CLI_SIGNATURE,
  DEFAULT_THINKING_VERTEX_SIGNATURE,
  DEFAULT_THINKING_TEXT,
  CLAUDE_SYSTEM_PROMPT,
  CLAUDE_TOOL_SUFFIX,
  CC_DEFAULT_TOOLS: [...CC_DEFAULT_TOOLS],
  CC_DECOY_TOOLS,
  CLAUDE_CLI_VERSION,
  EFFORT_LEVELS,
  LEVEL_TO_BUDGET,
  KIRO_CONSTANTS: {
    KIRO_AGENTIC_SUFFIX,
    KIRO_THINKING_SUFFIX,
    KIRO_TOOL_NAME_MAX_LENGTH,
    KIRO_TOOL_DESCRIPTION_MAX_LENGTH,
    KIRO_TOOL_ID_MAX_LENGTH,
    KIRO_CODEWHISPERER_TARGET,
    KIRO_DEFAULT_PROFILE_ARNS,
    KIRO_DEFAULT_PROFILE_ARN,
    KIRO_THINKING_BUDGET_DEFAULT,
    KIRO_AGENTIC_SYSTEM_PROMPT,
  },
};

writeFileSync(resolve(outDir, "capabilities.json"), `${JSON.stringify(capabilitiesData, null, 2)}\n`);
writeFileSync(resolve(outDir, "providers.json"), `${JSON.stringify(providersData, null, 2)}\n`);
writeFileSync(resolve(outDir, "constants.json"), `${JSON.stringify(constantsData, null, 2)}\n`);

// 4. gateway-catalog.json — static catalog tables the Axum /v1 gateway serves
//    `/v1/models` from. Kept separate from jrouter-core so the N-API crates do
//    not grow a dependency on the dashboard's provider registry.
{
  const { AI_PROVIDERS, ALIAS_TO_ID, ID_TO_ALIAS } = await import(
    "../src/shared/constants/providers.js"
  );
  const { PROVIDER_MODELS: GATEWAY_PROVIDER_MODELS } = await import(
    "../open-sse/config/providerModels.js"
  );
  const gatewayOut = resolve(__dirname, "../rust/jrouter-gateway/data");
  mkdirSync(gatewayOut, { recursive: true });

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
  for (const [alias, models] of Object.entries(GATEWAY_PROVIDER_MODELS)) {
    providerModels[alias] = models.map((m) => {
      const kind = m.kind || m.type;
      return kind ? { id: m.id, k: kind } : { id: m.id };
    });
  }

  writeFileSync(
    resolve(gatewayOut, "catalog.json"),
    `${JSON.stringify({ providers, aliasToId: ALIAS_TO_ID, idToAlias: ID_TO_ALIAS, providerModels })}\n`
  );
  console.log(`Synced gateway catalog to ${gatewayOut}`);
}

// 5. transports.json — provider transport (URL / headers / auth) for the Axum
//    gateway's native chat path. Only the OpenAI-format transport is emitted:
//    that is the slice the gateway serves itself, everything else stays with
//    the Next.js executors.
{
  const { PROVIDERS: GATEWAY_PROVIDERS } = await import("../open-sse/config/providers.js");
  const transports = {};
  const DEFAULT_AUTH = { combined: true, header: "Authorization", scheme: "bearer" };
  for (const [id, provider] of Object.entries(GATEWAY_PROVIDERS)) {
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
    transports[id] = {
      format: transport.format,
      url,
      headers: transport.headers || null,
      auth: transport.auth || DEFAULT_AUTH,
    };
  }
  const gatewayOut = resolve(__dirname, "../rust/jrouter-gateway/data");
  mkdirSync(gatewayOut, { recursive: true });
  writeFileSync(
    resolve(gatewayOut, "transports.json"),
    `${JSON.stringify({ transports }, null, 2)}\n`
  );
  console.log(`Synced ${Object.keys(transports).length} gateway transports to ${gatewayOut}`);
}

console.log(`Synced Rust static tables to ${outDir}`);
