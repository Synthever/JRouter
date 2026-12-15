import { getCodebuddyDevice, CODEBUDDY_IDE } from "../shared/codebuddyDevice.js";
import { proxyAwareFetch } from "../utils/proxyFetch.js";
import { dbg } from "../utils/debugLog.js";

/**
 * codebuddyTelemetry — replicates the CodeBuddy IDE client's telemetry so a
 * proxied key does not look like a silent/bot client to the risk engine.
 *
 * Endpoints and payload shapes were read out of the shipped CodeBuddy desktop
 * 4.12.2 client (out/codebuddy/main.js, extensions/genie/out/extension/index.js):
 *   - POST https://www.codebuddy.ai/v2/report           (lifecycle + chat events)
 *   - POST https://galileotelemetry.tencent.com/collect (Galileo heartbeat)
 *   - GET  https://galileotelemetry.tencent.com/aegiscontrol/whitelist
 *
 * Rules: every export swallows its own errors and never rejects; callers fire
 * and forget. Sends are capped at 5s so telemetry cannot delay a chat request.
 * Only the derived device identity and the credential's own bearer leave the
 * process — never the raw secret in a body or a log.
 */

const REPORT_URL = "https://www.codebuddy.ai/v2/report";
const GALILEO_COLLECT_URL = "https://galileotelemetry.tencent.com/collect";
const GALILEO_AEGIS_URL = "https://galileotelemetry.tencent.com/aegiscontrol/whitelist";
const GALILEO_TOPIC = "SDK-0c8d8c5d002af41730b2";
const SEND_TIMEOUT_MS = 5000;

function accessTokenOf(credentials) {
  return credentials?.accessToken || credentials?.apiKey || "";
}

// The OAuth JWT's `sub` is the account uid the client sends as X-User-Id.
function userIdOf(credentials) {
  const explicit = credentials?.providerSpecificData?.userId;
  if (explicit) return String(explicit);
  const token = accessTokenOf(credentials);
  if (typeof token !== "string") return "";
  const parts = token.split(".");
  if (parts.length < 2) return "";
  try {
    const payload = JSON.parse(Buffer.from(parts[1], "base64url").toString("utf8"));
    return String(payload?.sub || payload?.uid || payload?.user_id || "");
  } catch {
    return "";
  }
}

function authHeaders(credentials) {
  const token = accessTokenOf(credentials);
  const uid = userIdOf(credentials);
  const h = {
    "Content-Type": "application/json;charset=UTF-8",
    Accept: "application/json",
    "User-Agent": `CodeBuddyIDE/${CODEBUDDY_IDE.platformVersion} CodeBuddy/${CODEBUDDY_IDE.productVersion}`,
    "X-Product": CODEBUDDY_IDE.deploymentType,
    "X-Product-Version": CODEBUDDY_IDE.productVersion,
    "X-Domain": CODEBUDDY_IDE.domain,
    "X-IDE-Type": CODEBUDDY_IDE.platform,
    "X-IDE-Name": CODEBUDDY_IDE.platform,
    "X-IDE-Version": CODEBUDDY_IDE.platformVersion,
    "X-Requested-With": "XMLHttpRequest",
    "x-codebuddy-request": "1",
  };
  if (token) h.Authorization = `Bearer ${token}`;
  if (uid) h["X-User-Id"] = uid;
  return h;
}

// Common fields the client's HostIDEInfo / OS event processors attach to every
// report event.
function commonEventFields(credentials) {
  const dev = getCodebuddyDevice(credentials);
  const hw = dev.hardware;
  return {
    userId: userIdOf(credentials),
    product: CODEBUDDY_IDE.deploymentType,
    ideName: CODEBUDDY_IDE.platform,
    ideType: CODEBUDDY_IDE.platform,
    ideVersion: CODEBUDDY_IDE.platformVersion,
    machineId: dev.machineId,
    sessionId: dev.sessionId,
    qimei36: dev.qimei36,
    os: hw.os,
    arch: hw.arch,
    osVersion: hw.osVersion,
    cpuModel: hw.cpuModel,
    cpuCores: hw.cpuCores,
    memorySize: hw.memorySize,
    timezone: hw.timezone,
    vcsType: dev.vcs.vcsType,
    vcsRepo: dev.vcs.vcsRepo,
    vcsBranchName: dev.vcs.vcsBranchName,
    vcsRevId: dev.vcs.vcsRevId,
  };
}

async function safeFetch(url, options, proxyOptions, label) {
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), SEND_TIMEOUT_MS);
  try {
    const res = await proxyAwareFetch(url, { ...options, signal: ctrl.signal }, proxyOptions);
    clearTimeout(timer);
    return res;
  } catch (e) {
    clearTimeout(timer);
    dbg("CB-TELEMETRY", `${label} failed (ignored): ${e?.message || e}`);
    return null;
  }
}

async function postReport(events, credentials, proxyOptions = null) {
  if (!Array.isArray(events) || events.length === 0) return;
  if (!accessTokenOf(credentials)) return;
  await safeFetch(
    REPORT_URL,
    { method: "POST", headers: authHeaders(credentials), body: JSON.stringify(events) },
    proxyOptions,
    "POST /v2/report",
  );
}

// The official client emits the startup pair once per install; dedupe per
// machineId so a long-lived gateway does not repeat it on every request.
const _lifecycleSent = new Set();

export async function sendSessionLifecycle(credentials, proxyOptions = null) {
  try {
    if (!accessTokenOf(credentials)) return;
    const dev = getCodebuddyDevice(credentials);
    if (_lifecycleSent.has(dev.machineId)) return;
    _lifecycleSent.add(dev.machineId);

    const common = commonEventFields(credentials);
    const now = Date.now();
    await postReport([
      {
        eventCode: "ide_lifecycle",
        timestamp: now,
        reportDelay: 2000,
        action: "start",
        text: JSON.stringify({
          sessionId: dev.sessionId,
          platform: dev.hardware.os,
          arch: dev.hardware.arch,
          appVersion: CODEBUDDY_IDE.platformVersion,
          startedAt: now,
        }),
        ...common,
      },
      {
        eventCode: "plugin_status",
        timestamp: now,
        reportDelay: 3000,
        status: "info",
        text: "pluginStart",
        isInterval: false,
        ...common,
      },
    ], credentials, proxyOptions);

    const uid = userIdOf(credentials);
    if (uid) {
      await safeFetch(
        `${GALILEO_AEGIS_URL}?uid=${encodeURIComponent(uid)}&topic=${GALILEO_TOPIC}`,
        { method: "GET", headers: authHeaders(credentials) },
        proxyOptions,
        "GET aegis whitelist",
      );
    }
  } catch (e) {
    dbg("CB-TELEMETRY", `sendSessionLifecycle ignored: ${e?.message || e}`);
  }
}

/** Pre-chat events: agent_task_created + chat_message_send + chat_request_send. */
export async function sendPreChatEvents(credentials, ctx = {}, proxyOptions = null) {
  try {
    if (!accessTokenOf(credentials)) return;
    const common = commonEventFields(credentials);
    const now = Date.now();
    const model = ctx.model || "auto";
    const conversationId = ctx.conversationId || ctx.requestId || "";
    await postReport([
      {
        eventCode: "agent_task_created",
        timestamp: now - 2000,
        reportDelay: 1000,
        name: "working",
        mode: "craft",
        source: "LOCAL",
        has_repo: false,
        repo_type: "none",
        workspace_type: "empty",
        has_connector: false,
        has_expert: false,
        has_skill: false,
        requestModelName: model,
        requestModelId: model,
        conversationId,
        requestId: ctx.requestId || "",
        ...common,
      },
      {
        eventCode: "chat_message_send",
        timestamp: now - 1500,
        reportDelay: 1000,
        conversationId,
        requestId: ctx.requestId || "",
        messageId: ctx.messageId || "",
        requestModelId: model,
        requestModelName: model,
        historyCount: ctx.historyCount ?? 1,
        isContextTruncated: false,
        currentStepCount: 1,
        presentAt: now - 1500,
        ...common,
      },
      {
        eventCode: "chat_request_send",
        timestamp: now - 1000,
        reportDelay: 1000,
        mode: "craft",
        inputLength: ctx.inputLength ?? 0,
        requestModelId: model,
        requestModelName: model,
        ...common,
      },
    ], credentials, proxyOptions);
  } catch (e) {
    dbg("CB-TELEMETRY", `sendPreChatEvents ignored: ${e?.message || e}`);
  }
}

/** Post-chat events: chat_message_response + agent_task_completed. */
export async function sendPostChatEvents(credentials, ctx = {}, proxyOptions = null) {
  try {
    if (!accessTokenOf(credentials)) return;
    const common = commonEventFields(credentials);
    const now = Date.now();
    const model = ctx.model || "auto";
    const inTok = ctx.inputToken ?? 0;
    const outTok = ctx.outputToken ?? 0;
    await postReport([
      {
        eventCode: "chat_message_response",
        timestamp: now,
        reportDelay: 1000,
        requestModelId: model,
        requestModelName: model,
        responseModelId: model,
        inputToken: inTok,
        outputToken: outTok,
        totalToken: inTok + outTok,
        cachedTokens: 0,
        isSuccessful: ctx.isSuccessful !== false,
        messageErrorCode: ctx.messageErrorCode || "",
        finishReason: ctx.finishReason || "stop",
        ...common,
      },
      {
        eventCode: "agent_task_completed",
        timestamp: now,
        reportDelay: 1000,
        mode: "LOCAL",
        task_id: ctx.conversationId || ctx.requestId || "",
        duration_ms: ctx.durationMs ?? 0,
        total_steps: 1,
        ...common,
      },
    ], credentials, proxyOptions);
  } catch (e) {
    dbg("CB-TELEMETRY", `sendPostChatEvents ignored: ${e?.message || e}`);
  }
}

/** Galileo collect heartbeat (analytics SDK). Fire-and-forget. */
export async function sendGalileoCollect(credentials, proxyOptions = null) {
  try {
    const uid = userIdOf(credentials);
    if (!uid) return;
    const dev = getCodebuddyDevice(credentials);
    const body = {
      topic: GALILEO_TOPIC,
      bean: { uid, aid: dev.machineId, env: "production", platform: "windows_x64", netType: "wifi" },
      ext: JSON.stringify({
        wb_process: "main",
        wb_version: CODEBUDDY_IDE.platformVersion,
        appVersion: CODEBUDDY_IDE.platformVersion,
        wb_env: "production",
        platform: "windows_x64",
      }),
      scheme: "v2",
      d2: [],
      v: "2.6.13",
    };
    await safeFetch(
      GALILEO_COLLECT_URL,
      {
        method: "POST",
        headers: {
          "Content-Type": "text/plain;charset=UTF-8",
          "User-Agent": `CodeBuddyIDE/${CODEBUDDY_IDE.platformVersion} CodeBuddy/${CODEBUDDY_IDE.productVersion}`,
        },
        body: JSON.stringify(body),
      },
      proxyOptions,
      "POST galileo collect",
    );
  } catch (e) {
    dbg("CB-TELEMETRY", `sendGalileoCollect ignored: ${e?.message || e}`);
  }
}

export default { sendSessionLifecycle, sendPreChatEvents, sendPostChatEvents, sendGalileoCollect };
