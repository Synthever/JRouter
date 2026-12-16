// Helpers for "import the provider's live model list". Providers publish their
// catalogue next to the inference endpoint, so the URL is derived from the same
// transport base URL the chat call uses. Kept free of fetch/registry access so
// the rules are unit-testable without a server.

const INFERENCE_SUFFIXES = [/\/chat\/completions$/, /\/messages$/, /\/responses$/, /\/embeddings$/];
const API_ROOT = /\/(v1|v1beta|v2)$/;

/**
 * Model-list URL for a provider base URL.
 * Returns null unless the base URL is either a known inference endpoint or an
 * API root: guessing from an audio/search endpoint (`/v1/listen`, `/v4`) would
 * call an unrelated route and 404 or, worse, import another service's catalogue.
 * Templated hosts (`{region}`) are refused for the same reason.
 * @param {string} baseUrl
 * @returns {string|null}
 */
export function deriveModelsUrl(baseUrl) {
  if (typeof baseUrl !== "string") return null;
  const trimmed = baseUrl.trim().replace(/\/+$/, "");
  if (!/^https?:\/\//i.test(trimmed) || trimmed.includes("{")) return null;
  const isInferenceEndpoint = INFERENCE_SUFFIXES.some((suffix) => suffix.test(trimmed));
  let base = trimmed;
  for (const suffix of INFERENCE_SUFFIXES) base = base.replace(suffix, "");
  if (!base) return null;
  // Some registries already point at the list endpoint (Gemini's /v1beta/models).
  if (/\/models$/.test(base)) return base;
  if (!isInferenceEndpoint && !API_ROOT.test(base)) return null;
  return `${base}/models`;
}

/**
 * Normalize any of the catalogue shapes JRouter meets upstream into
 * `[{ id, name }]`. OpenAI-style payloads carry `data[]`, Anthropic the same,
 * Gemini nests under `models[]` and prefixes ids with `models/`.
 * @param {unknown} payload
 * @returns {Array<{id: string, name?: string}>}
 */
export function normalizeModelEntries(payload) {
  const raw = Array.isArray(payload)
    ? payload
    : payload?.data || payload?.models || payload?.results || [];
  if (!Array.isArray(raw)) return [];

  const out = [];
  const seen = new Set();
  for (const entry of raw) {
    const source = typeof entry === "string" ? { id: entry } : entry;
    const rawId = source?.id || source?.model || source?.name;
    if (typeof rawId !== "string") continue;
    const id = rawId.trim().replace(/^models\//, "");
    if (!id || seen.has(id)) continue;
    seen.add(id);
    const name = source?.display_name || source?.displayName || source?.name;
    out.push(name && name !== rawId ? { id, name } : { id });
  }
  return out;
}

/**
 * Whether the provider speaks the Anthropic wire shape, which needs
 * `x-api-key` + `anthropic-version` instead of a bearer token.
 * @param {string} baseUrl
 */
export function isAnthropicWire(baseUrl) {
  return typeof baseUrl === "string" && /\/messages(\/|$)/.test(baseUrl);
}
