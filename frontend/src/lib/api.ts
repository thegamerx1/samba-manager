export interface AuditEvent {
	id: number;
	ts_us: number;
	user: string;
	client_ip: string;
	client_name: string;
	share: string;
	op: string;
	success: boolean;
	fail_reason: string | null;
	access_mask: number | null;
	path: string | null;
	path2: string | null;
	extra: string[];
	raw: string;
}

export interface Page {
	items: AuditEvent[];
	next_before_id: number | null;
}

export interface Facets {
	share: string[];
	user: string[];
	client_ip: string[];
	client_name: string[];
	op: string[];
	oldest_ts_us: number | null;
}

export interface Bucket {
	/** Bucket start, microseconds since epoch. */
	t: number;
	ok: number;
	fail: number;
}

export interface IngestStatus {
	state: 'starting' | 'following' | 'waiting' | 'error';
	message: string | null;
	log_file: string;
	offset: number;
	file_size: number;
	last_event_us: number | null;
}

export interface Status {
	ingest: IngestStatus;
	counts: { events: number; rejected: number };
}

export class ApiError extends Error {
	constructor(
		readonly status: number,
		readonly code: string,
		message: string,
		readonly retryAfter: number | null = null
	) {
		super(message);
	}
}

let onUnauthorized: () => void = () => {};

/** Called whenever the server says the session is gone. */
export function setUnauthorizedHandler(fn: () => void) {
	onUnauthorized = fn;
}

async function request<T>(path: string, init: RequestInit = {}): Promise<T> {
	let res: Response;
	try {
		res = await fetch(path, {
			credentials: 'same-origin',
			...init,
			headers: { Accept: 'application/json', ...init.headers }
		});
	} catch (e) {
		if (e instanceof DOMException && e.name === 'AbortError') throw e;
		throw new ApiError(0, 'network', 'network error');
	}
	if (res.status === 204) return undefined as T;
	const body = await res.json().catch(() => null);
	if (!res.ok) {
		const code: string = body?.error ?? `http_${res.status}`;
		if (res.status === 401 && code === 'unauthorized') onUnauthorized();
		const retry = Number(res.headers.get('retry-after')) || null;
		throw new ApiError(res.status, code, body?.message ?? res.statusText, retry);
	}
	return body as T;
}

const json = (body: unknown): RequestInit => ({
	method: 'POST',
	headers: { 'Content-Type': 'application/json' },
	body: JSON.stringify(body)
});

export const api = {
	login: (username: string, password: string) =>
		request<{ username: string }>('/api/auth/login', json({ username, password })),
	logout: () => request<void>('/api/auth/logout', { method: 'POST' }),
	me: () => request<{ username: string }>('/api/auth/me'),
	events: (params: URLSearchParams, signal?: AbortSignal) =>
		request<Page>(`/api/events?${params}`, { signal }),
	histogram: (params: URLSearchParams, signal?: AbortSignal) =>
		request<{ buckets: Bucket[] }>(`/api/histogram?${params}`, { signal }),
	facets: () => request<Facets>('/api/facets'),
	status: () => request<Status>('/api/status')
};
