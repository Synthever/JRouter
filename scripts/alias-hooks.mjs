// Resolve the bundler-only aliases (`@/…` → src/, `open-sse` → open-sse/) so the
// workload and the port can import the app's modules under plain node.
const SRC = new URL("../src/", import.meta.url);
const SSE = new URL("../open-sse/", import.meta.url);

export function resolveAlias(specifier) {
  if (specifier.startsWith("@/")) return new URL(specifier.slice(2), SRC).href;
  if (specifier === "open-sse") return SSE.href;
  if (specifier.startsWith("open-sse/")) return new URL(specifier.slice(9), SSE).href;
  return null;
}

// Async form: for `module.register` loaders.
export async function resolve(specifier, context, next) {
  const mapped = resolveAlias(specifier);
  return next(mapped ?? specifier, context);
}
