// Both public entry points use this module. Replacing the active instance
// would send every live query handle to the wrong WASM memory.
import initialize, { initSync as initializeSync } from "./_bindings.js";
export * from "./_bindings.js";

let pending;
export default function init(input) {
  pending ??= Promise.resolve()
    .then(() => initialize(input))
    .finally(() => {
      pending = undefined;
    });
  return pending;
}

export function initSync(input) {
  if (pending) throw new Error("WASM initialization in progress");
  return initializeSync(input);
}
