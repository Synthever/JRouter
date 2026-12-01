// >>> rust-anything: staticcapabilities-rs is on. `rust-anything disable ../../rust/staticcapabilities-rs` removes this block.
// @ts-ignore
const __rustAnything_staticcapabilities_rs = ((p) => p && p.env.RUST_ANYTHING_MODE !== 'old' && p.env.RUST_ANYTHING_UNIT_STATICCAPABILITIES !== 'original' && (() => { try { const m = p.getBuiltinModule('node:module'); const path = p.getBuiltinModule('node:path'); const at = import.meta.dirname ? path.join(import.meta.dirname, "../../rust/staticcapabilities-rs/index.cjs") : path.join(p.cwd(), "rust/staticcapabilities-rs/index.cjs"); return m.createRequire(at)(at) } catch (e) { if (p.env.RUST_ANYTHING_MODE === 'new') throw e } })())(globalThis.process)
// @ts-ignore
if (__rustAnything_staticcapabilities_rs) { resolveStaticCapabilities = __rustAnything_staticcapabilities_rs.resolveStaticCapabilities; matchThinkingPattern = __rustAnything_staticcapabilities_rs.matchThinkingPattern }
// <<< rust-anything: staticcapabilities-rs
// Coarse-grained pure static capability & thinking-pattern lookup.
// Designed so one call executes the full table + glob scan (and vision name
// heuristic) in Rust without per-pattern N-API crossings.

import {
  DEFAULT_CAPABILITIES,
  MODEL_CAPABILITIES,
  PROVIDER_CAPABILITIES,
  PATTERN_CAPABILITIES,
  COMMANDCODE_TEXT_ONLY,
  PATTERN_THINKING,
} from "./capabilitiesData.js";
import { matchPattern } from "./pricing.js";
import { looksLikeVisionModel } from "./visionPatterns.js";

function isCommandCodeTextOnly(model) {
  const key = String(model || "").toLowerCase();
  if (COMMANDCODE_TEXT_ONLY.has(key)) return true;
  for (const id of COMMANDCODE_TEXT_ONLY) {
    const base = id.includes("/") ? id.slice(id.lastIndexOf("/") + 1) : id;
    if (key === base || key.endsWith("/" + base)) return true;
  }
  return false;
}

export function resolveStaticCapabilities(provider, model) {
  if (!model) {
    return { caps: { ...DEFAULT_CAPABILITIES }, isProviderOverride: true };
  }

  const baseModel = model.includes("/") ? model.split("/").pop() : model;

  if (provider === "commandcode" || provider === "cmc") {
    const providerCaps = PROVIDER_CAPABILITIES.commandcode;
    if (providerCaps?.[model]) {
      return { caps: { ...DEFAULT_CAPABILITIES, ...providerCaps[model] }, isProviderOverride: true };
    }
    if (providerCaps?.[baseModel]) {
      return { caps: { ...DEFAULT_CAPABILITIES, ...providerCaps[baseModel] }, isProviderOverride: true };
    }
    return {
      caps: {
        ...DEFAULT_CAPABILITIES,
        reasoning: true,
        thinkingFormat: "commandcode",
        thinkingEffortSupported: true,
        vision: !isCommandCodeTextOnly(model),
        contextWindow: 1000000,
        maxOutput: 384000,
      },
      isProviderOverride: true,
    };
  }

  if (provider) {
    const providerCaps = PROVIDER_CAPABILITIES[provider];
    if (providerCaps?.[model]) {
      return { caps: { ...DEFAULT_CAPABILITIES, ...providerCaps[model] }, isProviderOverride: true };
    }
    if (providerCaps?.[baseModel]) {
      return { caps: { ...DEFAULT_CAPABILITIES, ...providerCaps[baseModel] }, isProviderOverride: true };
    }
  }

  let matched = null;
  if (MODEL_CAPABILITIES[baseModel]) {
    matched = MODEL_CAPABILITIES[baseModel];
  } else if (MODEL_CAPABILITIES[model]) {
    matched = MODEL_CAPABILITIES[model];
  } else {
    for (const { pattern, caps } of PATTERN_CAPABILITIES) {
      if (matchPattern(pattern, baseModel) || matchPattern(pattern, model)) {
        matched = caps;
        break;
      }
    }
  }

  const caps = { ...DEFAULT_CAPABILITIES, ...matched };
  if (!caps.vision && looksLikeVisionModel(model)) caps.vision = true;
  return { caps, isProviderOverride: false };
}

export function matchThinkingPattern(provider, model) {
  const hit = PATTERN_THINKING.find((entry) =>
    (!entry.provider || entry.provider === provider) && matchPattern(entry.pattern, model)
  );
  return hit ? hit.levels : null;
}
