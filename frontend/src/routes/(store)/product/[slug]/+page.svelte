<script lang="ts">
	import { page } from '$app/state';
	import { apiFetch } from '#lib/api';
	import ProductCard from '#lib/components/ProductCard.svelte';
	import { auth } from '#lib/stores/auth.svelte';
	import ProductImage from '#lib/components/ProductImage.svelte';
	import AddToBag from '#lib/components/store/AddToBag.svelte';
	import { money } from '#lib/format';
import { categoryLabel } from '#lib/i18n';
	import { pluginFieldLabel, pluginSummary } from '#lib/i18n';
	import type { PageData } from './$types';

	let { data }: { data: PageData } = $props();

	const product = $derived(data.product);
	const related = $derived(data.related);
	const currentPrice = $derived(product.effective_price_cents ?? product.price_cents);
	const wasPrice = $derived(
		product.on_sale
			? product.price_cents
			: product.compare_at_cents !== null && product.compare_at_cents > product.price_cents
				? product.compare_at_cents
				: null
	);
	const saleEnds = $derived(
		product.on_sale && product.sale_ends_at ? saleEndLabel(product.sale_ends_at) : ''
	);

	function saleEndLabel(value: string): string {
		const date = new Date(value);
		if (Number.isNaN(date.getTime())) return '';
		const months = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];
		return `${date.getUTCDate()} ${months[date.getUTCMonth()]}`;
	}
	const extraImages = $derived(product.gallery.filter((src) => src !== product.image));
	const pluginDetails = $derived(
		product.option_schema
			.filter((field) => field.type !== 'select')
			.map((field) => ({ field, values: product.attributes[field.key] ?? [] }))
			.filter((entry) => entry.values.length > 0)
	);

	type Review = {
		id: string;
		author: string;
		rating: number;
		title: string;
		body: string;
		created_at: string;
	};
	let reviews = $state<Review[]>([]);
	let reviewSummary = $state<{ average_rating: number; count: number }>({ average_rating: 0, count: 0 });
	let reviewRating = $state('5');
	let reviewTitle = $state('');
	let reviewBody = $state('');
	let reviewBusy = $state(false);
	let reviewNotice = $state('');
	let reviewError = $state('');
	let reviewGeneration = 0;

	async function submitReview(event: SubmitEvent): Promise<void> {
		event.preventDefault();
		const generation = reviewGeneration;
		reviewBusy = true;
		reviewNotice = '';
		reviewError = '';
		try {
			await apiFetch(`/plugins/storeops/products/${encodeURIComponent(product.id)}/reviews`, {
				method: 'POST',
				body: {
					rating: Number(reviewRating),
					title: reviewTitle.trim(),
					body: reviewBody.trim()
				}
			});
			if (generation !== reviewGeneration) return;
			reviewTitle = '';
			reviewBody = '';
			reviewNotice = 'Thanks. Your review is waiting for moderation.';
		} catch (error) {
			if (generation !== reviewGeneration) return;
			reviewError = error instanceof Error ? error.message : 'The review could not be sent.';
		} finally {
			if (generation === reviewGeneration) reviewBusy = false;
		}
	}

	$effect(() => {
		const productId = product.id;
		const generation = ++reviewGeneration;

		reviews = [];
		reviewSummary = { average_rating: 0, count: 0 };
		reviewRating = '5';
		reviewTitle = '';
		reviewBody = '';
		reviewBusy = false;
		reviewNotice = '';
		reviewError = '';

		apiFetch<{ reviews: Review[]; average_rating: number; count: number }>(
			`/plugins/storeops/products/${encodeURIComponent(productId)}/reviews`
		)
			.then((data) => {
				if (generation !== reviewGeneration) return;
				reviews = data.reviews;
				reviewSummary = { average_rating: data.average_rating, count: data.count };
			})
			.catch(() => {
				// Reviews are optional; the product page must still render.
			});
	});
</script>

<svelte:head>
	<title>{product.name} | {data.theme.brand_name}</title>
	<meta name="description" content={product.description || product.subtitle} />
	<meta property="og:title" content={`${product.name} | ${data.theme.brand_name}`} />
	<meta property="og:description" content={product.description || product.subtitle} />
	<meta property="og:type" content="product" />
	<meta property="og:image" content={`${page.url.origin}${product.image}`} />
</svelte:head>

<div class="wrap">
	<nav class="crumbs" aria-label="Breadcrumb">
		<a href="/">Home</a>
		<span aria-hidden="true">/</span>
		<a href="/shop">Shop</a>
		<span aria-hidden="true">/</span>
		<a href={`/shop?category=${product.category.slug}`}>{categoryLabel(product.category.slug, product.category.name)}</a>
		<span aria-hidden="true">/</span>
		<span aria-current="page">{product.name}</span>
	</nav>

	<div class="product-detail">
		<div class="product-gallery">
			<ProductImage
				src={product.image}
				alt={product.name}
				width={1200}
				height={1500}
				sizes="(max-width: 900px) 100vw, 58vw"
				priority
			/>
			{#if extraImages.length > 0}
				<div class="gallery-extra">
					{#each extraImages as src, index (src)}
						<ProductImage
							{src}
							alt={`${product.name}, view ${index + 2}`}
							width={1200}
							height={1500}
							sizes="(max-width: 900px) 50vw, 28vw"
						/>
					{/each}
				</div>
			{/if}
		</div>

		<div class="product-info">
			<div>
				<h1>{product.name}</h1>
				<p class="product-subtitle">{product.subtitle}</p>
			</div>

			<div class="price-row">
				<span class="price">{money(currentPrice, product.currency)}</span>
				{#if wasPrice !== null}
					<span class="price-was">Was {money(wasPrice, product.currency)}</span>
				{/if}
				{#if saleEnds}
					<span class="sale-note">Sale ends {saleEnds}</span>
				{/if}
			</div>

			<p class="product-desc">{product.description}</p>

			{#if product.plugin_id !== 'core' && product.plugin_summary}
				<p class="plugin-note">{pluginSummary(product.plugin_id, product.plugin_summary)}</p>
			{/if}

			{#key product.id}
				<AddToBag {product} />
			{/key}

			{#each pluginDetails as entry (entry.field.key)}
				{#if entry.field.type === 'textarea'}
					<section class="detail-section" aria-labelledby={`detail-${entry.field.key}`}>
						<h2 class="meta" id={`detail-${entry.field.key}`}>{pluginFieldLabel(entry.field.key, entry.field.label)}</h2>
						<p>{entry.values[0]}</p>
					</section>
				{:else if entry.field.type === 'list'}
					<section class="detail-section" aria-labelledby={`detail-${entry.field.key}`}>
						<h2 class="meta" id={`detail-${entry.field.key}`}>{pluginFieldLabel(entry.field.key, entry.field.label)}</h2>
						<ul class="ingredient-tags">
							{#each entry.values as value (value)}
								<li>{value}</li>
							{/each}
						</ul>
					</section>
				{/if}
			{/each}

			<dl class="spec-list">
				{#each pluginDetails as entry (entry.field.key)}
					{#if entry.field.type === 'text'}
						<div class="spec">
							<dt>{pluginFieldLabel(entry.field.key, entry.field.label)}</dt>
							<dd>{entry.values[0]}</dd>
						</div>
					{/if}
				{/each}
				<div class="spec">
					<dt>Category</dt>
					<dd>
						<a class="spec-link" href={`/shop?category=${product.category.slug}`}>
							{categoryLabel(product.category.slug, product.category.name)}
						</a>
					</dd>
				</div>
			</dl>
		</div>
	</div>
</div>

<section class="reviews" aria-labelledby="reviews-title">
	<div class="reviews-head">
		<h2 id="reviews-title">Reviews</h2>
		{#if reviewSummary.count > 0}
			<p class="reviews-score">
				{reviewSummary.average_rating.toFixed(1)} / 5 · {reviewSummary.count} review{reviewSummary.count === 1 ? '' : 's'}
			</p>
		{/if}
	</div>
	{#if reviews.length === 0}
		<p class="muted">No reviews yet.</p>
	{:else}
		<ul class="review-list">
			{#each reviews as review (review.id)}
				<li>
					<div class="review-meta">
						<strong>{review.author}</strong>
						<span role="img" aria-label={`${review.rating} out of 5`}>{'★'.repeat(review.rating)}{'☆'.repeat(5 - review.rating)}</span>
					</div>
					{#if review.title}<h3>{review.title}</h3>{/if}
					{#if review.body}<p>{review.body}</p>{/if}
				</li>
			{/each}
		</ul>
	{/if}
	<div class="review-form">
		{#if auth.user}
			<h3>Write a review</h3>
			<form onsubmit={submitReview}>
				<label>Rating
					<select bind:value={reviewRating}>
						<option value="5">5</option>
						<option value="4">4</option>
						<option value="3">3</option>
						<option value="2">2</option>
						<option value="1">1</option>
					</select>
				</label>
				<label>Title<input type="text" maxlength="120" bind:value={reviewTitle} /></label>
				<label>Review<textarea rows="4" maxlength="2000" bind:value={reviewBody}></textarea></label>
				{#if reviewError}<p class="review-error" role="alert">{reviewError}</p>{/if}
				{#if reviewNotice}<p class="review-notice" role="status">{reviewNotice}</p>{/if}
				<button class="btn btn-primary" type="submit" disabled={reviewBusy}>
					{reviewBusy ? 'Sending…' : 'Submit review'}
				</button>
			</form>
		{:else}
			<p class="review-signin"><a href="/account">Sign in</a> to write a review.</p>
		{/if}
	</div>
</section>

{#if related.length > 0}
	<section class="related" aria-labelledby="related-title">
		<div class="wrap">
			<div class="section-head">
				<div>
					<p class="meta">The rest of the shelf</p>
					<h2 id="related-title">More from the shelf</h2>
				</div>
				<a class="text-link" href="/shop">See the whole shelf</a>
			</div>

			<div class="product-grid related-grid">
				{#each related as item (item.id)}
					<ProductCard product={item} />
				{/each}
			</div>
		</div>
	</section>
{/if}

<style>
	.crumbs {
		align-items: center;
	}

	.crumbs a {
		display: inline-flex;
		align-items: center;
		min-height: 44px;
	}

	.product-detail {
		padding-top: 12px;
	}

	.product-info h1 {
		max-width: 18ch;
	}

	.product-subtitle {
		margin-top: 10px;
		font-size: 18px;
		color: var(--muted);
	}

	.product-desc {
		max-width: 46ch;
		color: var(--muted);
	}

	.plugin-note {
		max-width: 46ch;
		padding: 10px 12px;
		border-left: 2px solid var(--accent);
		background: var(--surface);
		font-size: 13px;
	}

	.gallery-extra {
		display: grid;
		grid-template-columns: repeat(2, minmax(0, 1fr));
		gap: 16px;
	}

	.detail-section {
		display: grid;
		gap: 10px;
		padding-top: 20px;
		border-top: 1px solid var(--line);
	}

	.detail-section p {
		max-width: 46ch;
		white-space: pre-line;
	}

	.ingredient-tags {
		display: grid;
		gap: 0;
		margin: 0;
		padding: 0;
		list-style: none;
	}

	.ingredient-tags li {
		padding: 8px 0;
		border-bottom: 1px solid var(--line);
		font-size: 14px;
	}

	.ingredient-tags li:last-child {
		border-bottom: 0;
	}

	.spec-list {
		margin: 0;
	}

	.spec-link {
		display: inline-flex;
		align-items: center;
		min-height: 44px;
		text-decoration: underline;
		text-underline-offset: 3px;
	}

	.sale-note {
		color: var(--accent);
		font-family: var(--font-mono);
		font-size: 12px;
	}

	.related {
		padding-bottom: 72px;
	}

	.related :global(.text-link) {
		min-height: 44px;
	}

	.related-grid :global(.product-add) {
		min-height: 44px;
	}

	.related-grid {
		grid-template-columns: repeat(3, minmax(0, 1fr));
	}

	@media (max-width: 1080px) {
		.related-grid {
			grid-template-columns: repeat(2, minmax(0, 1fr));
		}
	}

	@media (max-width: 560px) {
		.related-grid {
			grid-template-columns: 1fr;
		}
	}
</style>
