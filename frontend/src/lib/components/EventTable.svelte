<script lang="ts">
	import type { AuditEvent } from '#lib/api.ts';
	import { formatTime } from '#lib/format.ts';
	import { i18n, t } from '#lib/i18n.svelte.ts';

	let { items, onselect }: { items: AuditEvent[]; onselect: (e: AuditEvent) => void } = $props();
</script>

<div class="overflow-x-auto rounded border border-line">
	<table class="w-full text-left text-sm">
		<thead class="bg-panel text-xs uppercase text-slate-400">
			<tr>
				<th scope="col" class="px-3 py-2">{t('time')}</th>
				<th scope="col" class="px-3 py-2">{t('user')}</th>
				<th scope="col" class="px-3 py-2">{t('client')}</th>
				<th scope="col" class="px-3 py-2">{t('share')}</th>
				<th scope="col" class="px-3 py-2">{t('op')}</th>
				<th scope="col" class="px-3 py-2">{t('result')}</th>
				<th scope="col" class="px-3 py-2">{t('path')}</th>
			</tr>
		</thead>
		<tbody>
			{#each items as e (e.id)}
				<tr class="border-t border-line align-top hover:bg-panel/60">
					<td class="px-3 py-1.5 whitespace-nowrap">
						<button class="font-mono text-xs text-sky-300 hover:underline" onclick={() => onselect(e)}>
							{formatTime(e.ts_us, i18n.locale)}
						</button>
					</td>
					<td class="px-3 py-1.5 whitespace-nowrap">{e.user}</td>
					<td class="px-3 py-1.5 whitespace-nowrap">
						{e.client_name}
						<span class="text-xs text-slate-400">{e.client_ip}</span>
					</td>
					<td class="px-3 py-1.5 whitespace-nowrap">{e.share}</td>
					<td class="px-3 py-1.5 whitespace-nowrap">
						{e.op}
						{#if e.op === 'create_file'}
							{#each e.extra as tag (tag)}
								<span class="ml-1 rounded-full bg-slate-700 px-1.5 text-xs">{tag}</span>
							{/each}
						{/if}
					</td>
					<td class="px-3 py-1.5 whitespace-nowrap">
						{#if e.success}
							<span class="text-emerald-300">{t('ok')}</span>
						{:else}
							<span class="font-semibold text-red-300" title={e.fail_reason ?? ''}>{t('fail')}</span>
						{/if}
					</td>
					<td class="px-3 py-1.5 font-mono text-xs break-all">
						{e.path ?? ''}
						{#if e.path2}
							<span aria-hidden="true" class="text-teal-300"> → </span>
							<span class="sr-only">→</span>{e.path2}
						{/if}
					</td>
				</tr>
			{/each}
		</tbody>
	</table>
</div>
