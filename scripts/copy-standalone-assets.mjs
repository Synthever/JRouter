import { cpSync, existsSync, mkdirSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, resolve } from "node:path";

export function copyStandaloneAssets({ projectRoot = process.cwd(), distDir = process.env.NEXT_DIST_DIR || ".next" } = {}) {
  if (process.env.NEXT_TRACING_ROOT_MODE === "workspace") {
    console.log("[standalone-assets] Skipping workspace-traced CLI build; CLI packaging handles assets");
    return;
  }

  const buildDir = resolve(projectRoot, distDir);
  const standaloneDir = resolve(buildDir, "standalone");

  if (!existsSync(standaloneDir)) {
    console.log(`[standalone-assets] No standalone build found at ${standaloneDir}`);
    return;
  }

  const staticSource = resolve(buildDir, "static");
  const staticDestination = resolve(standaloneDir, distDir, "static");
  if (existsSync(staticSource)) {
    cpSync(staticSource, staticDestination, { recursive: true, force: true });
    console.log(`[standalone-assets] Copied static assets to ${staticDestination}`);
  }

  const publicSource = resolve(projectRoot, "public");
  const publicDestination = resolve(standaloneDir, "public");
  if (existsSync(publicSource)) {
    cpSync(publicSource, publicDestination, { recursive: true, force: true });
    console.log(`[standalone-assets] Copied public assets to ${publicDestination}`);
  }

  // Without it beside server.js the standalone build serves requests unsanitized.
  const serverWrapperSource = resolve(projectRoot, "custom-server.js");
  const serverWrapperDestination = resolve(standaloneDir, "custom-server.js");
  if (existsSync(serverWrapperSource)) {
    cpSync(serverWrapperSource, serverWrapperDestination, { force: true });
    console.log(`[standalone-assets] Copied custom-server.js to ${serverWrapperDestination}`);
  }

  // The opencode free-lane sidecar is spawned by path from the server's cwd, and
  // the standalone server chdirs into its own directory — ship it beside server.js
  // or the Bun transport silently stays unavailable.
  const transportSource = resolve(projectRoot, "scripts", "opencode-transport.mjs");
  const transportDestination = resolve(standaloneDir, "scripts", "opencode-transport.mjs");
  if (existsSync(transportSource)) {
    mkdirSync(dirname(transportDestination), { recursive: true });
    cpSync(transportSource, transportDestination, { force: true });
    console.log(`[standalone-assets] Copied opencode transport sidecar to ${transportDestination}`);
  }

  // Ship compiled Rust N-API crates into standalone so webpack server bundles
  // load native addons instead of falling back to JS.
  for (const crate of ["match-pattern-rs", "staticcapabilities-rs", "translator-rs"]) {
    const crateSrc = resolve(projectRoot, "rust", crate);
    const crateDst = resolve(standaloneDir, "rust", crate);
    const cjsSrc = resolve(crateSrc, "index.cjs");
    if (existsSync(cjsSrc)) {
      mkdirSync(crateDst, { recursive: true });
      cpSync(cjsSrc, resolve(crateDst, "index.cjs"), { force: true });
      const nodeName = `${crate.replace(/-/g, "_")}.node`;
      const nodeSrc = resolve(crateSrc, nodeName);
      if (existsSync(nodeSrc)) {
        cpSync(nodeSrc, resolve(crateDst, nodeName), { force: true });
      }
      console.log(`[standalone-assets] Copied rust crate ${crate} to ${crateDst}`);
    }
  }
}

if (process.argv[1] && resolve(process.argv[1]) === resolve(dirname(fileURLToPath(import.meta.url)), "copy-standalone-assets.mjs")) {
  copyStandaloneAssets();
}
