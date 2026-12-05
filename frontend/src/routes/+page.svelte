<script lang="ts">
	import { goto } from '$app/navigation';
	import Dashboard from '#lib/components/Dashboard.svelte';
	import { t } from '#lib/i18n.svelte.ts';
	import { refreshSession, session } from '#lib/session.svelte.ts';

	let error = $state(false);

	async function check() {
		error = false;
		try {
			if (!(await refreshSession())) goto('/login');
		} catch {
			error = true;
		}
	}
	check();
</script>

<svelte:head>
	<title>{t('title')}</title>
</svelte:head>

{#if session.user}
	<Dashboard />
{:else if error}
	<main class="grid min-h-screen place-items-center p-4">
		<div class="text-center" role="alert">
			<p class="mb-3">{t('unknownError')}</p>
			<button class="rounded bg-teal-600 px-4 py-2 font-semibold hover:bg-teal-500" onclick={check}>
				{t('retry')}
			</button>
		</div>
	</main>
{:else}
	<p class="p-8 text-center text-slate-400" role="status">{t('loading')}</p>
{/if}
