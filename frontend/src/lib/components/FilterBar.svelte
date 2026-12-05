<script lang="ts">
	import type { Facets } from '#lib/api.ts';
	import {
		emptyFilters,
		hasFilters,
		localInputToUs,
		usToLocalInput,
		type FilterKey,
		type Filters
	} from '#lib/filters.ts';
	import { t } from '#lib/i18n.svelte.ts';

	let {
		filters,
		facets,
		onchange
	}: { filters: Filters; facets: Facets; onchange: (f: Filters) => void } = $props();

	// The search box is debounced; everything else applies at once.
	let q = $state('');
	$effect(() => {
		q = filters.q;
	});
	let timer: ReturnType<typeof setTimeout> | undefined;
	function onSearch(value: string) {
		q = value;
		clearTimeout(timer);
		timer = setTimeout(() => {
			if (value.trim().length === 0 || value.trim().length >= 3) set('q', value);
		}, 350);
	}

	function set(key: FilterKey, value: string) {
		onchange({ ...filters, [key]: value });
	}

	const selects: { key: 'share' | 'user' | 'client_name' | 'client_ip' | 'op'; label: () => string }[] = [
		{ key: 'share', label: () => t('share') },
		{ key: 'user', label: () => t('user') },
		{ key: 'client_name', label: () => t('client_name') },
		{ key: 'client_ip', label: () => t('client_ip') },
		{ key: 'op', label: () => t('op') }
	];

	/** Keep the current value selectable even if it is no longer in the facets. */
	function options(key: (typeof selects)[number]['key']): string[] {
		const list = facets[key];
		const v = filters[key];
		return v && !list.includes(v) ? [v, ...list] : list;
	}

	const field = 'w-full rounded border border-line bg-surface px-2 py-1.5 text-sm';
</script>

<section aria-label={t('filters')} class="grid grid-cols-2 gap-2 sm:grid-cols-3 lg:grid-cols-5 xl:grid-cols-10">
	{#each selects as s (s.key)}
		<label class="block">
			<span class="mb-0.5 block text-xs text-slate-400">{s.label()}</span>
			<select class={field} value={filters[s.key]} onchange={(e) => set(s.key, e.currentTarget.value)}>
				<option value="">{t('all')}</option>
				{#each options(s.key) as v (v)}
					<option value={v}>{v}</option>
				{/each}
			</select>
		</label>
	{/each}

	<label class="block">
		<span class="mb-0.5 block text-xs text-slate-400">{t('result')}</span>
		<select class={field} value={filters.result} onchange={(e) => set('result', e.currentTarget.value)}>
			<option value="">{t('all')}</option>
			<option value="ok">{t('result_ok')}</option>
			<option value="fail">{t('result_fail')}</option>
		</select>
	</label>

	<label class="block">
		<span class="mb-0.5 block text-xs text-slate-400">{t('from')}</span>
		<input
			class={field}
			type="datetime-local"
			value={usToLocalInput(filters.from)}
			onchange={(e) => set('from', localInputToUs(e.currentTarget.value))}
		/>
	</label>
	<label class="block">
		<span class="mb-0.5 block text-xs text-slate-400">{t('to')}</span>
		<input
			class={field}
			type="datetime-local"
			value={usToLocalInput(filters.to)}
			onchange={(e) => set('to', localInputToUs(e.currentTarget.value))}
		/>
	</label>

	<label class="col-span-2 block">
		<span class="mb-0.5 block text-xs text-slate-400">{t('search')}</span>
		<input
			class={field}
			type="search"
			placeholder={t('searchHint')}
			value={q}
			oninput={(e) => onSearch(e.currentTarget.value)}
		/>
	</label>
</section>

{#if hasFilters(filters)}
	<button class="mt-2 text-sm text-teal-300 underline" onclick={() => onchange(emptyFilters())}>
		{t('clearFilters')}
	</button>
{/if}
