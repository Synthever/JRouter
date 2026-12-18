// Generic auth JSON transfer format for OAuth connections (export → import on
// another JRouter instance). Accepts three shapes:
//  - our export wrapper: { provider, name, email, accessToken, refreshToken, ... }
//  - a wrapped variant:  { provider, auth: { accessToken, ... }, connection: {...} }
//  - the Claude Code credentials file: { claudeAiOauth: { accessToken, ... } }
// Token fields accept camelCase or snake_case; expiry accepts ms, seconds or an
// ISO date string.
import { parseClaudeAuthJson, formatClaudeAuthJson } from "./claudeAuthImport";

function isPlainObject(value) {
  return !!value && typeof value === "object" && !Array.isArray(value);
}

function normalizeExpiry(expiresRaw) {
  let expiresMs = null;
  if (typeof expiresRaw === "number" && Number.isFinite(expiresRaw)) {
    expiresMs = expiresRaw > 1e12 ? expiresRaw : expiresRaw * 1000;
  } else if (typeof expiresRaw === "string" && expiresRaw.trim()) {
    const parsed = Date.parse(expiresRaw);
    if (Number.isFinite(parsed)) expiresMs = parsed;
  }
  if (expiresMs === null) return {};
  return {
    expiresAt: new Date(expiresMs).toISOString(),
    expiresIn: Math.max(0, Math.round((expiresMs - Date.now()) / 1000)),
  };
}

export function parseProviderAuthJson(input) {
  if (input === null || input === undefined) {
    throw new Error("Auth JSON is required");
  }

  let raw = input;
  if (typeof input === "string") {
    const text = input.trim();
    if (!text) throw new Error("Auth JSON is required");
    try {
      raw = JSON.parse(text);
    } catch {
      throw new Error("Auth JSON is not valid JSON");
    }
  }
  if (!isPlainObject(raw)) {
    throw new Error("Auth JSON must be an object");
  }

  // Accept { auth: {...}, connection: {...} } wrappers.
  const source = isPlainObject(raw.auth)
    ? { ...raw, ...(isPlainObject(raw.connection) ? raw.connection : {}), ...raw.auth }
    : raw;

  const provider = typeof source.provider === "string" && source.provider.trim() ? source.provider.trim() : null;
  const profile = {
    name: typeof source.name === "string" && source.name.trim() ? source.name.trim() : undefined,
    email: typeof source.email === "string" && source.email.trim() ? source.email.trim() : undefined,
    displayName:
      typeof source.displayName === "string" && source.displayName.trim() ? source.displayName.trim() : undefined,
  };
  const providerSpecificData = isPlainObject(source.providerSpecificData)
    ? source.providerSpecificData
    : isPlainObject(source.provider_specific_data)
      ? source.provider_specific_data
      : undefined;

  // Claude Code credentials file (claudeAiOauth wrapper) keeps its own parser.
  if (isPlainObject(source.claudeAiOauth)) {
    const tokens = parseClaudeAuthJson(source);
    return { provider: provider || "claude", authType: "oauth", tokens, profile, providerSpecificData };
  }

  const pick = (...keys) => {
    for (const key of keys) {
      if (source[key] !== undefined && source[key] !== null) return source[key];
    }
    return undefined;
  };
  const asString = (value) => (typeof value === "string" && value.trim() ? value.trim() : undefined);

  const accessToken = asString(pick("accessToken", "access_token"));
  if (!accessToken) {
    throw new Error("Auth JSON has no accessToken");
  }

  const scopesRaw = pick("scopes", "scope");
  const scope = Array.isArray(scopesRaw)
    ? scopesRaw.filter((entry) => typeof entry === "string" && entry.trim()).join(" ")
    : asString(scopesRaw);

  const tokens = { accessToken };
  const optional = {
    refreshToken: asString(pick("refreshToken", "refresh_token")),
    idToken: asString(pick("idToken", "id_token")),
    scope,
    tokenType: asString(pick("tokenType", "token_type")),
    projectId: asString(pick("projectId", "project_id")),
  };
  for (const [key, value] of Object.entries(optional)) {
    if (value) tokens[key] = value;
  }
  const expiry = normalizeExpiry(pick("expiresAt", "expires_at", "expires"));
  Object.assign(tokens, expiry);

  return { provider, authType: "oauth", tokens, profile, providerSpecificData };
}

// Builds the portable auth JSON for one stored connection. Claude keeps the
// Claude Code credentials shape; every other provider gets the flat transfer
// object that parseProviderAuthJson reads back.
export function formatProviderAuthJson(connection) {
  if (!isPlainObject(connection)) {
    throw new Error("Connection is required");
  }

  const authType = connection.authType || (connection.accessToken ? "oauth" : "apikey");
  if (authType === "oauth") {
    if (connection.provider === "claude") return formatClaudeAuthJson(connection);

    const accessToken = typeof connection.accessToken === "string" ? connection.accessToken.trim() : "";
    if (!accessToken) throw new Error("Connection has no accessToken");

    const out = { provider: connection.provider, authType: "oauth" };
    if (connection.name) out.name = connection.name;
    if (connection.email) out.email = connection.email;
    if (connection.displayName) out.displayName = connection.displayName;
    out.accessToken = accessToken;
    if (connection.refreshToken) out.refreshToken = connection.refreshToken;
    if (connection.idToken) out.idToken = connection.idToken;
    if (connection.expiresAt) out.expiresAt = connection.expiresAt;
    if (connection.scope) out.scope = connection.scope;
    if (connection.tokenType) out.tokenType = connection.tokenType;
    if (connection.projectId) out.projectId = connection.projectId;
    if (isPlainObject(connection.providerSpecificData) && Object.keys(connection.providerSpecificData).length > 0) {
      out.providerSpecificData = connection.providerSpecificData;
    }
    return out;
  }

  // API key / cookie connections export their single credential.
  const credential = typeof connection.apiKey === "string" ? connection.apiKey.trim() : "";
  if (!credential) throw new Error("Connection has no API key");
  const out = { provider: connection.provider, authType };
  if (connection.name) out.name = connection.name;
  out.apiKey = credential;
  return out;
}
