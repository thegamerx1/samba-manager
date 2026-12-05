import type { AuditEvent } from './api';

/** Most rows kept in the browser; older ones are dropped and can be reloaded. */
export const MAX_ROWS = 2000;

/**
 * Adds `incoming` to `items` (both newest first), without duplicates,
 * keeping at most `cap` rows. Returns the new list and whether rows were dropped.
 */
export function mergeEvents(
	items: AuditEvent[],
	incoming: AuditEvent[],
	cap = MAX_ROWS
): { items: AuditEvent[]; dropped: boolean } {
	if (incoming.length === 0) return { items, dropped: false };
	const seen = new Set(items.map((e) => e.id));
	const fresh = incoming.filter((e) => !seen.has(e.id) && (seen.add(e.id), true));
	const merged = fresh.length === 0 ? items : [...fresh, ...items].sort((a, b) => b.id - a.id);
	const dropped = merged.length > cap;
	return { items: dropped ? merged.slice(0, cap) : merged, dropped };
}

/** Appends an older page below the current rows. */
export function appendOlder(items: AuditEvent[], older: AuditEvent[]): AuditEvent[] {
	const seen = new Set(items.map((e) => e.id));
	return [...items, ...older.filter((e) => !seen.has(e.id))];
}
