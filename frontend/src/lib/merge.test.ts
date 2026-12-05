import { describe, expect, it } from 'vitest';
import type { AuditEvent } from './api';
import { appendOlder, mergeEvents } from './merge';
import { filtersFromUrl, filtersToParams, localInputToUs, usToLocalInput } from './filters';

const ev = (id: number): AuditEvent => ({
	id,
	ts_us: id * 1000,
	user: 'u',
	client_ip: '1.2.3.4',
	client_name: 'pc',
	share: 's',
	op: 'mkdirat',
	success: true,
	fail_reason: null,
	access_mask: null,
	path: `/p/${id}`,
	path2: null,
	extra: [],
	raw: ''
});
const ids = (l: AuditEvent[]) => l.map((e) => e.id);

describe('mergeEvents', () => {
	it('prepends new events newest first', () => {
		const r = mergeEvents([ev(3), ev(2)], [ev(4), ev(5)]);
		expect(ids(r.items)).toEqual([5, 4, 3, 2]);
	});
	it('ignores duplicates from the snapshot or a replay', () => {
		const r = mergeEvents([ev(3), ev(2)], [ev(3), ev(4), ev(4)]);
		expect(ids(r.items)).toEqual([4, 3, 2]);
	});
	it('keeps the list bounded', () => {
		const r = mergeEvents([ev(2), ev(1)], [ev(3)], 2);
		expect(ids(r.items)).toEqual([3, 2]);
		expect(r.dropped).toBe(true);
	});
	it('returns the same array when nothing is new', () => {
		const items = [ev(1)];
		expect(mergeEvents(items, [ev(1)]).items).toBe(items);
	});
});

describe('appendOlder', () => {
	it('appends without duplicates', () => {
		expect(ids(appendOlder([ev(5), ev(4)], [ev(4), ev(3)]))).toEqual([5, 4, 3]);
	});
});

describe('filters', () => {
	it('round-trips through the URL and drops empty values', () => {
		const f = filtersFromUrl(new URLSearchParams('share=data&user=&q=ab&op=renameat'));
		expect(f.share).toBe('data');
		expect(filtersToParams(f).toString()).toBe('share=data&op=renameat');
	});
	it('converts datetime-local values', () => {
		const us = localInputToUs('2026-12-05T10:30');
		expect(usToLocalInput(us)).toBe('2026-12-05T10:30');
		expect(localInputToUs('')).toBe('');
	});
});
