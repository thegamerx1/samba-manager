<script lang="ts">
	import { untrack } from 'svelte';
	import { api, ApiError, type AuditEvent } from '#lib/api.ts';
	import { filtersToParams, type Filters } from '#lib/filters.ts';
	import {
		barIndex,
		DAY,
		densify,
		HOUR,
		labelBars,
		makeRange,
		MINUTE,
		niceStep,
		type Range
	} from '#lib/histogram.ts';
	import { i18n, t } from '#lib/i18n.svelte.ts';

	let {
		filters,
		oldest,
		onrange
	}: {
		filters: Filters;
		/** Oldest stored event, the left edge when no "from" filter is set. */
		oldest: number | null;
		/** Sets the time filters (microseconds as strings, '' to clear). */
		onrange: (from: string, to: string) => void;
	} = $props();

	// Validated against the panel colour with the dataviz palette checker.
	const OK = '#338ced';
	const FAIL = '#dc3c3d';
	const HEIGHT = 150;
	const PAD = { top: 10, right: 8, bottom: 22, left: 44 };

	let width = $state(0);
	let range = $state<Range | null>(null);
	let ok = $state<number[]>([]);
	let fail = $state<number[]>([]);
	let loading = $state(false);
	let error = $state('');
	let hover = $state<number | null>(null);
	let drag = $state<{ a: number; b: number } | null>(null);
	/** First live event on an empty database, until the facets catch up. */
	let firstSeen = $state<number | null>(null);

	const query = $derived(filtersToParams(filters).toString());
	const filterFrom = $derived(filters.from ? Number(filters.from) : null);
	const filterTo = $derived(filters.to ? Number(filters.to) : null);
	const startAt = $derived(filterFrom ?? oldest ?? firstSeen);

	let generation = 0;
	let controller: AbortController | null = null;
	let refetchTimer: ReturnType<typeof setTimeout> | undefined;

	async function load() {
		const gen = ++generation;
		controller?.abort();
		controller = new AbortController();
		const to = filterTo ?? Date.now() * 1000 + 1;
		if (startAt === null || to <= startAt) {
			range = null;
			return;
		}
		const r = makeRange(startAt, to);
		const params = new URLSearchParams(query);
		params.set('origin', String(r.start));
		params.set('from', String(filterFrom ?? r.start));
		params.set('to', String(filterTo ?? r.start + r.n * r.interval));
		params.set('interval', String(r.interval));
		loading = true;
		try {
			const res = await api.histogram(params, controller.signal);
			if (gen !== generation) return;
			const d = densify(r, res.buckets);
			range = r;
			ok = d.ok;
			fail = d.fail;
			error = '';
			hover = null;
		} catch (e) {
			if (gen !== generation || (e instanceof DOMException && e.name === 'AbortError')) return;
			error = e instanceof ApiError ? e.message : String(e);
		} finally {
			if (gen === generation) loading = false;
		}
	}

	/** Reloads the counts, e.g. after the live feed asked for a reset. */
	export function reload() {
		load();
	}

	/** Counts a live event. Events past the last bar redraw the chart. */
	export function add(e: AuditEvent) {
		if (!range) {
			if (startAt === null) firstSeen = e.ts_us;
			return;
		}
		const i = barIndex(range, e.ts_us);
		if (i >= 0) {
			if (e.success) ok[i] = okAt(i) + 1;
			else fail[i] = failAt(i) + 1;
		} else if (filterTo === null && e.ts_us >= range.start + range.n * range.interval) {
			clearTimeout(refetchTimer);
			refetchTimer = setTimeout(load, 1000);
		}
	}

	$effect(() => {
		void query;
		void startAt;
		untrack(load);
		return () => {
			generation++;
			controller?.abort();
			clearTimeout(refetchTimer);
		};
	});

	const okAt = (i: number) => ok[i] ?? 0;
	const failAt = (i: number) => fail[i] ?? 0;

	// Geometry.
	const plotW = $derived(Math.max(0, width - PAD.left - PAD.right));
	const plotH = HEIGHT - PAD.top - PAD.bottom;
	const slot = $derived(range ? plotW / range.n : 0);
	const barW = $derived(Math.max(1, Math.min(24, slot - 2)));
	const totals = $derived(ok.map((v, i) => v + failAt(i)));
	const total = $derived(totals.reduce((a, b) => a + b, 0));
	const step = $derived(niceStep(Math.max(1, ...totals)));
	const yMax = $derived(Math.max(step, Math.ceil(Math.max(1, ...totals) / step) * step));
	const yTicks = $derived(Array.from({ length: Math.round(yMax / step) + 1 }, (_, i) => i * step));
	// Labels with seconds are wider.
	const xLabels = $derived(range ? labelBars(range, slot, range.interval < MINUTE ? 96 : 72) : []);

	const y = (v: number) => PAD.top + plotH - (v / yMax) * plotH;
	const barX = (i: number) => PAD.left + i * slot + (slot - barW) / 2;
	const timeX = (us: number) => (range ? PAD.left + ((us - range.start) / range.interval) * slot : 0);
	const barStart = (i: number) => (range ? range.start + i * range.interval : 0);

	/** A bar with rounded top corners and a square base. */
	function topRounded(x: number, top: number, w: number, h: number): string {
		const r = Math.min(4, w / 2, h);
		return `M${x},${top + h}V${top + r}Q${x},${top} ${x + r},${top}H${x + w - r}Q${x + w},${top} ${x + w},${top + r}V${top + h}Z`;
	}

	function segments(i: number) {
		const okH = (okAt(i) / yMax) * plotH;
		const failH = (failAt(i) / yMax) * plotH;
		const base = PAD.top + plotH;
		const out: { d: string; color: string }[] = [];
		if (okAt(i) > 0) {
			const d = failAt(i) > 0 ? `M${barX(i)},${base}h${barW}v${-okH}h${-barW}Z` : topRounded(barX(i), base - okH, barW, okH);
			out.push({ d, color: OK });
		}
		if (failAt(i) > 0) {
			// 2px surface gap between the two segments.
			const gap = okAt(i) > 0 ? 2 : 0;
			const h = Math.max(1, failH - gap);
			out.push({ d: topRounded(barX(i), base - okH - gap - h, barW, h), color: FAIL });
		}
		return out;
	}

	// Formatting.
	const numberFmt = $derived(new Intl.NumberFormat(i18n.locale, { notation: yMax >= 10_000 ? 'compact' : 'standard' }));
	const countFmt = $derived(new Intl.NumberFormat(i18n.locale));

	function axisLabel(us: number): string {
		if (!range) return '';
		const d = new Date(us / 1000);
		const midnight = d.getHours() === 0 && d.getMinutes() === 0 && d.getSeconds() === 0;
		if (range.interval >= 30 * DAY) return d.toLocaleDateString(i18n.locale, { month: 'short', year: 'numeric' });
		if (range.interval >= DAY || midnight) return d.toLocaleDateString(i18n.locale, { day: 'numeric', month: 'short' });
		return d.toLocaleTimeString(i18n.locale, {
			hour: '2-digit',
			minute: '2-digit',
			second: range.interval < MINUTE ? '2-digit' : undefined
		});
	}

	function barLabel(i: number): string {
		if (!range) return '';
		const a = new Date(barStart(i) / 1000);
		if (range.interval >= DAY) {
			const b = new Date((barStart(i + 1) - 1) / 1000);
			return new Intl.DateTimeFormat(i18n.locale, { dateStyle: 'medium' }).formatRange(a, b);
		}
		const b = new Date(barStart(i + 1) / 1000);
		return new Intl.DateTimeFormat(i18n.locale, {
			dateStyle: 'medium',
			timeStyle: range.interval < MINUTE ? 'medium' : 'short'
		}).formatRange(a, b);
	}

	const sizeLabel = $derived.by(() => {
		if (!range) return '';
		const iv = range.interval;
		const [value, unit] =
			iv % (7 * DAY) === 0 && iv !== 30 * DAY
				? [iv / (7 * DAY), 'week']
				: iv % DAY === 0
					? [iv / DAY, 'day']
					: iv % HOUR === 0
						? [iv / HOUR, 'hour']
						: iv % MINUTE === 0
							? [iv / MINUTE, 'minute']
							: [iv / 1_000_000, 'second'];
		return new Intl.NumberFormat(i18n.locale, { style: 'unit', unit, unitDisplay: 'long' }).format(value);
	});

	// Interaction: hover reads a bar, click zooms into it, drag zooms into a span.
	let svg = $state<SVGSVGElement>();

	function indexAt(e: PointerEvent, clamp: boolean): number | null {
		if (!range || !svg) return null;
		const x = e.clientX - svg.getBoundingClientRect().left - PAD.left;
		const i = Math.floor(x / slot);
		if (clamp) return Math.min(range.n - 1, Math.max(0, i));
		return i >= 0 && i < range.n ? i : null;
	}

	function zoom(lo: number, hi: number) {
		onrange(String(barStart(lo)), String(barStart(hi + 1)));
	}

	function onpointerdown(e: PointerEvent) {
		const i = indexAt(e, false);
		if (i === null || e.button !== 0) return;
		drag = { a: i, b: i };
		svg?.setPointerCapture(e.pointerId);
	}

	function onpointermove(e: PointerEvent) {
		const i = indexAt(e, drag !== null);
		hover = i;
		if (drag && i !== null) drag.b = i;
	}

	function onpointerup() {
		if (!drag) return;
		const { a, b } = drag;
		drag = null;
		zoom(Math.min(a, b), Math.max(a, b));
	}

	function onkeydown(e: KeyboardEvent) {
		if (!range) return;
		const last = range.n - 1;
		const cur = hover ?? last;
		const next: Record<string, number> = {
			ArrowLeft: Math.max(0, cur - 1),
			ArrowRight: Math.min(last, cur + 1),
			Home: 0,
			End: last
		};
		if (e.key in next) {
			hover = next[e.key] ?? cur;
			e.preventDefault();
		} else if (e.key === 'Enter') {
			zoom(cur, cur);
		} else if (e.key === 'Escape') {
			hover = null;
		}
	}

	const brush = $derived(drag ? { lo: Math.min(drag.a, drag.b), hi: Math.max(drag.a, drag.b) } : null);
	// Beside the hovered bar, never over it: left of it on the right half.
	const tooltipSide = $derived.by(() => {
		if (hover === null) return { left: null, right: null };
		const center = PAD.left + (hover + 0.5) * slot;
		const off = barW / 2 + 8;
		return center > width / 2 ? { left: null, right: width - center + off } : { left: center + off, right: null };
	});
	const readout = $derived(
		hover === null ? '' : `${barLabel(hover)}: ${countFmt.format(okAt(hover))} ${t('result_ok')}, ${countFmt.format(failAt(hover))} ${t('result_fail')}`
	);
</script>

{#if range || error}
	<section aria-label={t('timeline')} class="rounded border border-line bg-panel px-3 pt-2 pb-1">
		<div class="flex flex-wrap items-baseline gap-x-4 gap-y-1 text-sm">
			<span class="font-semibold">{t('eventsInRange', { n: countFmt.format(total) })}</span>
			{#if range}<span class="text-xs text-slate-400">{t('barSize', { size: sizeLabel })}</span>{/if}
			<span class="flex items-center gap-3 text-xs text-slate-300">
				<span class="flex items-center gap-1.5">
					<svg width="10" height="10" aria-hidden="true"><rect width="10" height="10" rx="2" fill={OK} /></svg>
					{t('result_ok')}
				</span>
				<span class="flex items-center gap-1.5">
					<svg width="10" height="10" aria-hidden="true"><rect width="10" height="10" rx="2" fill={FAIL} /></svg>
					{t('result_fail')}
				</span>
			</span>
			<span class="ml-auto flex items-baseline gap-3 text-xs text-slate-400">
				{t('zoomHint')}
				{#if filterFrom !== null || filterTo !== null}
					<button class="text-teal-300 underline" onclick={() => onrange('', '')}>{t('allTime')}</button>
				{/if}
			</span>
		</div>

		{#if error}
			<p class="py-2 text-sm text-red-300" role="alert">{t('timelineError', { message: error })}</p>
		{/if}

		<div class="relative" bind:clientWidth={width}>
			{#if range && width > 0}
				<svg
					bind:this={svg}
					{width}
					height={HEIGHT}
					class={['block touch-none select-none -outline-offset-2 transition-opacity', loading && 'opacity-60']}
					style="cursor: crosshair"
					role="slider"
					tabindex="0"
					aria-label={`${t('timeline')}. ${t('zoomHint')}`}
					aria-valuemin={0}
					aria-valuemax={range.n - 1}
					aria-valuenow={hover ?? range.n - 1}
					aria-valuetext={readout || undefined}
					{onpointerdown}
					{onpointermove}
					{onpointerup}
					onpointercancel={() => (drag = null)}
					onpointerleave={() => drag || (hover = null)}
					{onkeydown}
					onblur={() => (hover = null)}
				>
					<!-- Grid and y axis -->
					{#each yTicks as v (v)}
						<line x1={PAD.left} x2={width - PAD.right} y1={y(v)} y2={y(v)} stroke="var(--color-line)" stroke-width="1" />
						<text x={PAD.left - 6} y={y(v)} dy="0.32em" text-anchor="end" class="fill-slate-400 text-[10px] tabular-nums">
							{numberFmt.format(v)}
						</text>
					{/each}

					<!-- Parts of the edge bars outside the selected range -->
					{#if filterFrom !== null && filterFrom > range.start}
						<rect x={PAD.left} y={PAD.top} width={timeX(filterFrom) - PAD.left} height={plotH} fill="#ffffff" opacity="0.06" />
					{/if}
					{#if filterTo !== null && filterTo < barStart(range.n)}
						<rect
							x={timeX(filterTo)}
							y={PAD.top}
							width={PAD.left + plotW - timeX(filterTo)}
							height={plotH}
							fill="#ffffff"
							opacity="0.06"
						/>
					{/if}

					{#if brush}
						<rect
							x={PAD.left + brush.lo * slot}
							y={PAD.top}
							width={(brush.hi - brush.lo + 1) * slot}
							height={plotH}
							fill="var(--color-accent)"
							opacity="0.15"
						/>
					{/if}

					<!-- Bars -->
					{#each totals as sum, i (i)}
						{#if sum > 0}
							<g style:filter={hover === i ? 'brightness(1.25)' : undefined}>
								{#each segments(i) as s (s.color)}
									<path d={s.d} fill={s.color} />
								{/each}
							</g>
						{/if}
					{/each}

					<!-- X axis -->
					{#each xLabels as i (i)}
						<text
							x={PAD.left + i * slot}
							y={HEIGHT - 6}
							text-anchor="middle"
							class="fill-slate-400 text-[10px]"
						>
							{axisLabel(barStart(i))}
						</text>
					{/each}
				</svg>

				{#if hover !== null}
					<div
						class="pointer-events-none absolute top-2 z-10 rounded border border-line bg-surface px-2.5 py-1.5 text-xs shadow-lg"
						style:left={tooltipSide.left === null ? undefined : `${tooltipSide.left}px`}
						style:right={tooltipSide.right === null ? undefined : `${tooltipSide.right}px`}
						aria-hidden="true"
					>
						<div class="mb-1 whitespace-nowrap text-slate-400">{barLabel(hover)}</div>
						{#each [{ v: okAt(hover), label: t('result_ok'), color: OK }, { v: failAt(hover), label: t('result_fail'), color: FAIL }] as row (row.label)}
							<div class="flex items-center gap-2 whitespace-nowrap">
								<svg width="12" height="2" aria-hidden="true"><rect width="12" height="2" fill={row.color} /></svg>
								<span class="font-semibold text-slate-100 tabular-nums">{countFmt.format(row.v)}</span>
								<span class="text-slate-400">{row.label}</span>
							</div>
						{/each}
					</div>
				{/if}
			{/if}
		</div>

		{#if range && total > 0}
			<details class="pb-1 text-xs">
				<summary class="cursor-pointer text-slate-400 hover:text-slate-200">{t('showTable')}</summary>
				<div class="mt-1 max-h-64 overflow-y-auto">
					<table class="w-full text-left">
						<thead class="text-slate-400">
							<tr>
								<th scope="col" class="px-2 py-1">{t('time')}</th>
								<th scope="col" class="px-2 py-1 text-right">{t('result_ok')}</th>
								<th scope="col" class="px-2 py-1 text-right">{t('result_fail')}</th>
							</tr>
						</thead>
						<tbody>
							{#each totals as sum, i (i)}
								{#if sum > 0}
									<tr class="border-t border-line">
										<td class="px-2 py-1">{barLabel(i)}</td>
										<td class="px-2 py-1 text-right tabular-nums">{countFmt.format(okAt(i))}</td>
										<td class="px-2 py-1 text-right tabular-nums">{countFmt.format(failAt(i))}</td>
									</tr>
								{/if}
							{/each}
						</tbody>
					</table>
				</div>
			</details>
		{/if}
	</section>
{/if}
