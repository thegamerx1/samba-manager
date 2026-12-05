<script lang="ts">
	import type { AuditEvent } from '#lib/api.ts';
	import { formatTime, hexMask } from '#lib/format.ts';
	import { i18n, t } from '#lib/i18n.svelte.ts';

	let { event, onclose }: { event: AuditEvent | null; onclose: () => void } = $props();
	let dialog: HTMLDialogElement | undefined = $state();

	$effect(() => {
		if (event && dialog && !dialog.open) dialog.showModal();
		if (!event && dialog?.open) dialog.close();
	});

	const rows = $derived(
		event
			? ([
					[t('eventId'), String(event.id)],
					[t('time'), formatTime(event.ts_us, i18n.locale)],
					[t('user'), event.user],
					[t('client'), `${event.client_name} (${event.client_ip})`],
					[t('share'), event.share],
					[t('op'), event.op],
					[t('result'), event.success ? t('ok') : t('fail')],
					[t('failReason'), event.fail_reason ?? ''],
					[t('path'), [event.path, event.path2].filter(Boolean).join(' → ')],
					[t('accessMask'), hexMask(event.access_mask)],
					[t('extra'), event.extra.join(' | ')]
				] as const).filter(([, v]) => v !== '')
			: []
	);
</script>

<dialog
	bind:this={dialog}
	onclose={onclose}
	aria-labelledby="detail-title"
	class="m-auto w-full max-w-2xl rounded-lg border border-line bg-panel p-0 text-slate-100 backdrop:bg-black/60"
>
	{#if event}
		<div class="p-5">
			<div class="mb-4 flex items-center justify-between">
				<h2 id="detail-title" class="text-lg font-semibold">{t('details')}</h2>
				<button class="rounded px-2 py-1 hover:bg-surface" onclick={() => dialog?.close()}>{t('close')}</button>
			</div>
			<dl class="grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1 text-sm">
				{#each rows as [k, v] (k)}
					<dt class="text-slate-400">{k}</dt>
					<dd class="break-all">{v}</dd>
				{/each}
			</dl>
			<h3 class="mt-4 mb-1 text-sm text-slate-400">{t('rawLine')}</h3>
			<pre class="overflow-x-auto rounded bg-surface p-2 text-xs whitespace-pre-wrap break-all">{event.raw}</pre>
		</div>
	{/if}
</dialog>
