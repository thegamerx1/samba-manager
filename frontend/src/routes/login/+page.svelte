<script lang="ts">
	import { goto } from '$app/navigation';
	import { api, ApiError } from '#lib/api.ts';
	import LanguagePicker from '#lib/components/LanguagePicker.svelte';
	import { t } from '#lib/i18n.svelte.ts';
	import { refreshSession, session } from '#lib/session.svelte.ts';

	let username = $state('');
	let password = $state('');
	let busy = $state(false);
	let error = $state('');

	// Already logged in (e.g. another tab): go straight to the dashboard.
	refreshSession()
		.then((user) => {
			if (user) goto('/');
		})
		.catch(() => {});

	async function submit(e: SubmitEvent) {
		e.preventDefault();
		busy = true;
		error = '';
		try {
			const me = await api.login(username, password);
			session.user = me.username;
			password = '';
			await goto('/');
		} catch (err) {
			if (err instanceof ApiError && err.code === 'bad_credentials') error = t('invalidCredentials');
			else if (err instanceof ApiError && err.status === 429)
				error = t('tooManyAttempts', { n: err.retryAfter ?? 60 });
			else error = t('unknownError');
		} finally {
			busy = false;
		}
	}
</script>

<svelte:head>
	<title>{t('login')} · {t('title')}</title>
</svelte:head>

<main class="grid min-h-screen place-items-center p-4">
	<form
		class="w-full max-w-sm space-y-4 rounded-lg border border-line bg-panel p-6 shadow-lg"
		onsubmit={submit}
	>
		<div class="flex items-center justify-between gap-4">
			<h1 class="text-xl font-semibold">{t('title')}</h1>
			<LanguagePicker />
		</div>

		{#if error}
			<p class="rounded border border-red-400 bg-red-950 px-3 py-2 text-sm text-red-200" role="alert">
				{error}
			</p>
		{/if}

		<label class="block">
			<span class="mb-1 block text-sm text-slate-300">{t('username')}</span>
			<!-- svelte-ignore a11y_autofocus -->
			<input
				class="w-full rounded border border-line bg-surface px-3 py-2"
				bind:value={username}
				autocomplete="username"
				autofocus
				required
				disabled={busy}
			/>
		</label>
		<label class="block">
			<span class="mb-1 block text-sm text-slate-300">{t('password')}</span>
			<input
				class="w-full rounded border border-line bg-surface px-3 py-2"
				type="password"
				bind:value={password}
				autocomplete="current-password"
				required
				disabled={busy}
			/>
		</label>
		<button
			class="w-full rounded bg-teal-600 py-2 font-semibold hover:bg-teal-500 disabled:opacity-60"
			type="submit"
			disabled={busy}
		>
			{busy ? t('loading') : t('login')}
		</button>
	</form>
</main>
