<script lang="ts">
	import '../app.css';
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { setUnauthorizedHandler } from '#lib/api.ts';
	import { i18n } from '#lib/i18n.svelte.ts';
	import { session } from '#lib/session.svelte.ts';

	let { children } = $props();

	setUnauthorizedHandler(() => {
		session.user = null;
		if (page.url.pathname !== '/login') goto('/login');
	});

	$effect(() => {
		document.documentElement.lang = i18n.locale;
	});
</script>

{@render children()}
