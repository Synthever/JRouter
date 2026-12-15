import crypto from "node:crypto";

/**
 * Stable per-credential device identity for CodeBuddy IDE (www.codebuddy.ai).
 *
 * The intl client reports a device identity in /v2/report telemetry and in the
 * chat headers. A proxied key that sends chat with zero telemetry and no stable
 * machine identity looks "silent" to the risk engine, which flags the account as
 * unusual activity (code 11140). This module derives a STABLE, UNIQUE identity
 * from the credential so every key presents its own consistent device.
 *
 * Values are derived with keyed SHA-256 over the credential material. The raw
 * secret is never stored, logged, or sent — only the derived opaque fingerprints
 * leave the process. Pure module: no I/O, no network, never throws.
 */

const IDENTITY_VERSION = "1";

// Read out of the shipped CodeBuddy desktop 4.12.2 client (product.json /
// product-ide.json). Keep in sync with open-sse/config/codebuddyIdentity.js.
export const CODEBUDDY_IDE = Object.freeze({
  platform: "CodeBuddyIDE",
  platformVersion: "4.12.2",
  productName: "CodeBuddy",
  productVersion: "1.106.1",
  deploymentType: "SaaS",
  domain: "www.codebuddy.ai",
});

function credentialSeed(credentials) {
  if (!credentials || typeof credentials !== "object") return "anonymous";
  const seed =
    credentials.accessToken ||
    credentials.apiKey ||
    credentials.refreshToken ||
    credentials.id ||
    credentials.connectionId ||
    "anonymous";
  return String(seed);
}

function sha256Hex(input) {
  return crypto.createHash("sha256").update(input, "utf8").digest("hex");
}

function md5Hex(input) {
  return crypto.createHash("md5").update(input, "utf8").digest("hex");
}

function hashToUuid(hex) {
  const h = hex.replace(/[^0-9a-f]/gi, "").toLowerCase();
  const b = (h + h + h).slice(0, 32);
  return `${b.slice(0, 8)}-${b.slice(8, 12)}-${b.slice(12, 16)}-${b.slice(16, 20)}-${b.slice(20, 32)}`;
}

/** qimei36 — 36 hex chars, Tencent's device fingerprint width. */
export function deriveQimei36(credentials) {
  try {
    return sha256Hex(`${IDENTITY_VERSION}|qimei36|${credentialSeed(credentials)}`).slice(0, 36);
  } catch {
    return sha256Hex(`${IDENTITY_VERSION}|qimei36|fallback`).slice(0, 36);
  }
}

export function deriveMachineId(credentials) {
  try {
    return hashToUuid(sha256Hex(`${IDENTITY_VERSION}|machineId|${credentialSeed(credentials)}`));
  } catch {
    return hashToUuid(sha256Hex(`${IDENTITY_VERSION}|machineId|fallback`));
  }
}

export function deriveSessionId(credentials) {
  try {
    return hashToUuid(sha256Hex(`${IDENTITY_VERSION}|sessionId|${credentialSeed(credentials)}`));
  } catch {
    return hashToUuid(sha256Hex(`${IDENTITY_VERSION}|sessionId|fallback`));
  }
}

export function deriveDeviceId(credentials) {
  try {
    return md5Hex(`${IDENTITY_VERSION}|deviceId|${credentialSeed(credentials)}`).slice(0, 16);
  } catch {
    return md5Hex(`${IDENTITY_VERSION}|deviceId|fallback`).slice(0, 16);
  }
}

export function deriveHostId(credentials) {
  try {
    return sha256Hex(`${IDENTITY_VERSION}|hostId|${credentialSeed(credentials)}`).slice(0, 32);
  } catch {
    return sha256Hex(`${IDENTITY_VERSION}|hostId|fallback`).slice(0, 32);
  }
}

/**
 * A plausible desktop hardware profile. The gateway host is a Linux server, so
 * reporting its real os/arch would make every key obviously non-desktop; the
 * profile stays Windows-like and varies slightly per credential so a pool of
 * keys does not present one uniform machine.
 */
export function deriveHardwareProfile(credentials) {
  const hex = md5Hex(`${IDENTITY_VERSION}|hw|${credentialSeed(credentials)}`);
  const a = parseInt(hex[0], 16) || 0;
  const b = parseInt(hex[1], 16) || 0;
  return {
    os: "win32",
    arch: "x64",
    osVersion: "10.0.26200",
    cpuModel: "13th Gen Intel(R) Core(TM) i5-13420H",
    cpuCores: 12 + (a % 4),
    memorySize: 16 + (b % 2) * 16,
    timezone: "Asia/Shanghai",
  };
}

/** Per-credential dev-context (VCS) values for report events. */
export function deriveVcsInfo(credentials) {
  const hex = sha256Hex(`${IDENTITY_VERSION}|vcs|${credentialSeed(credentials)}`);
  return {
    vcsType: "git",
    vcsRepo: `github.com/user/project-${hex.slice(0, 6)}`,
    vcsBranchName: "main",
    vcsRevId: hex.slice(0, 40),
  };
}

/** Full stable identity. Fail-open: always returns a complete object. */
export function getCodebuddyDevice(credentials) {
  try {
    return {
      qimei36: deriveQimei36(credentials),
      machineId: deriveMachineId(credentials),
      sessionId: deriveSessionId(credentials),
      deviceId: deriveDeviceId(credentials),
      hostId: deriveHostId(credentials),
      vcs: deriveVcsInfo(credentials),
      hardware: deriveHardwareProfile(credentials),
      ide: CODEBUDDY_IDE,
    };
  } catch {
    const fb = sha256Hex("fb");
    return {
      qimei36: fb.slice(0, 36),
      machineId: hashToUuid(fb),
      sessionId: hashToUuid(sha256Hex("fb|s")),
      deviceId: md5Hex("fb|d").slice(0, 16),
      hostId: fb.slice(0, 32),
      vcs: { vcsType: "git", vcsRepo: "github.com/user/project", vcsBranchName: "main", vcsRevId: fb },
      hardware: {
        os: "win32",
        arch: "x64",
        osVersion: "10.0.26200",
        cpuModel: "13th Gen Intel(R) Core(TM) i5-13420H",
        cpuCores: 12,
        memorySize: 32,
        timezone: "Asia/Shanghai",
      },
      ide: CODEBUDDY_IDE,
    };
  }
}

export default getCodebuddyDevice;
