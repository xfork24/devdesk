export function beijingTime(instant = Date.now()) {
  const beijingOffsetMs = 8 * 60 * 60 * 1000;
  return new Date(instant + beijingOffsetMs)
    .toISOString()
    .replace("Z", "+08:00");
}

export function displayBeijingTime(value: unknown) {
  const instant = typeof value === "string" ? Date.parse(value) : Number.NaN;
  if (!Number.isFinite(instant)) return "";
  return beijingTime(instant).slice(0, 23).replace("T", " ");
}
