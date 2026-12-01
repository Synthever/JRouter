import { FORMATS } from "./formats.js";
import { ensureToolCallIds, fixMissingToolResponses } from "./concerns/toolCall.js";
import { prepareClaudeRequest, ensureTrailingUserTurn } from "./formats/claude.js";
import { cloakClaudeTools, decloakStreamChunk } from "../utils/claudeCloaking.js";
import { restoreToolNames } from "../utils/opencodeFingerprint.js";
import { filterToOpenAIFormat } from "./formats/openai.js";
import { normalizeThinkingConfig } from "../services/provider.js";
import { applyThinking, captureThinking, parseSuffix } from "./concerns/thinkingUnified.js";
import { captureSessionId, resolveContinuationId, resolveSessionIdentity } from "../utils/sessionManager.js";
import { getGeminiThoughtSignatureSync } from "../services/thoughtSignatureStore.js";
import { AntigravityExecutor } from "../executors/antigravity.js";
import { PROVIDERS } from "../providers/index.js";
import { ROLE, GEMINI_ROLE } from "./schema/roles.js";

import { register, requestRegistry, responseRegistry } from "./registry.js";
export { register };

// No-op: translators self-register via the static imports at the bottom of this file.
function ensureInitialized() {}

// Strip specific content types from messages (explicit opt-in via strip[] in PROVIDER_MODELS)
function stripContentTypes(body, stripList = []) {
  if (!stripList.length || !body.messages || !Array.isArray(body.messages)) return;
  const imageTypes = new Set(["image_url", "image"]);
  const audioTypes = new Set(["audio_url", "input_audio"]);
  const shouldStrip = (type) => {
    if (imageTypes.has(type)) return stripList.includes("image");
    if (audioTypes.has(type)) return stripList.includes("audio");
    return false;
  };
  for (const msg of body.messages) {
    if (!Array.isArray(msg.content)) continue;
    msg.content = msg.content.filter(part => !shouldStrip(part.type));
    if (msg.content.length === 0) msg.content = "";
  }
}

// Role the client's conversation actually ended on, in the source format's own
// shape — not every source uses messages[] (Gemini/Antigravity: contents[],
// Responses/Codex: input[]). Only an explicit trailing model/assistant turn is
// real prefill and must reach ensureTrailingUserTurn as ROLE.ASSISTANT; every
// other tail (including no role, e.g. a function output) stays undefined so
// the emptied-turn fix still applies.
function detectClientLastRole(body) {
  if (Array.isArray(body?.messages)) return body.messages[body.messages.length - 1]?.role;
  const items = Array.isArray(body?.contents) ? body.contents : Array.isArray(body?.input) ? body.input : null;
  if (!items) return undefined;
  const role = items[items.length - 1]?.role;
  return role === ROLE.ASSISTANT || role === GEMINI_ROLE.MODEL ? ROLE.ASSISTANT : undefined;
}

const HOT_SOURCES = new Set([FORMATS.OPENAI, FORMATS.CLAUDE]);
const HOT_TARGETS = new Set([
  FORMATS.OPENAI,
  FORMATS.CLAUDE,
  FORMATS.GEMINI,
  FORMATS.GEMINI_CLI,
  FORMATS.ANTIGRAVITY,
  FORMATS.VERTEX,
  FORMATS.KIRO,
]);
const GEMINI_THOUGHT_SIG_TARGETS = new Set([
  FORMATS.GEMINI,
  FORMATS.GEMINI_CLI,
  FORMATS.ANTIGRAVITY,
  FORMATS.VERTEX,
]);

let _inHotTranslate = false;
let _cachedTranslatorRs = undefined;

function isRustTranslatorEnabled() {
  return (
    typeof process !== "undefined" &&
    process.env?.RUST_ANYTHING_MODE !== "old" &&
    process.env?.RUST_ANYTHING_UNIT_TRANSLATOR !== "original"
  );
}

function getRustTranslatorRs() {
  if (!isRustTranslatorEnabled()) return null;
  if (_cachedTranslatorRs !== undefined) return _cachedTranslatorRs;
  try {
    const p = globalThis.process;
    const m = p?.getBuiltinModule?.("node:module");
    const path = p?.getBuiltinModule?.("node:path");
    if (!m || !path) {
      _cachedTranslatorRs = null;
      return null;
    }
    const at = import.meta.dirname
      ? path.join(import.meta.dirname, "../../rust/translator-rs/index.cjs")
      : path.join(p.cwd(), "rust/translator-rs/index.cjs");
    _cachedTranslatorRs = m.createRequire(at)(at);
  } catch (e) {
    if (globalThis.process?.env?.RUST_ANYTHING_MODE === "new") throw e;
    _cachedTranslatorRs = null;
  }
  return _cachedTranslatorRs;
}

function readRuntimeCaps(provider, model, fallbackModel = null) {
  const cat = typeof globalThis !== "undefined" ? globalThis.__9rCatalogSource : null;
  const lim = typeof globalThis !== "undefined" ? globalThis.__9rLimitOverrideSource : null;
  if (!cat && !lim) return null;
  const pick = (fn) => {
    const primary = fn?.(provider, model) || null;
    if (primary || !fallbackModel || fallbackModel === model) return primary;
    return fn?.(provider, fallbackModel) || null;
  };
  const modalities = pick(cat?.getModalities?.bind(cat));
  const catalogLimits = pick(cat?.getLimits?.bind(cat));
  const manualLimits = pick(lim?.getLimits?.bind(lim));
  if (!modalities && !catalogLimits && !manualLimits) return null;
  return { modalities, catalogLimits, manualLimits };
}

function serializeHotCredentials(credentials) {
  if (!credentials || typeof credentials !== "object") return null;
  const out = {};
  if (typeof credentials.accessToken === "string") out.accessToken = credentials.accessToken;
  if (typeof credentials.apiKey === "string") out.apiKey = credentials.apiKey;
  if (credentials.rawHeaders && typeof credentials.rawHeaders === "object") out.rawHeaders = credentials.rawHeaders;
  if (typeof credentials.connectionId === "string") out.connectionId = credentials.connectionId;
  if (typeof credentials.projectId === "string") out.projectId = credentials.projectId;
  if (typeof credentials.email === "string") out.email = credentials.email;
  if (typeof credentials._clientSessionId === "string") out._clientSessionId = credentials._clientSessionId;
  if (credentials.providerSpecificData && typeof credentials.providerSpecificData === "object") {
    const psd = {};
    if (typeof credentials.providerSpecificData.authMethod === "string") {
      psd.authMethod = credentials.providerSpecificData.authMethod;
    }
    if (typeof credentials.providerSpecificData.profileArn === "string") {
      psd.profileArn = credentials.providerSpecificData.profileArn;
    }
    out.providerSpecificData = psd;
  }
  if (credentials.thoughtSignatures && typeof credentials.thoughtSignatures === "object") {
    out.thoughtSignatures = credentials.thoughtSignatures;
  }
  return out;
}

function collectThoughtSignatures(targetFormat, model, body, credentials, connectionId, resolvedSessionId = null) {
  if (!GEMINI_THOUGHT_SIG_TARGETS.has(targetFormat)) return null;
  if (!Array.isArray(body?.messages) || body.messages.length === 0) return null;

  const ids = new Set();
  for (const msg of body.messages) {
    if (!msg || typeof msg !== "object") continue;
    if (Array.isArray(msg.tool_calls)) {
      for (const tc of msg.tool_calls) {
        if (tc?.id) ids.add(tc.id);
      }
    }
    if (Array.isArray(msg.content)) {
      for (const block of msg.content) {
        if (block?.type === "tool_use" && block.id) ids.add(block.id);
      }
    }
  }
  if (ids.size === 0) return null;

  const sessionId = credentials
    ? (resolvedSessionId ?? credentials._clientSessionId ?? captureSessionId(body, credentials, connectionId, targetFormat))
    : null;

  let sigs = null;
  for (const id of ids) {
    const sig = getGeminiThoughtSignatureSync(id, sessionId, model);
    if (sig) {
      sigs ??= {};
      sigs[id] = sig;
    }
  }
  return sigs;
}

// Translate request: source -> openai -> target
export function translateRequest(sourceFormat, targetFormat, model, body, stream = true, credentials = null, provider = null, reqLogger = null, stripList = [], connectionId = null, clientTool = null) {
  ensureInitialized();

  const rs =
    !_inHotTranslate &&
    sourceFormat !== targetFormat &&
    HOT_SOURCES.has(sourceFormat) &&
    HOT_TARGETS.has(targetFormat) &&
    typeof model === "string" &&
    body &&
    typeof body === "object" &&
    !Array.isArray(body)
      ? getRustTranslatorRs()
      : null;

  if (rs?.translateRequestHot) {
    const cleanModel = parseSuffix(model).cleanModel;
    const runtimeCaps = readRuntimeCaps(provider, cleanModel);
    const modelRuntimeCaps = readRuntimeCaps(null, model, cleanModel);
    const resolvedSessionId = captureSessionId(body, credentials, connectionId, targetFormat);
    if (credentials) credentials._clientSessionId = resolvedSessionId;

    let resolvedKiroSessionId = null;
    if (targetFormat === FORMATS.KIRO) {
      const kiroIdentity = resolveSessionIdentity({
        headers: credentials?.rawHeaders,
        body,
        connectionId: credentials?.connectionId,
        scope: "kiro",
      });
      resolveContinuationId({
        sessionId: kiroIdentity.sessionId,
        connectionId: credentials?.connectionId,
        scope: "kiro",
        ephemeral: kiroIdentity.ephemeral,
      });
      resolvedKiroSessionId = kiroIdentity.sessionId;
    }

    const thoughtSignatures = collectThoughtSignatures(
      targetFormat,
      model,
      body,
      credentials,
      connectionId,
      resolvedSessionId
    );

    _inHotTranslate = true;
    let out;
    try {
      out = rs.translateRequestHot({
        sourceFormat,
        targetFormat,
        model,
        body,
        stream: stream ?? true,
        credentials: serializeHotCredentials(credentials),
        provider: provider ?? null,
        stripList: Array.isArray(stripList) ? stripList : [],
        connectionId: connectionId ?? null,
        runtimeCaps,
        modelRuntimeCaps,
        thoughtSignatures,
        captureOpenAIIntermediate: Boolean(reqLogger?.logOpenAIRequest),
        resolvedSessionId,
        resolvedKiroSessionId,
      });
    } finally {
      _inHotTranslate = false;
    }

    if (out) {
      if (out.clientSessionId != null && credentials) {
        credentials._clientSessionId = out.clientSessionId;
      }
      if (out.openaiIntermediate != null) {
        reqLogger?.logOpenAIRequest?.(out.openaiIntermediate);
      }
      if (out.body == null) {
        return null;
      }
      const res = out.body;
      if (out.kiroUpstreamModel != null && typeof res === "object") {
        Object.defineProperty(res, "_kiroUpstreamModel", {
          value: out.kiroUpstreamModel,
          enumerable: false,
        });
      }
      if (Array.isArray(out.toolNameEntries) && out.toolNameEntries.length > 0 && typeof res === "object") {
        res._toolNameMap = new Map(out.toolNameEntries);
      }
      return res;
    }
  }

  let result = body;
  // Role the client actually ended on, before any translator drops an emptied turn.
  const clientLastRole = detectClientLastRole(body);

  // Strip explicit content types (opt-in via strip[] in PROVIDER_MODELS entry)
  stripContentTypes(result, stripList);

  // Normalize thinking config: remove if lastMessage is not user
  normalizeThinkingConfig(result);

  // Always ensure tool_calls have id (some providers require it)
  ensureToolCallIds(result);
  
  // Kiro performs stricter source-aware reconciliation after session replay.
  // The generic helper inserts OpenAI `role: tool` messages, which a direct
  // Claude→Kiro translator cannot consume and which cannot repair partial
  // parallel tool results.
  if (targetFormat !== FORMATS.KIRO) {
    fixMissingToolResponses(result);
  }

  // Capture thinking intent from the original (pre-translation) body, before any
  // format conversion strips/renames the fields. Applied after translation.
  const thinkingIntent = captureThinking(result);

  // Capture session id from the original body (envelope still intact, e.g. antigravity request.sessionId)
  const clientSessionId = captureSessionId(result, credentials, connectionId, targetFormat);
  // Expose to downstream translators (gemini-cli/antigravity envelopes) that run after envelope is stripped
  if (credentials) credentials._clientSessionId = clientSessionId;

  // If same format, skip translation steps
  if (sourceFormat !== targetFormat) {
    // Direct route: if a translator is registered for this exact source:target
    // pair, use it instead of pivoting through OpenAI. This is lossless for
    // pairs like claude:kiro (avoids the claude->openai->kiro double-hop).
    const directFn = requestRegistry.get(`${sourceFormat}:${targetFormat}`);
    if (directFn) {
      result = directFn(model, result, stream, credentials);
    } else {
      // Step 1: source -> openai (if source is not openai)
      if (sourceFormat !== FORMATS.OPENAI) {
        const toOpenAI = requestRegistry.get(`${sourceFormat}:${FORMATS.OPENAI}`);
        if (toOpenAI) {
          result = toOpenAI(model, result, stream, credentials);
          // Log OpenAI intermediate format
          reqLogger?.logOpenAIRequest?.(result);
        }
      }

      // Step 2: openai -> target (if target is not openai)
      if (targetFormat !== FORMATS.OPENAI) {
        const fromOpenAI = requestRegistry.get(`${FORMATS.OPENAI}:${targetFormat}`);
        if (fromOpenAI) {
          result = fromOpenAI(model, result, stream, credentials);
        }
      }
    }
  }

  // Normalize thinking to the target provider-native format (config-driven, capability-aware).
  // Kiro's GenerateAssistantResponse request does not accept the generic top-level
  // `thinking` field; its translators map thinking intent to KAS-compatible
  // systemPrompt/additionalModelRequestFields instead.
  const kiroThinkingMappedByTranslator =
    targetFormat === FORMATS.KIRO &&
    (sourceFormat === FORMATS.OPENAI || sourceFormat === FORMATS.CLAUDE);
  if (!kiroThinkingMappedByTranslator) {
    applyThinking(targetFormat, model, result, provider, thinkingIntent);
  }

  // Always normalize to clean OpenAI format when target is OpenAI
  // This handles hybrid requests (e.g., OpenAI messages + Claude tools)
  if (targetFormat === FORMATS.OPENAI) {
    result = filterToOpenAIFormat(result, {
      preserveCacheControl: !!PROVIDERS[provider]?.quirks?.preserveCacheControl,
    });
  }

  // Final step: prepare request for Claude format endpoints
  if (targetFormat === FORMATS.CLAUDE) {
    const apiKey = credentials?.accessToken || credentials?.apiKey || null;
    result = prepareClaudeRequest(result, provider, apiKey, connectionId, credentials?.rawHeaders, clientSessionId);
    if (Array.isArray(result?.messages)) result.messages = ensureTrailingUserTurn(result.messages, clientLastRole);
  }

  // Claude cloaking: rename client tools with CLAUDE_TOOL_SUFFIX (anti-ban)
  // quirk: only providers flagged cloakToolsOnOAuth, and only with an OAuth token
  if (PROVIDERS[provider]?.quirks?.cloakToolsOnOAuth) {
    const apiKey = credentials?.accessToken || credentials?.apiKey || null;
    if (apiKey?.includes("sk-ant-oat")) {
      const { body: cloakedBody, toolNameMap } = cloakClaudeTools(result);
      result = cloakedBody;
      if (toolNameMap?.size > 0) {
        result._toolNameMap = toolNameMap;
      }
    }
  }

  // Antigravity cloaking disabled
  // if (provider === FORMATS.ANTIGRAVITY && body.userAgent !== FORMATS.ANTIGRAVITY) {
  //   const { cloakedBody, toolNameMap } = AntigravityExecutor.cloakTools(result);
  //   result = cloakedBody;
  //   if (toolNameMap?.size > 0) {
  //     result._toolNameMap = toolNameMap;
  //   }
  // }

  return result;
}

// Translate response chunk: target -> openai -> source
export function translateResponse(targetFormat, sourceFormat, chunk, state) {
  ensureInitialized();
  // If same format, return as-is — except the tool name may still be cloaked:
  // translateRequest() suffixes client tools for OAuth-cloaked Claude providers
  // even when no format conversion is needed, so streamed tool_use blocks must
  // be decloaked here or the client sees an unknown ("_ide"-suffixed) tool.
  if (sourceFormat === targetFormat) {
    return [restoreToolNames(decloakStreamChunk(chunk, state?.toolNameMap), state?.toolNameMap)];
  }

  let results = [chunk];
  let openaiResults = null; // Store OpenAI intermediate results

  // Direct route: if a response translator is registered for this exact
  // target:source pair, use it instead of pivoting through OpenAI. Mirrors the
  // request-side direct route (e.g. kiro:claude — KiroExecutor already emits
  // OpenAI-shaped chunks, so this converts them straight to Claude SSE).
  const directFn = responseRegistry.get(`${targetFormat}:${sourceFormat}`);
  if (directFn) {
    const converted = directFn(chunk, state);
    const directResults = converted ? (Array.isArray(converted) ? converted : [converted]) : [];
    return restoreToolNames(directResults, state?.toolNameMap);
  }

  // Step 1: target -> openai (if target is not openai)
  if (targetFormat !== FORMATS.OPENAI) {
    const toOpenAI = responseRegistry.get(`${targetFormat}:${FORMATS.OPENAI}`);
    if (toOpenAI) {
      results = [];
      const converted = toOpenAI(chunk, state);
      if (converted) {
        results = Array.isArray(converted) ? converted : [converted];
        openaiResults = results; // Store OpenAI intermediate
      }
    }
  }

  // Step 2: openai -> source (if source is not openai)
  if (sourceFormat !== FORMATS.OPENAI) {
    const fromOpenAI = responseRegistry.get(`${FORMATS.OPENAI}:${sourceFormat}`);
    if (fromOpenAI) {
      const finalResults = [];
      for (const r of results) {
        const converted = fromOpenAI(r, state);
        if (converted) {
          finalResults.push(...(Array.isArray(converted) ? converted : [converted]));
        }
      }
      results = finalResults;
    }
  }

  results = restoreToolNames(results, state?.toolNameMap);

  // Attach OpenAI intermediate results for logging
  if (openaiResults && sourceFormat !== FORMATS.OPENAI && targetFormat !== FORMATS.OPENAI) {
    results._openaiIntermediate = openaiResults;
  }

  return results;
}

// Check if translation needed
export function needsTranslation(sourceFormat, targetFormat) {
  return sourceFormat !== targetFormat;
}

// Initialize state for streaming response based on format
export function initState(sourceFormat) {
  // Base state for all formats
  const base = {
    messageId: null,
    model: null,
    textBlockStarted: false,
    thinkingBlockStarted: false,
    inThinkingBlock: false,
    currentBlockIndex: null,
    toolCalls: new Map(),
    finishReason: null,
    finishReasonSent: false,
    usage: null,
    contentBlockIndex: -1
  };

  // Add openai-responses specific fields
  if (sourceFormat === FORMATS.OPENAI_RESPONSES) {
    return {
      ...base,
      seq: 0,
      responseId: `resp_${Date.now()}`,
      created: Math.floor(Date.now() / 1000),
      started: false,
      msgTextBuf: {},
      msgItemAdded: {},
      msgContentAdded: {},
      msgItemDone: {},
      reasoningId: "",
      reasoningIndex: -1,
      reasoningBuf: "",
      reasoningPartAdded: false,
      reasoningDone: false,
      inThinking: false,
      funcArgsBuf: {},
      funcNames: {},
      funcCallIds: {},
      funcItemAdded: {},
      funcArgsDone: {},
      funcItemDone: {},
      customToolNames: new Set(),
      // Chat Completions usage for response.completed. Not state.usage: other translators in
      // the same pipeline overwrite that in their own shapes.
      responsesUsage: null,
      // finish_reason arrived before usage; response.completed waits for the usage chunk.
      completionPending: false,
      completedSent: false
    };
  }

  return base;
}

// Kept for backward compatibility; translators are already registered at import time.
export function initTranslators() {
  ensureInitialized();
}

// Static side-effect imports: each module calls register() at load (works in ESM + bundler).
import "./request/claude-to-openai.js";
import "./request/openai-to-claude.js";
import "./request/gemini-to-openai.js";
import "./request/openai-to-gemini.js";
import "./request/openai-to-vertex.js";
import "./request/antigravity-to-openai.js";
import "./request/openai-responses.js";
import "./request/openai-to-kiro.js";
import "./request/openai-to-cursor.js";
import "./request/openai-to-ollama.js";
import "./request/openai-to-commandcode.js";
import "./request/claude-to-kiro.js";
import "./response/claude-to-openai.js";
import "./response/openai-to-claude.js";
import "./response/gemini-to-openai.js";
import "./response/openai-to-antigravity.js";
import "./response/openai-responses.js";
import "./response/kiro-to-openai.js";
import "./response/cursor-to-openai.js";
import "./response/ollama-to-openai.js";
import "./response/commandcode-to-openai.js";
import "./response/kiro-to-claude.js";
