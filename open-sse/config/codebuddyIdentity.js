// Outbound identity for the CodeBuddy desktop client (www.codebuddy.ai).
//
// Every value here was read out of the shipped 4.12.2 client bundle, not guessed:
//   Contents/Resources/app/product.json      -> nameShort "CodeBuddy", version "1.106.1",
//                                               genieVersion "4.12.2"
//   Contents/Resources/app/product-ide.json  -> platform "CodeBuddyIDE"
//   out/codebuddy/main.js                    -> buildUserAgent(), deploymentType "SaaS"
//   extensions/genie/out/extension/index.js  -> the header set and its values
//
// Why this matters: the gateway's risk engine scores client identity, and identity is
// these headers. The previous values (User-Agent "IDE/2.108.1", X-IDE-Type "IDE") are
// sent by no shipped client, which makes every request trivially distinguishable from a
// real IDE. That is a plausible trigger for 11140 "account restricted due to unusual
// activity" — the failure mode this file exists to remove.
//
// Updating: the release artifact is the only source. Download
// https://download.codebuddy.ai/aiide/darwin-arm64/CodeBuddy-darwin-arm64-<ver>-<commit>.zip
// and read product.json / product-ide.json out of it. The /v2/update endpoint also
// returns the current build: GET /v2/update?platform=ide-win32-x64-user&version=1.0.0.
export const CODEBUDDY_CLIENT = Object.freeze({
  platform: "CodeBuddyIDE",
  // genieVersion is the value the client injects as data-product-version.
  platformVersion: "4.12.2",
  productName: "CodeBuddy",
  // product.json's `version` is the VS Code base, and that is what the client's
  // UserAgentHttpInterceptor puts in the product segment.
  productVersion: "1.106.1",
  deploymentType: "SaaS",
  domain: "www.codebuddy.ai",
});

/**
 * Mirrors the client's UserAgentHttpInterceptor.buildUserAgent():
 *   productName is unshifted first, then platform — so platform lands at the front.
 * Result: `CodeBuddyIDE/4.12.2 CodeBuddy/1.106.1`
 */
export function codeBuddyUserAgent(extension = "") {
  const parts = [];
  if (CODEBUDDY_CLIENT.productName) {
    parts.unshift(`${CODEBUDDY_CLIENT.productName}/${CODEBUDDY_CLIENT.productVersion || "unknown"}`);
  }
  if (CODEBUDDY_CLIENT.platform) {
    parts.unshift(`${CODEBUDDY_CLIENT.platform}/${CODEBUDDY_CLIENT.platformVersion || "unknown"}`);
  }
  if (extension) parts.push(extension);
  return parts.join(" ");
}
