import { describe, expect, it } from 'vitest';
import { alignDown, barIndex, DAY, densify, HOUR, labelBars, makeRange, MINUTE, niceStep, pickInterval } from './histogram';

// Vitest runs in the machine's time zone; these tests hold in any of them.
const local = (s: string) => new Date(s).getTime() * 1000;

describe('pickInterval', () => {
	it('keeps the bar count near the target', () => {
		expect(pickInterval(15 * DAY)).toBe(6 * HOUR);
		expect(pickInterval(HOUR)).toBe(MINUTE);
		expect(pickInterval(10 * 365 * DAY)).toBe(30 * DAY);
	});
});

describe('alignDown', () => {
	it('starts days at local midnight and hours on the hour', () => {
		expect(alignDown(local('2026-12-05T10:37:12'), DAY)).toBe(local('2026-12-05T00:00:00'));
		expect(alignDown(local('2026-12-05T10:37:12'), HOUR)).toBe(local('2026-12-05T10:00:00'));
		expect(alignDown(local('2026-12-05T10:37:12'), 12 * HOUR)).toBe(local('2026-12-05T00:00:00'));
	});
	it('starts weeks on Monday', () => {
		expect(alignDown(local('2026-12-05T10:00:00'), 7 * DAY)).toBe(local('2026-11-30T00:00:00'));
	});
});

describe('makeRange and densify', () => {
	it('covers the span with aligned bars and places buckets', () => {
		const r = makeRange(local('2026-12-05T10:07:00'), local('2026-12-05T11:00:00'));
		expect(r.interval).toBe(MINUTE);
		expect(r.start).toBe(local('2026-12-05T10:07:00'));
		expect(r.n).toBe(53);
		const d = densify(r, [
			{ t: r.start, ok: 2, fail: 1 },
			{ t: r.start + 5 * MINUTE, ok: 0, fail: 3 },
			{ t: r.start + 99 * MINUTE, ok: 9, fail: 9 }
		]);
		expect(d.ok[0]).toBe(2);
		expect(d.fail[5]).toBe(3);
		expect(d.ok.reduce((a, b) => a + b)).toBe(2);
		expect(barIndex(r, r.start - 1)).toBe(-1);
	});
});

describe('axis helpers', () => {
	it('rounds the y step', () => {
		expect(niceStep(90)).toBe(50);
		expect(niceStep(2)).toBe(1);
		expect(niceStep(0)).toBe(1);
	});
	it('labels round times only, spaced out', () => {
		const r = { start: local('2026-12-05T10:00:00'), interval: 10 * MINUTE, n: 24 };
		const at = labelBars(r, 10, 50);
		// k = 6, so one label per hour.
		expect(at).toEqual([0, 6, 12, 18]);
	});
});
