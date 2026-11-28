<script lang="ts">
	import { onMount } from 'svelte';
	import ProductImage from '#lib/components/ProductImage.svelte';
	import QtyStepper from '#lib/components/QtyStepper.svelte';
	import {
		FREE_SHIPPING_OVER_CENTS,
		SHIPPING_CENTS,
		shippingFor
	} from '#lib/components/store/shipping';
	import { money } from '#lib/format';
	import { t } from '#lib/i18n';
	import { cart } from '#lib/stores/cart.svelte';
	import type { PageData } from './$types';

	let { data }: { data: PageData } = $props();

	let mounted = $state(false);
	let announcement = $state('');
	let notices = $state<Record<string, string>>({});

	onMount(() => {
		mounted = true;

		for (const line of cart.items) {
			if (line.stock < 1) {
				notices = {
					...notices,
					[line.key]: t('cart.outOfStockNotice')
				};
				continue;
			}

			const limit = Math.min(line.stock, 10);
			if (line.quantity > limit) {
				const requested = line.quantity;
				cart.setQty(line.key, limit);
				notices = {
					...notices,
					[line.key]: t('cart.limitNotice', { limit, requested })
				};
			}
		}
	});

	const shipping = $derived(shippingFor(cart.subtotal));
	const total = $derived(cart.subtotal + shipping);
	const hasStockIssue = $derived(
		cart.items.some((line) => line.stock < 1 || line.quantity > line.stock)
	);

	function changeQty(key: string, quantity: number): void {
		cart.setQty(key, quantity);
		const line = cart.items.find((item) => item.key === key);
		if (!line) return;

		if (notices[key]) {
			const next = { ...notices };
			delete next[key];
			notices = next;
		}

		announcement = t('cart.qtyAnnounce', {
			name: line.name,
			quantity: line.quantity,
			subtotal: money(cart.subtotal)
		});
	}

	function remove(key: string): void {
		const line = cart.items.find((item) => item.key === key);
		cart.remove(key);

		if (notices[key]) {
			const next = { ...notices };
			delete next[key];
			notices = next;
		}

		announcement = line
			? t('cart.removedAnnounce', { name: line.name, subtotal: money(cart.subtotal) })
			: t('cart.removed');
	}
</script>

<svelte:head>
	<title>{t('cart.title')} | {data.theme.brand_name}</title>
	<meta
		name="description"
		content="The formulas in your bag, the shipping cost and the cash on delivery total."
	/>
	<meta name="robots" content="noindex" />
</svelte:head>

<div class="wrap page-head">
	<h1>{t('cart.title')}</h1>
	<p class="lead">{t('cart.lead')}</p>
</div>

<p class="sr-only" aria-live="polite" aria-atomic="true">{announcement}</p>

<div class="wrap">
	{#if !mounted}
		<p class="loading">{t('cart.loading')}</p>
	{:else if cart.items.length === 0}
		<div class="empty-state">
			<p class="meta">{t('cart.emptyKicker')}</p>
			<h2>{t('cart.emptyTitle')}</h2>
			<p class="muted">{t('cart.emptyBody')}</p>
			<a class="btn btn-primary" href="/shop">{t('cart.emptyCta')}</a>
		</div>
	{:else}
		<div class="cart-layout">
			<div>
				<h2 class="sr-only">{t('cart.inBag')}</h2>
				<div class="cart-lines">
					{#each cart.items as line (line.key)}
						<article class="cart-line">
							<ProductImage
								src={line.image}
								alt=""
								width={1200}
								height={1500}
								sizes="96px"
							/>

							<div>
								<h3>
									<a class="line-link" href={`/product/${line.slug}`}>{line.name}</a>
								</h3>
								<p class="meta">{line.size}</p>
								{#if line.options_label}
									<p class="meta">{line.options_label}</p>
								{/if}

								{#if notices[line.key]}
									<p class="form-error line-warning" role="status">
										{notices[line.key]}
									</p>
								{/if}

								<div class="cart-line-actions">
									{#if line.stock > 0}
										<QtyStepper
											value={line.quantity}
											max={Math.min(line.stock, 10)}
											label={t('cart.quantityAria', { name: line.name })}
											onchange={(value) => changeQty(line.key, value)}
										/>
									{:else}
										<span class="stock-note">{t('cart.soldOut')}</span>
									{/if}

									<button
										class="link-button remove-btn"
										type="button"
										onclick={() => remove(line.key)}
										aria-label={t('cart.removeAria', { name: line.name })}
									>
										{t('cart.remove')}
									</button>
								</div>
							</div>

							<p class="cart-line-total">
								<span class="sr-only">{t('cart.lineTotal')} </span>
								{money(line.price_cents * line.quantity)}
							</p>
						</article>
					{/each}
				</div>
			</div>

			<aside class="summary" aria-labelledby="summary-title">
				<h2 id="summary-title">{t('cart.summary')}</h2>

				<div class="summary-row">
					<span>{t('summary.subtotal')}</span>
					<span>{money(cart.subtotal)}</span>
				</div>
				<div class="summary-row">
					<span>{t('summary.shipping')}</span>
					<span>{shipping === 0 ? t('summary.free') : money(shipping)}</span>
				</div>

				{#if shipping === 0}
					<p class="meta">{t('summary.freeOnOrder')}</p>
				{:else}
					<p class="meta">
						{t('summary.shippingNote', {
							price: money(SHIPPING_CENTS),
							threshold: money(FREE_SHIPPING_OVER_CENTS)
						})}
					</p>
				{/if}

				<div class="summary-total">
					<span>{t('summary.total')}</span>
					<span>{money(total)}</span>
				</div>

				<p class="muted cash-note">{t('cart.cashNote')}</p>

				{#if hasStockIssue}
					<p class="form-error" role="status">
						{t('cart.soldOutWarning')}
					</p>
					<button class="btn btn-primary btn-block" type="button" disabled>
						{t('cart.continue')}
					</button>
				{:else}
					<a class="btn btn-primary btn-block" href="/checkout">{t('cart.continue')}</a>
				{/if}

				<a class="text-link continue-link" href="/shop">{t('cart.addAnother')}</a>
			</aside>
		</div>
	{/if}
</div>

<style>
	.line-link {
		display: inline-flex;
		align-items: center;
		min-height: 44px;
		text-decoration: underline;
		text-underline-offset: 3px;
	}

	.line-warning {
		margin-top: 10px;
		padding: 8px 10px;
		font-size: 13px;
	}

	.remove-btn {
		display: inline-flex;
		align-items: center;
		min-height: 44px;
	}

	.cart-line :global(.qty button) {
		width: 44px;
	}

	.cash-note {
		font-size: 13px;
	}

	.continue-link {
		justify-content: center;
		min-height: 44px;
	}
</style>
