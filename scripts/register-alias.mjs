import { registerHooks } from "node:module";
import { resolveAlias } from "./alias-hooks.mjs";

registerHooks({
  resolve(specifier, context, next) {
    return next(resolveAlias(specifier) ?? specifier, context);
  },
});
