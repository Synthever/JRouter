// Registry for translators. Kept in a leaf module (no imports) so request/* and
// response/* modules can register without creating circular imports with index.js.
export const requestRegistry = new Map();
export const responseRegistry = new Map();

export function register(from, to, requestFn, responseFn) {
  const key = `${from}:${to}`;
  if (requestFn) {
    requestRegistry.set(key, requestFn);
  }
  if (responseFn) {
    responseRegistry.set(key, responseFn);
  }
}
