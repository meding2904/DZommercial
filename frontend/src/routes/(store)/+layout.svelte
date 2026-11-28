<script lang="ts">
	import { onMount } from 'svelte';
	import { afterNavigate } from '$app/navigation';
	import { trackEvent } from '#lib/analytics';
	import Header from '#lib/components/Header.svelte';
	import Footer from '#lib/components/Footer.svelte';
	import Toast from '#lib/components/Toast.svelte';
	import { locale, t } from '#lib/i18n';
	import { auth } from '#lib/stores/auth.svelte';
	import { themeCss } from '#lib/theme/storefront';
	import type { LayoutProps } from './$types';

	let { children, data }: LayoutProps = $props();

	const theme = $derived(data.theme);
	const pages = $derived(data.pages ?? []);

	onMount(() => {
		auth.refresh();
	});

	afterNavigate(({ to }) => {
		if (to?.route.id) trackEvent('page_view');
	});

	// The document follows the chosen storefront language. Leaving the storefront
	// (the admin is not translated) puts the document back to English.
	$effect(() => {
		locale.apply();
		return () => locale.clear();
	});
</script>

<svelte:head>
	{@html `<style>${themeCss(theme)}</style>`}
	<meta name="theme-color" content={theme.light.ground} />
</svelte:head>

<a class="skip-link" href="#main">{t('header.skip')}</a>
<Header {theme} {pages} />
<main id="main">
	{@render children()}
</main>
<Footer {theme} />
<Toast />
