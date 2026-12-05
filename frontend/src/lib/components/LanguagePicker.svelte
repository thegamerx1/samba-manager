<script lang="ts">
	import { i18n, LOCALE_NAMES, t, type Locale } from '#lib/i18n.svelte.ts';
	const locales = Object.keys(LOCALE_NAMES) as Locale[];
</script>

<label class="text-sm">
	<span class="sr-only">{t('language')}</span>
	<select
		class="rounded border border-line bg-surface px-2 py-1"
		value={i18n.locale}
		onchange={(e) => (i18n.locale = e.currentTarget.value as Locale)}
	>
		{#each locales as l (l)}
			<option value={l}>{LOCALE_NAMES[l]}</option>
		{/each}
	</select>
</label>
