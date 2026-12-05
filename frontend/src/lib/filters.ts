export const FILTER_KEYS = [
	'share',
	'user',
	'client_ip',
	'client_name',
	'op',
	'result',
	'from',
	'to',
	'q'
] as const;

export type FilterKey = (typeof FILTER_KEYS)[number];
export type Filters = Record<FilterKey, string>;

export function emptyFilters(): Filters {
	return Object.fromEntries(FILTER_KEYS.map((k) => [k, ''])) as Filters;
}

/** Filters live in the URL so a view can be bookmarked or shared. */
export function filtersFromUrl(params: { get(key: string): string | null }): Filters {
	const f = emptyFilters();
	for (const k of FILTER_KEYS) f[k] = params.get(k) ?? '';
	return f;
}

/** Only non-empty filters, ready for the API or the address bar. */
export function filtersToParams(f: Filters): URLSearchParams {
	const p = new URLSearchParams();
	for (const k of FILTER_KEYS) {
		const v = f[k].trim();
		if (v === '') continue;
		if (k === 'q' && v.length < 3) continue;
		p.set(k, v);
	}
	return p;
}

export function hasFilters(f: Filters): boolean {
	return filtersToParams(f).size > 0;
}

/** `<input type="datetime-local">` value (local time) to microseconds. */
export function localInputToUs(v: string): string {
	if (!v) return '';
	const ms = new Date(v).getTime();
	return Number.isNaN(ms) ? '' : String(ms * 1000);
}

/** Microseconds to a `<input type="datetime-local">` value (local time). */
export function usToLocalInput(v: string): string {
	if (!v) return '';
	const d = new Date(Number(v) / 1000);
	if (Number.isNaN(d.getTime())) return '';
	const pad = (n: number) => String(n).padStart(2, '0');
	return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}
