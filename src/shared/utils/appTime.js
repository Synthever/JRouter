/**
 * Dashboard calendar in WIB (Asia/Jakarta, UTC+7).
 *
 * The host, the container and every stored timestamp run on UTC, so
 * `new Date().setHours(0, 0, 0, 0)` slices the day at 00:00 UTC — 07:00 WIB.
 * Usage windows ("today"), daily rollup keys and hour labels all go through
 * these helpers so the operator's day is 00:00–24:00 WIB.
 *
 * WIB has no daylight saving, so a fixed offset is exact and no timezone
 * database is needed (the alpine runtime image has none).
 */

export const APP_TZ_NAME = "WIB";
export const APP_TZ_OFFSET_MINUTES = 7 * 60;
export const DAY_MS = 24 * 60 * 60 * 1000;

const OFFSET_MS = APP_TZ_OFFSET_MINUTES * 60 * 1000;
const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

const pad2 = (n) => String(n).padStart(2, "0");

function toMs(value) {
  if (value instanceof Date) return value.getTime();
  if (typeof value === "number" && Number.isFinite(value)) return value;
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? parsed : Date.now();
}

/** Wall-clock components of an instant, shifted into WIB. */
export function appClock(value = Date.now()) {
  const d = new Date(toMs(value) + OFFSET_MS);
  return {
    year: d.getUTCFullYear(),
    month: d.getUTCMonth(),
    day: d.getUTCDate(),
    hour: d.getUTCHours(),
    minute: d.getUTCMinutes(),
    second: d.getUTCSeconds(),
  };
}

/** `YYYY-MM-DD` of the WIB day that contains `value`. */
export function appDateKey(value = Date.now()) {
  const { year, month, day } = appClock(value);
  return `${year}-${pad2(month + 1)}-${pad2(day)}`;
}

/** Epoch ms of 00:00 WIB on the day that contains `value`. */
export function appStartOfDay(value = Date.now()) {
  return Math.floor((toMs(value) + OFFSET_MS) / DAY_MS) * DAY_MS - OFFSET_MS;
}

/** Epoch ms of 00:00 WIB for a `YYYY-MM-DD` key produced by `appDateKey`. */
export function appDateKeyTime(dateKey) {
  return Date.parse(`${String(dateKey).slice(0, 10)}T00:00:00Z`) - OFFSET_MS;
}

/** Hour bucket label, e.g. `04:00`. */
export function appHourLabel(value) {
  return `${pad2(appClock(value).hour)}:00`;
}

/** Day label, e.g. `Dec 17`. */
export function appDayLabel(value) {
  const { month, day } = appClock(value);
  return `${MONTHS[month]} ${day}`;
}

/** Full label, e.g. `17 Dec 2026 11:04 WIB` (seconds optional). */
export function appDateTimeLabel(value, { seconds = false } = {}) {
  const { year, month, day, hour, minute, second } = appClock(value);
  const clock = `${pad2(hour)}:${pad2(minute)}${seconds ? `:${pad2(second)}` : ""}`;
  return `${day} ${MONTHS[month]} ${year} ${clock} ${APP_TZ_NAME}`;
}
