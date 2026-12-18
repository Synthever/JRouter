// Normalizes a pasted Claude Code auth JSON (for example ~/.claude/.credentials.json)
// into the token fields a `claude` provider connection stores. Accepts the
// `{ claudeAiOauth: {...} }` wrapper and a flat token object, camelCase or
// snake_case.
export function parseClaudeAuthJson(input) {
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
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw new Error("Auth JSON must be an object");
  }

  const oauth =
    raw.claudeAiOauth && typeof raw.claudeAiOauth === "object" && !Array.isArray(raw.claudeAiOauth)
      ? raw.claudeAiOauth
      : raw;

  const pick = (...keys) => {
    for (const key of keys) {
      if (oauth[key] !== undefined && oauth[key] !== null) return oauth[key];
    }
    return undefined;
  };

  const accessTokenRaw = pick("accessToken", "access_token");
  const accessToken = typeof accessTokenRaw === "string" ? accessTokenRaw.trim() : "";
  if (!accessToken) {
    throw new Error("Auth JSON has no accessToken");
  }

  const refreshTokenRaw = pick("refreshToken", "refresh_token");
  const refreshToken =
    typeof refreshTokenRaw === "string" && refreshTokenRaw.trim() ? refreshTokenRaw.trim() : null;

  const expiresRaw = pick("expiresAt", "expires_at");
  let expiresMs = null;
  if (typeof expiresRaw === "number" && Number.isFinite(expiresRaw)) {
    // Milliseconds since the epoch, or seconds when the value is too small to be ms.
    expiresMs = expiresRaw > 1e12 ? expiresRaw : expiresRaw * 1000;
  } else if (typeof expiresRaw === "string" && expiresRaw.trim()) {
    const parsed = Date.parse(expiresRaw);
    if (Number.isFinite(parsed)) expiresMs = parsed;
  }

  const scopesRaw = pick("scopes", "scope");
  const scope = Array.isArray(scopesRaw)
    ? scopesRaw.filter((entry) => typeof entry === "string" && entry.trim()).join(" ")
    : typeof scopesRaw === "string"
      ? scopesRaw.trim()
      : "";

  const result = { accessToken, refreshToken };
  if (expiresMs !== null) {
    result.expiresAt = new Date(expiresMs).toISOString();
    result.expiresIn = Math.max(0, Math.round((expiresMs - Date.now()) / 1000));
  }
  if (scope) result.scope = scope;
  return result;
}

// Builds the Claude Code credentials file (~/.claude/.credentials.json) from a
// stored `claude` connection, so an exported key can be imported elsewhere with
// parseClaudeAuthJson (or dropped straight into Claude Code).
export function formatClaudeAuthJson(connection) {
  const accessTokenRaw = connection?.accessToken;
  const accessToken = typeof accessTokenRaw === "string" ? accessTokenRaw.trim() : "";
  if (!accessToken) {
    throw new Error("Connection has no accessToken");
  }

  const refreshTokenRaw = connection?.refreshToken;
  const refreshToken =
    typeof refreshTokenRaw === "string" && refreshTokenRaw.trim() ? refreshTokenRaw.trim() : null;

  let expiresMs = null;
  const expiresRaw = connection?.expiresAt;
  if (typeof expiresRaw === "number" && Number.isFinite(expiresRaw)) {
    expiresMs = expiresRaw > 1e12 ? expiresRaw : expiresRaw * 1000;
  } else if (typeof expiresRaw === "string" && expiresRaw.trim()) {
    const parsed = Date.parse(expiresRaw);
    if (Number.isFinite(parsed)) expiresMs = parsed;
  }

  const scopesRaw = connection?.scopes ?? connection?.scope;
  const scopes = Array.isArray(scopesRaw)
    ? scopesRaw.filter((entry) => typeof entry === "string" && entry.trim())
    : typeof scopesRaw === "string"
      ? scopesRaw.split(/\s+/).filter(Boolean)
      : [];

  const oauth = { accessToken };
  if (refreshToken) oauth.refreshToken = refreshToken;
  if (expiresMs !== null) oauth.expiresAt = expiresMs;
  oauth.scopes = scopes;
  return { claudeAiOauth: oauth };
}
