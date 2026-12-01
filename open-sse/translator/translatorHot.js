// >>> rust-anything: translator-rs is on. `rust-anything disable ../../rust/translator-rs` removes this block.
// @ts-ignore
const __rustAnything_translator_rs = ((p) => p && p.env.RUST_ANYTHING_MODE !== 'old' && p.env.RUST_ANYTHING_UNIT_TRANSLATOR !== 'original' && (() => { try { const m = p.getBuiltinModule('node:module'); const path = p.getBuiltinModule('node:path'); const at = import.meta.dirname ? path.join(import.meta.dirname, "../../rust/translator-rs/index.cjs") : path.join(p.cwd(), "rust/translator-rs/index.cjs"); return m.createRequire(at)(at) } catch (e) { if (p.env.RUST_ANYTHING_MODE === 'new') throw e } })())(globalThis.process)
// @ts-ignore
if (__rustAnything_translator_rs) { stripThinkingSuffixHot = __rustAnything_translator_rs.stripThinkingSuffixHot; parseSuffixHot = __rustAnything_translator_rs.parseSuffixHot; extractThinkingHot = __rustAnything_translator_rs.extractThinkingHot; captureThinkingHot = __rustAnything_translator_rs.captureThinkingHot; applyThinkingHot = __rustAnything_translator_rs.applyThinkingHot; cleanJSONSchemaForAntigravityHot = __rustAnything_translator_rs.cleanJSONSchemaForAntigravityHot; clearKiroReplayCacheHot = __rustAnything_translator_rs.clearKiroReplayCacheHot; translateRequestHot = __rustAnything_translator_rs.translateRequestHot }
// <<< rust-anything: translator-rs
import crypto, { createHash } from "node:crypto";
import {
  applyThinking,
  captureThinking,
  extractThinking,
  parseSuffix,
  stripThinkingSuffix,
} from "./concerns/thinkingUnified.js";
import { cleanJSONSchemaForAntigravity } from "./formats/gemini.js";
import { clearKiroSessionReplayStore } from "../utils/kiroSessionReplay.js";
import { translateRequest } from "./index.js";

const HOT_SOURCES = new Set(["openai", "claude"]);
const HOT_TARGETS = new Set([
  "openai",
  "claude",
  "gemini",
  "gemini-cli",
  "antigravity",
  "vertex",
  "kiro",
]);

function cloneValue(value) {
  if (value === null || typeof value !== "object") return value;
  return structuredClone(value);
}

function withRuntimeCaps(runtimeCaps, modelRuntimeCaps, fn) {
  if (!runtimeCaps && !modelRuntimeCaps) return fn();
  const prevCatalog = globalThis.__9rCatalogSource;
  const prevLimit = globalThis.__9rLimitOverrideSource;

  const pickCaps = (provider) => {
    if (provider == null && modelRuntimeCaps) return modelRuntimeCaps;
    return runtimeCaps || modelRuntimeCaps || null;
  };

  globalThis.__9rCatalogSource = {
    getModalities(provider) {
      return pickCaps(provider)?.modalities || null;
    },
    getLimits(provider) {
      return pickCaps(provider)?.catalogLimits || null;
    },
  };
  globalThis.__9rLimitOverrideSource = {
    getLimits(provider) {
      return pickCaps(provider)?.manualLimits || null;
    },
  };

  try {
    return fn();
  } finally {
    if (prevCatalog === undefined) delete globalThis.__9rCatalogSource;
    else globalThis.__9rCatalogSource = prevCatalog;
    if (prevLimit === undefined) delete globalThis.__9rLimitOverrideSource;
    else globalThis.__9rLimitOverrideSource = prevLimit;
  }
}

function formatUuidFromSha(buf) {
  const b = Buffer.from(buf.subarray(0, 16));
  b[6] = (b[6] & 0x0f) | 0x40;
  b[8] = (b[8] & 0x3f) | 0x80;
  const h = b.toString("hex");
  return `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20, 32)}`;
}

function withEntropy(entropy, fn) {
  if (!entropy || typeof entropy !== "object") return fn();

  const { nowIso = null, uuidSeed = null, randomHex = null } = entropy;
  let uuidCounter = 0;
  let hexCounter = 0;
  const randomQueue = [];

  const nextUuid = () => {
    if (uuidSeed == null) return crypto.randomUUID();
    const digest = createHash("sha256")
      .update(`uuid:${uuidSeed}:${uuidCounter++}`)
      .digest();
    return formatUuidFromSha(digest);
  };

  const nextRandomHex = (len) => {
    if (typeof randomHex === "string" && randomHex.length > 0) {
      let out = "";
      while (out.length < len) out += randomHex;
      return out.slice(0, len);
    }
    if (uuidSeed == null) return crypto.randomBytes(Math.ceil(len / 2)).toString("hex").slice(0, len);
    let out = "";
    while (out.length < len) {
      out += createHash("sha256")
        .update(`hex:${uuidSeed}:${hexCounter++}`)
        .digest("hex");
    }
    return out.slice(0, len);
  };

  const OrigDate = globalThis.Date;
  const origMathRandom = Math.random;
  const origCryptoRandomUUID = crypto.randomUUID;
  const origCryptoRandomBytes = crypto.randomBytes;
  const hasOwnGlobalUuid = Object.prototype.hasOwnProperty.call(globalThis.crypto, "randomUUID");
  const origGlobalUuid = globalThis.crypto.randomUUID;

  if (typeof nowIso === "string" && nowIso.length > 0) {
    const fixedMs = OrigDate.parse(nowIso);
    class FixedDate extends OrigDate {
      constructor(...args) {
        if (args.length === 0) super(Number.isFinite(fixedMs) ? fixedMs : OrigDate.now());
        else super(...args);
      }
      static now() {
        return Number.isFinite(fixedMs) ? fixedMs : OrigDate.now();
      }
    }
    globalThis.Date = FixedDate;
  }

  if (uuidSeed != null || (typeof randomHex === "string" && randomHex.length > 0)) {
    crypto.randomUUID = nextUuid;
    crypto.randomBytes = (size) => Buffer.from(nextRandomHex(size * 2), "hex");
    Object.defineProperty(globalThis.crypto, "randomUUID", {
      value: nextUuid,
      writable: true,
      configurable: true,
    });
    Math.random = () => {
      if (randomQueue.length === 0) {
        const hex = nextRandomHex(4);
        const b0 = parseInt(hex.slice(0, 2), 16) || 0;
        const b1 = parseInt(hex.slice(2, 4), 16) || 0;
        randomQueue.push(((b0 % 5) + 0.1) / 5);
        randomQueue.push(((b1 % 5) + 0.1) / 5);
      }
      return randomQueue.shift();
    };
  }

  try {
    return fn();
  } finally {
    globalThis.Date = OrigDate;
    Math.random = origMathRandom;
    crypto.randomUUID = origCryptoRandomUUID;
    crypto.randomBytes = origCryptoRandomBytes;
    if (hasOwnGlobalUuid) {
      Object.defineProperty(globalThis.crypto, "randomUUID", {
        value: origGlobalUuid,
        writable: true,
        configurable: true,
      });
    } else {
      delete globalThis.crypto.randomUUID;
    }
  }
}

export function stripThinkingSuffixHot(model) {
  return stripThinkingSuffix(model);
}

export function parseSuffixHot(model) {
  return parseSuffix(model);
}

export function extractThinkingHot(body) {
  return extractThinking(body);
}

export function captureThinkingHot(body) {
  return captureThinking(body);
}

export function applyThinkingHot(
  targetFormat,
  model,
  body,
  provider = null,
  intent = undefined,
  runtimeCaps = null
) {
  const clonedBody = cloneValue(body);
  return withRuntimeCaps(runtimeCaps, null, () =>
    applyThinking(targetFormat, model, clonedBody, provider, intent)
  );
}

export function cleanJSONSchemaForAntigravityHot(schema) {
  const cloned = cloneValue(schema);
  return cleanJSONSchemaForAntigravity(cloned);
}

export function clearKiroReplayCacheHot() {
  clearKiroSessionReplayStore();
  return true;
}

export function translateRequestHot(input) {
  if (!input || typeof input !== "object") return null;
  const {
    sourceFormat,
    targetFormat,
    model,
    body,
    stream = true,
    credentials = null,
    provider = null,
    stripList = [],
    connectionId = null,
    runtimeCaps = null,
    modelRuntimeCaps = null,
    captureOpenAIIntermediate = false,
    entropy = null,
  } = input;

  if (!HOT_SOURCES.has(sourceFormat) || !HOT_TARGETS.has(targetFormat)) {
    return null;
  }

  const bodyClone = cloneValue(body);
  const credsClone = credentials ? cloneValue(credentials) : null;
  let openaiIntermediate = null;
  const reqLogger = captureOpenAIIntermediate
    ? {
        logOpenAIRequest(payload) {
          openaiIntermediate = cloneValue(payload);
        },
      }
    : null;

  const result = withEntropy(entropy, () =>
    withRuntimeCaps(runtimeCaps, modelRuntimeCaps, () =>
      translateRequest(
        sourceFormat,
        targetFormat,
        model,
        bodyClone,
        stream ?? true,
        credsClone,
        provider,
        reqLogger,
        Array.isArray(stripList) ? stripList : [],
        connectionId,
        null
      )
    )
  );

  const toolNameEntries =
    typeof result?._toolNameMap?.entries === "function"
      ? [...result._toolNameMap.entries()]
      : [];
  const kiroUpstreamModel =
    result && typeof result === "object" && "_kiroUpstreamModel" in result
      ? result._kiroUpstreamModel
      : null;

  let cleanBody = result;
  if (cleanBody && typeof cleanBody === "object" && "_toolNameMap" in cleanBody) {
    cleanBody = { ...cleanBody };
    delete cleanBody._toolNameMap;
  }

  return {
    body: cleanBody,
    clientSessionId: credsClone?._clientSessionId ?? null,
    toolNameEntries,
    kiroUpstreamModel,
    openaiIntermediate,
  };
}
