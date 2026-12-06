<script lang="ts">
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { api, ApiError, type AuditEvent, type Facets, type Status } from '#lib/api.ts';
	import { filtersFromUrl, filtersToParams, hasFilters, type Filters } from '#lib/filters.ts';
	import { timeZone } from '#lib/format.ts';
	import { t } from '#lib/i18n.svelte.ts';
	import { appendOlder, MAX_ROWS, mergeEvents } from '#lib/merge.ts';
	import { session } from '#lib/session.svelte.ts';
	import EventDetail from './EventDetail.svelte';
	import EventTable from './EventTable.svelte';
	import FilterBar from './FilterBar.svelte';
	import Histogram from './Histogram.svelte';
	import LanguagePicker from './LanguagePicker.svelte';

	const filters = $derived(filtersFromUrl(page.url.searchParams));
	const query = $derived(filtersToParams(filters).toString());

	let items = $state<AuditEvent[]>([]);
	let nextBefore = $state<number | null>(null);
	let loading = $state(true);
	let loadingOlder = $state(false);
	let loadError = $state('');

	let live = $state<'connecting' | 'open' | 'retrying'>('connecting');
	let paused = $state(false);
	let pending = $state<AuditEvent[]>([]);

	let facets = $state<Facets>({ share: [], user: [], client_ip: [], client_name: [], op: [], oldest_ts_us: null });
	let status = $state<Status | null>(null);
	let selected = $state<AuditEvent | null>(null);
	let histogram = $state<ReturnType<typeof Histogram>>();

	// Each (re)load gets a generation; late responses from older ones are ignored.
	let generation = 0;
	let controller: AbortController | null = null;
	let source: EventSource | null = null;
	let retryTimer: ReturnType<typeof setTimeout> | undefined;

	function stop() {
		generation++;
		controller?.abort();
		controller = null;
		source?.close();
		source = null;
		clearTimeout(retryTimer);
	}

	/** Loads the newest page for the current filters, then follows live events after it. */
	async function start(q: string) {
		stop();
		const gen = generation;
		controller = new AbortController();
		loading = true;
		loadError = '';
		pending = [];
		try {
			const params = new URLSearchParams(q);
			params.set('limit', '200');
			const res = await api.events(params, controller.signal);
			if (gen !== generation) return;
			items = res.items;
			nextBefore = res.next_before_id;
			openStream(q, res.items[0]?.id ?? 0, gen);
		} catch (e) {
			if (gen !== generation || (e instanceof DOMException && e.name === 'AbortError')) return;
			loadError = e instanceof ApiError ? e.message : String(e);
		} finally {
			if (gen === generation) loading = false;
		}
	}

	function openStream(q: string, afterId: number, gen: number) {
		const params = new URLSearchParams(q);
		params.set('after_id', String(afterId));
		live = 'connecting';
		const es = new EventSource(`/api/events/stream?${params}`);
		source = es;
		es.addEventListener('open', () => {
			if (gen === generation) live = 'open';
		});
		es.addEventListener('event', (m) => {
			if (gen !== generation) return;
			const e = JSON.parse((m as MessageEvent).data) as AuditEvent;
			addFacets(e);
			histogram?.add(e);
			if (paused) {
				pending = mergeEvents(pending, [e]).items;
			} else {
				add([e]);
			}
		});
		// The server could not replay everything we missed: reload.
		es.addEventListener('reset', () => {
			if (gen !== generation) return;
			start(query);
			histogram?.reload();
		});
		es.addEventListener('logout', () => {
			es.close();
			session.user = null;
			goto('/login');
		});
		es.addEventListener('error', () => {
			if (gen !== generation) return;
			live = 'retrying';
			if (es.readyState === EventSource.CLOSED) {
				// The browser gave up (e.g. 401 or server down). Check the session, then retry.
				retryTimer = setTimeout(async () => {
					if (gen !== generation) return;
					try {
						await api.me();
						openStream(q, items[0]?.id ?? afterId, gen);
					} catch (err) {
						if (!(err instanceof ApiError && err.status === 401)) openStream(q, items[0]?.id ?? afterId, gen);
					}
				}, 5000);
			}
		});
	}

	function add(incoming: AuditEvent[]) {
		const r = mergeEvents(items, incoming);
		items = r.items;
		if (r.dropped) nextBefore = items[items.length - 1]?.id ?? null;
	}

	function togglePause() {
		paused = !paused;
		if (!paused) {
			add(pending);
			pending = [];
		}
	}

	async function loadOlder() {
		if (nextBefore === null) return;
		loadingOlder = true;
		const gen = generation;
		try {
			const params = new URLSearchParams(query);
			params.set('limit', '200');
			params.set('before_id', String(nextBefore));
			const res = await api.events(params);
			if (gen !== generation) return;
			items = appendOlder(items, res.items);
			nextBefore = res.next_before_id;
		} catch (e) {
			if (gen === generation) loadError = e instanceof ApiError ? e.message : String(e);
		} finally {
			loadingOlder = false;
		}
	}

	function addFacets(e: AuditEvent) {
		for (const k of ['share', 'user', 'client_ip', 'client_name', 'op'] as const) {
			if (!facets[k].includes(e[k])) facets[k] = [...facets[k], e[k]].sort();
		}
	}

	async function refreshFacets() {
		try {
			facets = await api.facets();
		} catch {
			/* keep the previous lists */
		}
	}

	async function refreshStatus() {
		try {
			status = await api.status();
		} catch {
			/* shown as stale; the next poll retries */
		}
	}

	function applyFilters(f: Filters) {
		const qs = filtersToParams(f).toString();
		goto(qs ? `?${qs}` : '/', { replace: true, reset: false });
	}

	async function logout() {
		stop();
		try {
			await api.logout();
		} finally {
			session.user = null;
			goto('/login');
		}
	}

	// Reload whenever the filters in the URL change.
	$effect(() => {
		start(query);
		return stop;
	});

	$effect(() => {
		refreshFacets();
		refreshStatus();
		const f = setInterval(refreshFacets, 60_000);
		const s = setInterval(refreshStatus, 30_000);
		return () => {
			clearInterval(f);
			clearInterval(s);
		};
	});

	const ingestProblem = $derived(
		status && status.ingest.state !== 'following' && status.ingest.state !== 'starting' ? status.ingest : null
	);
</script>

<div class="min-h-screen">
	<header class="flex flex-wrap items-center gap-3 border-b border-line bg-panel px-4 py-2">
		<h1 class="font-semibold">{t('title')}</h1>
		{#if status}
			<span class="text-xs text-slate-400">{t('eventsStored', { n: status.counts.events })}</span>
		{/if}
		<div class="ml-auto flex items-center gap-3">
			<LanguagePicker />
			<span class="text-sm text-slate-300">{session.user}</span>
			<button class="rounded border border-line px-3 py-1 text-sm hover:bg-surface" onclick={logout}>
				{t('logout')}
			</button>
		</div>
	</header>

	<main class="space-y-3 p-4">
		{#if ingestProblem}
			<p class="rounded border border-amber-500 bg-amber-950 px-3 py-2 text-sm text-amber-100" role="alert">
				{ingestProblem.state === 'waiting'
					? t('ingestWaiting')
					: t('ingestStopped', { message: ingestProblem.message ?? '' })}
			</p>
		{/if}

		<FilterBar {filters} {facets} onchange={applyFilters} />

		<Histogram
			bind:this={histogram}
			{filters}
			oldest={facets.oldest_ts_us}
			onrange={(from, to) => applyFilters({ ...filters, from, to })}
		/>

		<div class="flex flex-wrap items-center gap-3 text-sm">
			<span role="status" class="flex items-center gap-2">
				<span
					class={[
						'inline-block h-2.5 w-2.5 rounded-full',
						live === 'open' && !paused ? 'bg-emerald-400' : live === 'open' ? 'bg-slate-400' : 'bg-amber-400'
					]}
					aria-hidden="true"
				></span>
				{live === 'open' ? t('live') : t('reconnecting')}
			</span>
			<button class="rounded border border-line px-3 py-1 hover:bg-panel" onclick={togglePause} aria-pressed={paused}>
				{paused ? t('resume') : t('pause')}
			</button>
			{#if paused && pending.length > 0}
				<button class="rounded bg-teal-700 px-3 py-1 hover:bg-teal-600" onclick={togglePause}>
					{t('newEvents', { n: pending.length >= MAX_ROWS ? `${MAX_ROWS}+` : pending.length })}
				</button>
			{/if}
			<span class="ml-auto text-xs text-slate-400">{t('timezone', { tz: timeZone() })}</span>
		</div>

		{#if loadError}
			<div class="rounded border border-red-400 bg-red-950 px-3 py-2 text-sm text-red-200" role="alert">
				{t('loadError', { message: loadError })}
				<button class="ml-2 underline" onclick={() => start(query)}>{t('retry')}</button>
			</div>
		{/if}

		{#if loading && items.length === 0}
			<p class="p-6 text-center text-slate-400" role="status">{t('loading')}</p>
		{:else if items.length === 0 && !loadError}
			<p class="p-6 text-center text-slate-400">{hasFilters(filters) ? t('noMatches') : t('noEvents')}</p>
		{:else if items.length > 0}
			<EventTable {items} onselect={(e) => (selected = e)} />
			<div class="py-3 text-center">
				{#if nextBefore !== null}
					<button
						class="rounded border border-line px-4 py-1.5 text-sm hover:bg-panel disabled:opacity-60"
						onclick={loadOlder}
						disabled={loadingOlder}
					>
						{loadingOlder ? t('loading') : t('loadOlder')}
					</button>
				{:else}
					<span class="text-xs text-slate-500">{t('endOfHistory')}</span>
				{/if}
			</div>
		{/if}
	</main>
</div>

<EventDetail event={selected} onclose={() => (selected = null)} />
