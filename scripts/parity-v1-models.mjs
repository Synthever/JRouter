#!/usr/bin/env node
// Parity oracle for `GET /v1/models`.
//
// Captures the Next.js response and the Axum gateway response for the same
// credentials and diffs status, entry order and every field. Object key order is
// irrelevant (the comparison is structural); array order is not, because the
// published list order is part of the contract.
//
// Usage:
//   node scripts/parity-v1-models.mjs \
//     --gateway http://127.0.0.1:20140 \
//     --upstream http://127.0.0.1:20139 \
//     --key sk-... [--key sk-...] [--invalid-key nope]
import { setTimeout as delay } from "node:timers/promises";

const args = process.argv.slice(2);
const opts = { gateway: "http://127.0.0.1:20140", upstream: "http://127.0.0.1:20139", keys: [], invalidKeys: [] };
for (let i = 0; i < args.length; i++) {
  const a = args[i];
  if (a === "--gateway") opts.gateway = args[++i];
  else if (a === "--upstream") opts.upstream = args[++i];
  else if (a === "--key") opts.keys.push(args[++i]);
  else if (a === "--invalid-key") opts.invalidKeys.push(args[++i]);
  else if (a === "--help" || a === "-h") {
    console.log("node scripts/parity-v1-models.mjs [--gateway URL] [--upstream URL] [--key KEY]... [--invalid-key KEY]...");
    process.exit(0);
  } else {
    console.error(`Unknown argument: ${a}`);
    process.exit(2);
  }
}

async function fetchModels(base, key) {
  const headers = key ? { Authorization: `Bearer ${key}` } : {};
  const res = await fetch(`${base}/v1/models`, { headers });
  const text = await res.text();
  let json = null;
  try {
    json = JSON.parse(text);
  } catch {
    /* keep null so the diff shows the raw body */
  }
  return { status: res.status, headers: Object.fromEntries(res.headers), text, json };
}

function diffPaths(a, b, path = "$", out = []) {
  if (out.length >= 25) return out;
  if (a === b) return out;
  if (typeof a !== typeof b || a === null || b === null || typeof a !== "object") {
    out.push({ path, upstream: a, gateway: b });
    return out;
  }
  if (Array.isArray(a) !== Array.isArray(b)) {
    out.push({ path, upstream: a, gateway: b });
    return out;
  }
  if (Array.isArray(a)) {
    if (a.length !== b.length) out.push({ path: `${path}.length`, upstream: a.length, gateway: b.length });
    for (let i = 0; i < Math.min(a.length, b.length); i++) diffPaths(a[i], b[i], `${path}[${i}]`, out);
    return out;
  }
  const keys = new Set([...Object.keys(a), ...Object.keys(b)]);
  for (const key of keys) diffPaths(a[key], b[key], `${path}.${key}`, out);
  return out;
}

const scenarios = [
  { label: "anonymous", key: null },
  ...opts.keys.map((key, i) => ({ label: `key#${i + 1}`, key })),
  ...opts.invalidKeys.map((key, i) => ({ label: `invalid#${i + 1}`, key })),
];

let failures = 0;
for (const { label, key } of scenarios) {
  const upstream = await fetchModels(opts.upstream, key);
  const gateway = await fetchModels(opts.gateway, key);
  const problems = [];

  if (upstream.status !== gateway.status) {
    problems.push({ path: "$.status", upstream: upstream.status, gateway: gateway.status });
  }
  if (upstream.text !== gateway.text) {
    if (upstream.json && gateway.json) {
      problems.push(...diffPaths(upstream.json, gateway.json));
    } else if (!problems.length) {
      problems.push({ path: "$.body", upstream: upstream.text.slice(0, 400), gateway: gateway.text.slice(0, 400) });
    }
  }

  const upstreamCount = upstream.json?.data?.length ?? null;
  const gatewayCount = gateway.json?.data?.length ?? null;
  const bytes = `${upstream.text.length}/${gateway.text.length}`;

  if (problems.length) {
    failures++;
    console.error(`✗ ${label}: status ${upstream.status} vs ${gateway.status} | entries ${upstreamCount} vs ${gatewayCount} | bytes ${bytes}`);
    for (const p of problems.slice(0, 10)) {
      console.error(`    ${p.path}: upstream=${JSON.stringify(p.upstream)?.slice(0, 160)} gateway=${JSON.stringify(p.gateway)?.slice(0, 160)}`);
    }
  } else {
    console.log(`✓ ${label}: identical (status ${gateway.status}, entries ${gatewayCount}, bytes ${bytes})`);
  }
  await delay(50);
}

if (failures) {
  console.error(`\nPARITY FAILED for ${failures}/${scenarios.length} scenario(s).`);
  process.exit(1);
}
console.log(`\nParity OK for ${scenarios.length} scenario(s).`);
