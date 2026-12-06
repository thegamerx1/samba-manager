import type { Bucket } from './api';

/** All times here are microseconds since epoch. */
export const SECOND = 1_000_000;
export const MINUTE = 60 * SECOND;
export const HOUR = 60 * MINUTE;
export const DAY = 24 * HOUR;
const WEEK = 7 * DAY;

/** Bar widths the chart may use, smallest first. */
export const INTERVALS = [
	SECOND,
	2 * SECOND,
	5 * SECOND,
	10 * SECOND,
	30 * SECOND,
	MINUTE,
	2 * MINUTE,
	5 * MINUTE,
	10 * MINUTE,
	30 * MINUTE,
	HOUR,
	3 * HOUR,
	6 * HOUR,
	12 * HOUR,
	DAY,
	WEEK,
	30 * DAY
];

/** Matches the server's limit. */
export const MAX_BUCKETS = 1000;

/** The smallest bar width that keeps the span within `target` bars. */
export function pickInterval(span: number, target = 60): number {
	const fit = INTERVALS.find((i) => span / i <= target);
	return fit ?? Math.max(30 * DAY, Math.ceil(span / MAX_BUCKETS / DAY) * DAY);
}

function localOffset(us: number): number {
	return -new Date(us / 1000).getTimezoneOffset() * MINUTE;
}

/**
 * Start of the bar holding `us`, in local time, so days start at local
 * midnight. Week multiples start on Monday (the epoch was a Thursday).
 */
export function alignDown(us: number, interval: number): number {
	const origin = interval % WEEK === 0 ? 4 * DAY : 0;
	const off = localOffset(us);
	return Math.floor((us + off - origin) / interval) * interval + origin - off;
}

export interface Range {
	/** Start of the first bar. */
	start: number;
	interval: number;
	/** Number of bars. */
	n: number;
}

/** Bars covering [from, to), lined up on round local times. */
export function makeRange(from: number, to: number, target = 60): Range {
	const interval = pickInterval(Math.max(to - from, SECOND), target);
	const start = alignDown(from, interval);
	const n = Math.max(1, Math.ceil((to - start) / interval));
	return { start, interval, n };
}

/** Index of the bar holding `us`, or -1 when outside the range. */
export function barIndex(r: Range, us: number): number {
	const i = Math.floor((us - r.start) / r.interval);
	return i >= 0 && i < r.n ? i : -1;
}

/** Spreads the server's sparse buckets over every bar. */
export function densify(r: Range, buckets: Bucket[]): { ok: number[]; fail: number[] } {
	const ok = new Array<number>(r.n).fill(0);
	const fail = new Array<number>(r.n).fill(0);
	for (const b of buckets) {
		const i = barIndex(r, b.t);
		if (i < 0) continue;
		ok[i] = (ok[i] ?? 0) + b.ok;
		fail[i] = (fail[i] ?? 0) + b.fail;
	}
	return { ok, fail };
}

/** A round axis step (1, 2 or 5 times a power of ten) giving about `ticks` gridlines. */
export function niceStep(max: number, ticks = 3): number {
	if (max <= 0) return 1;
	const raw = max / ticks;
	const pow = 10 ** Math.floor(Math.log10(raw));
	const step = [1, 2, 5, 10].map((m) => m * pow).find((s) => s >= raw)!;
	return Math.max(1, step);
}

/**
 * Which bars get a time label: every k-th bar, on a round boundary, with k
 * the smallest step that leaves `minPx` between labels.
 */
export function labelBars(r: Range, slotPx: number, minPx: number): number[] {
	const k = [1, 2, 3, 4, 6, 12, 24, 48, 96, 192, 384, 768].find((k) => k * slotPx >= minPx) ?? r.n;
	const out: number[] = [];
	for (let i = 0; i < r.n; i++) {
		const t = r.start + i * r.interval;
		if (alignDown(t, k * r.interval) === t) out.push(i);
	}
	return out;
}
