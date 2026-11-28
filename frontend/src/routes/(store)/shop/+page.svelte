<script lang="ts">
	import { goto } from '$app/navigation';
	import ProductCard from '#lib/components/ProductCard.svelte';
	import Dropdown from '#lib/components/Dropdown.svelte';
	import { categoryLabel } from '#lib/i18n';
	import type { PageData } from './$types';

	let { data }: { data: PageData } = $props();

	// svelte-ignore state_referenced_locally
	let query = $state(data.filters.q);
	// svelte-ignore state_referenced_locally
	let concern = $state(data.filters.concern);
	// svelte-ignore state_referenced_locally
	let sort = $state<string>(data.filters.sort);
	let filtersOpen = $state(false);

	const filters = $derived(data.filters);
	const activeCategory = $derived(filters.category);
	const activeFilterCount = $derived(
		[
			data.theme.concerns_enabled ? filters.concern : '',
			filters.q,
			filters.sort && filters.sort !== 'featured' ? filters.sort : ''
		].filter(Boolean).length
	);
	const hasFilters = $derived(Boolean(filters.category) || activeFilterCount > 0);

	const concernOptions = [
		{ value: '', label: 'All' },
		{ value: 'dry', label: 'Dry' },
		{ value: 'sensitive', label: 'Sensitive' },
		{ value: 'dull', label: 'Dull' },
		{ value: 'oily', label: 'Oily' },
		{ value: 'tired', label: 'Tired' }
	];

	const sortOptions = [
		{ value: 'featured', label: 'Featured' },
		{ value: 'price_asc', label: 'Price, low to high' },
		{ value: 'price_desc', label: 'Price, high to low' },
		{ value: 'new', label: 'Newest' }
	];

	$effect(() => {
		query = data.filters.q;
		concern = data.filters.concern;
		sort = data.filters.sort;
	});

	function changeConcern(value: string): void {
		concern = value;
	}

	function changeSort(value: string): void {
		sort = value;
	}
	const countLabel = $derived(
		`${data.products.length} ${data.products.length === 1 ? 'product' : 'products'}`
	);

	type FilterKey = 'category' | 'concern' | 'q' | 'sort';

	function hrefFor(next: Partial<Record<FilterKey, string>>): string {
		const merged = { ...filters, q: query, concern, sort, ...next };
		const params = new URLSearchParams();
		if (merged.category) params.set('category', merged.category);
		if (data.theme.concerns_enabled && merged.concern) params.set('concern', merged.concern);
		if (merged.q) params.set('q', merged.q);
		if (merged.sort && merged.sort !== 'featured') params.set('sort', merged.sort);
		const search = params.toString();
		return search ? `/shop?${search}` : '/shop';
	}

	function applyFilters(event: SubmitEvent): void {
		event.preventDefault();
		const form = event.currentTarget as HTMLFormElement;
		const values = new FormData(form);
		const params = new URLSearchParams();

		for (const key of ['category', 'concern', 'q', 'sort'] as const) {
			const value = values.get(key);
			if (typeof value !== 'string') continue;
			const trimmed = value.trim();
			if (!trimmed) continue;
			if (key === 'sort' && trimmed === 'featured') continue;
			params.set(key, trimmed);
		}

		const search = params.toString();
		filtersOpen = false;
		void goto(search ? `/shop?${search}` : '/shop');
	}
</script>

<svelte:head>
	<title>{data.theme.shop_title} | {data.theme.brand_name}</title>
	<meta
		name="description"
		content={data.theme.concerns_enabled
			? `Browse the ${data.theme.brand_name} shelf. Filter by category, concern and price.`
			: `Browse the ${data.theme.brand_name} shelf. Filter by category and price.`}
	/>
	<meta property="og:title" content={`${data.theme.shop_title} | ${data.theme.brand_name}`} />
	<meta
		property="og:description"
		content={data.theme.concerns_enabled
			? `Browse the ${data.theme.brand_name} shelf. Filter by category, concern and price.`
			: `Browse the ${data.theme.brand_name} shelf. Filter by category and price.`}
	/>
	<meta property="og:type" content="website" />
</svelte:head>

<div class="wrap page-head">
	<h1>{data.theme.shop_title}</h1>
	<p class="lead">{data.theme.shelf_heading}</p>
	{#if !data.apiDown}
		<p class="shelf-meta">
			<span class="shelf-count meta">{countLabel}</span>
			{#if hasFilters}
				<a class="text-link clear-filters" href="/shop">Clear filters</a>
			{/if}
		</p>
	{/if}
</div>

<div class="wrap">
	{#if !data.apiDown}
		<div class="filter-row">
			<div class="filter-group categories" role="group" aria-labelledby="category-label">
				<span class="filter-label" id="category-label">Category</span>
				<div class="chips">
					<a
						class="chip"
						href={hrefFor({ category: '' })}
						aria-current={!activeCategory ? 'page' : undefined}
						onclick={() => (filtersOpen = false)}
					>
						All
					</a>
					{#each data.categories as category (category.slug)}
						<a
							class="chip"
							href={hrefFor({ category: category.slug })}
							aria-current={activeCategory === category.slug ? 'page' : undefined}
							onclick={() => (filtersOpen = false)}
						>
							{categoryLabel(category.slug, category.name)}
						</a>
					{/each}
				</div>
			</div>

			<button
				class="btn btn-secondary btn-small filter-toggle"
				type="button"
				aria-expanded={filtersOpen}
				aria-controls="shop-filters"
				onclick={() => (filtersOpen = !filtersOpen)}
			>
				{filtersOpen ? 'Hide filters' : 'Filter and sort'}
				{#if activeFilterCount > 0}
					<span class="filter-count" aria-hidden="true">{activeFilterCount}</span>
					<span class="sr-only">
						{activeFilterCount === 1 ? '1 active filter' : `${activeFilterCount} active filters`}
					</span>
				{/if}
			</button>

			<form
				id="shop-filters"
				class="filter-form"
				data-open={filtersOpen}
				method="GET"
				action="/shop"
				onsubmit={applyFilters}
			>
				{#if filters.category}
					<input type="hidden" name="category" value={filters.category} />
				{/if}
				{#if data.theme.concerns_enabled}
					<input type="hidden" name="concern" value={concern} />
				{/if}
				<input type="hidden" name="sort" value={sort} />
				<div class="filter-field filter-search">
					<label for="q">Search</label>
					<input
						class="filter-input"
						id="q"
						name="q"
						type="search"
						bind:value={query}
						placeholder="Fig, clay, oil"
						autocomplete="off"
					/>
				</div>

				{#if data.theme.concerns_enabled}
					<div class="filter-field">
						<span class="filter-label" id="concern-label">Concern</span>
						<Dropdown
							id="concern"
							label="Concern"
							labelId="concern-label"
							value={concern}
							options={concernOptions}
							onchange={changeConcern}
						/>
					</div>
				{/if}

				<div class="filter-field">
					<span class="filter-label" id="sort-label">Sort</span>
					<Dropdown
						id="sort"
						label="Sort"
						labelId="sort-label"
						value={sort}
						options={sortOptions}
						onchange={changeSort}
					/>
				</div>

				<button class="btn btn-secondary btn-small filter-submit" type="submit">
					Apply filters
				</button>
			</form>
		</div>
	{/if}

	{#if data.apiDown}
		<div class="empty-state shop-state">
			<p class="meta">Shelf offline</p>
			<h2>The shelf could not load.</h2>
			<p class="muted">The shop API is not answering. Nothing in your bag was lost.</p>
			<a class="btn btn-secondary" href="/shop">Reload the shelf</a>
		</div>
	{:else if data.products.length === 0}
		<div class="empty-state shop-state">
			<p class="meta">No match</p>
			<h2>No products match this shelf.</h2>
			<p class="muted">Clear the filters to see everything on the shelf.</p>
			<a class="btn btn-secondary" href="/shop">Show the whole shelf</a>
		</div>
	{:else}
		<h2 class="sr-only">Products</h2>
		<div class="product-grid shop-grid">
			{#each data.products as product (product.id)}
				<ProductCard {product} />
			{/each}
		</div>
	{/if}
</div>

<style>
	.shelf-meta {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 4px 18px;
		margin-top: 14px;
	}

	.shelf-count {
		margin-top: 0;
	}

	.clear-filters {
		font-size: 13px;
	}

	.categories {
		align-items: center;
		gap: 12px;
	}

	.filter-label {
		font-family: var(--font-mono);
		font-size: 12px;
		color: var(--muted);
	}

	.chips {
		display: flex;
		flex-wrap: wrap;
		gap: 6px;
	}

	.chip {
		display: inline-flex;
		align-items: center;
		min-height: 44px;
	}

	.chip[aria-current='page'] {
		background: var(--accent);
		border-color: var(--accent);
		color: var(--accent-ink);
	}

	.filter-toggle {
		display: none;
	}

	.filter-count {
		font-family: var(--font-mono);
		font-size: 11px;
		line-height: 1;
		color: var(--muted);
	}

	.filter-form {
		display: flex;
		flex-wrap: wrap;
		align-items: end;
		gap: 14px;
	}

	.filter-field {
		display: grid;
		gap: 4px;
		min-width: 160px;
	}

	.filter-search {
		min-width: 190px;
	}

	.filter-input {
		width: 100%;
		min-height: 44px;
		padding: 8px 12px;
		border: 1px solid var(--line-strong);
		border-radius: var(--radius);
		background: transparent;
		font-size: 13px;
	}

	.filter-input:focus-visible {
		border-color: var(--accent);
		box-shadow: 0 0 0 3px color-mix(in oklab, var(--accent) 22%, transparent);
		outline: 2px solid var(--accent);
		outline-offset: 1px;
	}

	.filter-submit {
		min-height: 44px;
	}

	.shop-grid {
		padding-top: 44px;
	}

	.shop-grid :global(.product-add) {
		min-height: 44px;
	}

	.shop-state {
		margin-top: 0;
		border-top: 0;
	}

	@media (max-width: 720px) {
		.filter-toggle {
			display: inline-flex;
			justify-content: space-between;
			width: 100%;
		}

		.filter-form {
			display: none;
			width: 100%;
			padding: 16px;
			border: 1px solid var(--line);
			border-radius: var(--radius);
			background: var(--surface);
		}

		.filter-form[data-open='true'] {
			display: flex;
			flex-direction: column;
			align-items: stretch;
			gap: 14px;
		}

		.filter-field,
		.filter-search {
			min-width: 0;
		}

		.filter-submit {
			width: 100%;
		}
	}

	@media (max-width: 560px) {
		.shop-grid {
			padding-top: 34px;
		}
	}
</style>
