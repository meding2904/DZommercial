<script lang="ts">
	import { page } from '$app/state';
	import LanguageSwitcher from '#lib/components/LanguageSwitcher.svelte';
	import { t } from '#lib/i18n';
	import { auth } from '#lib/stores/auth.svelte';
	import { cart } from '#lib/stores/cart.svelte';
	import { storeTheme } from '#lib/stores/storeTheme.svelte';
	import { DEFAULT_THEME, type StorefrontTheme } from '#lib/theme/storefront';
	import type { StorefrontPage } from '#lib/types';

	let {
		theme = DEFAULT_THEME,
		pages = []
	}: { theme?: StorefrontTheme; pages?: StorefrontPage[] } = $props();
	let menu = $state<HTMLDialogElement | null>(null);
	let menuOpen = $state(false);

	const links = $derived([
		{ href: '/shop', label: theme.shop_title },
		{ href: '/about', label: theme.house_label },
		...pages.map((page) => ({ href: page.path, label: page.label })),
		{ href: '/contact', label: t('nav.contact') }
	]);

	const bagLabel = $derived(
		t(cart.count === 1 ? 'cart.bagOne' : 'cart.bagOther', { count: cart.count })
	);

	const themeLabel = $derived(
		storeTheme.current === 'dark' ? t('header.themeToLight') : t('header.themeToDark')
	);

	function isCurrent(href: string): boolean {
		return page.url.pathname === href || page.url.pathname.startsWith(`${href}/`);
	}

	function openMenu(): void {
		menu?.showModal();
		menuOpen = true;
		document.body.classList.add('menu-open');
	}

	function closeMenu(): void {
		menu?.close();
		menuOpen = false;
		document.body.classList.remove('menu-open');
	}
</script>

<header class="site-header">
	<div class="wrap header-inner">
		<a class="wordmark" href="/" aria-label={t('header.home', { brand: theme.brand_name })}
			>{theme.brand_name}<span>.</span></a
		>

		<nav class="site-nav" aria-label={t('nav.main')}>
			{#each links as link}
				<a
					href={link.href}
					aria-current={isCurrent(link.href) ? 'page' : undefined}
				>
					{link.label}
				</a>
			{/each}
		</nav>

		<div class="header-tools">
			<button
				class="theme-toggle"
				type="button"
				onclick={(event) => storeTheme.toggle(event.currentTarget)}
				aria-label={themeLabel}
				title={themeLabel}
				disabled={storeTheme.busy}
			>
				<svg
					class="theme-icon theme-icon-moon"
					viewBox="0 0 24 24"
					fill="none"
					stroke="currentColor"
					stroke-width="1.6"
					stroke-linecap="round"
					stroke-linejoin="round"
					aria-hidden="true"
				>
					<path d="M20.5 14.2A8.5 8.5 0 0 1 9.8 3.5a8.5 8.5 0 1 0 10.7 10.7Z" />
				</svg>
				<svg
					class="theme-icon theme-icon-sun"
					viewBox="0 0 24 24"
					fill="none"
					stroke="currentColor"
					stroke-width="1.6"
					stroke-linecap="round"
					stroke-linejoin="round"
					aria-hidden="true"
				>
					<circle cx="12" cy="12" r="4" />
					<path
						d="M12 2.5v2M12 19.5v2M2.5 12h2M19.5 12h2M5.3 5.3l1.4 1.4M17.3 17.3l1.4 1.4M18.7 5.3l-1.4 1.4M6.7 17.3l-1.4 1.4"
					/>
				</svg>
			</button>
			<LanguageSwitcher class="header-lang" />
			<a class="text-link" href="/account">{auth.user ? auth.user.name.split(' ')[0] : t('account.account')}</a>
			<a class="bag-link" href="/cart" aria-label={bagLabel}>
				<span>{t('cart.bag')}</span>
				{#key cart.count}
					<span class="bag-count" data-pop="true" aria-hidden="true">{cart.count}</span>
				{/key}
			</a>
			<button
				class="menu-btn"
				type="button"
				onclick={openMenu}
				aria-haspopup="dialog"
				aria-expanded={menuOpen}
				aria-controls="site-menu"
			>
				{t('header.menu')}
			</button>
		</div>
	</div>
</header>

<dialog
	id="site-menu"
	class="menu-dialog"
	aria-label={t('header.menu')}
	bind:this={menu}
	onclose={() => {
		menuOpen = false;
		document.body.classList.remove('menu-open');
	}}
>
	<div class="menu-panel">
		<div class="menu-top">
			<a class="wordmark" href="/" onclick={closeMenu} aria-label={t('header.home', { brand: theme.brand_name })}
				>{theme.brand_name}<span>.</span></a
			>
			<button class="menu-close" type="button" onclick={closeMenu}>{t('header.close')}</button>
		</div>
		<nav class="menu-links" aria-label={t('nav.mobile')}>
			{#each links as link}
				<a
					href={link.href}
					aria-current={isCurrent(link.href) ? 'page' : undefined}
					onclick={() => {
						closeMenu();
					}}>{link.label}</a
				>
			{/each}
		</nav>
		<div class="menu-foot">
			<a href="/account" onclick={closeMenu}
				>{auth.user ? t('account.yourAccount') : t('account.signIn')}</a
			>
			<a href="/cart" onclick={closeMenu}>{bagLabel}</a>
			<LanguageSwitcher class="menu-lang" />
		</div>
	</div>
</dialog>
