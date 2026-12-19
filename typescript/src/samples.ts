export function isFloat(value: unknown) {
  if (typeof value !== "string") return false;
  if (["NaN", "+Inf", "-Inf", "Inf"].includes(value)) return true;
  return (
    /^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$/.test(value) &&
    Number.isFinite(Number(value))
  );
}

export function labels(metric: unknown) {
  return (
    !!metric &&
    typeof metric === "object" &&
    !Array.isArray(metric) &&
    Object.values(metric).every((v) => typeof v === "string")
  );
}
export function sample(value: unknown) {
  return (
    Array.isArray(value) &&
    value.length === 2 &&
    Number.isFinite(value[0]) &&
    isFloat(value[1])
  );
}
