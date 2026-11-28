<script lang="ts">
	import { onMount } from 'svelte';
	import { apiFetch } from '#lib/api';

	type CodRow = {
		id: string;
		number: string;
		name: string;
		phone: string;
		total_cents: number;
		status: string;
		risk_score: number;
		risk_flags: string[];
		created_at: string;
	};

	type ReturnRow = {
		id: string;
		order_id: string;
		status: string;
		reason: string;
		resolution: string;
		refund_cents: number;
	};

	type ReviewRow = {
		id: string;
		product_id: string;
		author: string;
		rating: number;
		title: string;
		status: string;
	};

	type OutboxRow = { id: string; channel: string; recipient: string; status: string; attempts: number };
	type HookRow = { id: string; url: string; events: string[]; active: boolean };
	type PromotionRow = { id: string; name: string; code: string; kind: string; value: number; active: boolean };

	let loading = $state(true);
	let error = $state('');
	let notice = $state('');
	let busy = $state('');

	let cod = $state<CodRow[]>([]);
	let returns = $state<ReturnRow[]>([]);
	let reviews = $state<ReviewRow[]>([]);
	let notifications = $state<OutboxRow[]>([]);
	let hooks = $state<HookRow[]>([]);
	let promotions = $state<PromotionRow[]>([]);
	let analytics = $state<Record<string, unknown> | null>(null);

	async function load(): Promise<void> {
		loading = true;
		error = '';
		try {
			const [codData, returnData, reviewData, notifyData, hookData, promoData, analyticsData] =
				await Promise.all([
					apiFetch<{ orders: CodRow[] }>('/plugins/storeops/admin/cod/queue?limit=20'),
					apiFetch<{ returns: ReturnRow[] }>('/plugins/storeops/admin/returns'),
					apiFetch<{ reviews: ReviewRow[] }>('/plugins/storeops/admin/reviews?status=pending'),
					apiFetch<{ items: OutboxRow[] }>('/plugins/storeops/admin/notifications/outbox'),
					apiFetch<{ items: HookRow[] }>('/plugins/storeops/admin/webhooks'),
					apiFetch<{ promotions: PromotionRow[] }>('/plugins/storeops/admin/promotions'),
					apiFetch<Record<string, unknown>>('/plugins/storeops/admin/analytics/summary?days=30')
				]);
			cod = codData.orders;
			returns = returnData.returns;
			reviews = reviewData.reviews;
			notifications = notifyData.items;
			hooks = hookData.items;
			promotions = promoData.promotions;
			analytics = analyticsData;
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'The operations data could not be loaded.';
		} finally {
			loading = false;
		}
	}

	async function act(label: string, path: string, body: unknown): Promise<void> {
		busy = label;
		notice = '';
		error = '';
		try {
			await apiFetch(path, { method: 'PATCH', body });
			notice = 'Saved.';
			await load();
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'The change could not be saved.';
		} finally {
			busy = '';
		}
	}

	async function dispatch(label: string, path: string): Promise<void> {
		busy = label;
		notice = '';
		error = '';
		try {
			const result = await apiFetch<{ sent: number; failed: number }>(path, { method: 'POST' });
			notice = `${result.sent} sent, ${result.failed} failed.`;
			await load();
		} catch (caught) {
			error = caught instanceof Error ? caught.message : 'The dispatch failed.';
		} finally {
			busy = '';
		}
	}

	onMount(() => {
		void load();
	});
</script>

<svelte:head>
	<title>Store operations | Azahar</title>
</svelte:head>

<div class="admin-page">
	<header class="a-page-head">
		<div>
			<p class="a-page-sub">Cash on delivery, returns, growth and delivery operations</p>
			<h1 class="a-page-title">Store operations</h1>
		</div>
		<button class="a-btn a-btn-secondary" type="button" onclick={load} disabled={loading}>
			Refresh
		</button>
	</header>

	{#if notice}<p class="a-notice a-notice-success">{notice}</p>{/if}
	{#if error}<p class="a-form-error">{error}</p>{/if}

	<section class="a-panel">
		<div class="a-panel-head">
			<h2>COD confirmation</h2>
			<span class="a-muted-sm">{cod.length} newest orders</span>
		</div>
		<div class="a-panel-body">
			{#if loading}<p class="a-muted">Loading…</p>{:else if cod.length === 0}<p class="a-empty">No orders waiting.</p>{:else}
				<div class="a-table-scroll">
					<table class="a-table">
						<thead><tr><th>Order</th><th>Customer</th><th>Total</th><th>Risk</th><th>Status</th><th></th></tr></thead>
						<tbody>
							{#each cod as row (row.id)}
								<tr>
									<td class="a-order-number">{row.number}</td>
									<td>{row.name}<span class="a-cell-label">{row.phone}</span></td>
									<td class="a-num">{row.total_cents / 100} DZD</td>
									<td class="a-num">
										{row.risk_score}
										{#if row.risk_flags.length > 0}
											<span class="a-cell-label">{row.risk_flags.join(', ')}</span>
										{/if}
									</td>
									<td>{row.status}</td>
									<td>
										<div class="row-actions">
											<button class="a-btn a-btn-table a-btn-primary" type="button" disabled={busy !== ''} onclick={() => act('cod', `/plugins/storeops/admin/cod/orders/${row.id}`, { status: 'confirmed', note: '' })}>Confirm</button>
											<button class="a-btn a-btn-table a-btn-danger" type="button" disabled={busy !== ''} onclick={() => act('cod', `/plugins/storeops/admin/cod/orders/${row.id}`, { status: 'refused', note: '' })}>Refuse</button>
										</div>
									</td>
								</tr>
							{/each}
						</tbody>
					</table>
				</div>
			{/if}
		</div>
	</section>

	<section class="a-panel">
		<div class="a-panel-head">
			<h2>Returns and exchanges</h2>
			<span class="a-muted-sm">{returns.length} records</span>
		</div>
		<div class="a-panel-body">
			{#if returns.length === 0}<p class="a-empty">No returns yet.</p>{:else}
				<div class="a-table-scroll">
					<table class="a-table">
						<thead><tr><th>Return</th><th>Order</th><th>Reason</th><th>Resolution</th><th>Status</th><th></th></tr></thead>
						<tbody>
							{#each returns as row (row.id)}
								<tr>
									<td class="a-order-number">{row.id}</td>
									<td>{row.order_id}</td>
									<td>{row.reason}</td>
									<td>{row.resolution}</td>
									<td>{row.status}</td>
									<td>
										<div class="row-actions">
											{#if row.status === 'requested'}
												<button class="a-btn a-btn-table a-btn-primary" type="button" disabled={busy !== ''} onclick={() => act('return', `/plugins/storeops/admin/returns/${row.id}`, { status: 'approved', note: '' })}>Approve</button>
												<button class="a-btn a-btn-table a-btn-danger" type="button" disabled={busy !== ''} onclick={() => act('return', `/plugins/storeops/admin/returns/${row.id}`, { status: 'rejected', note: '' })}>Reject</button>
											{:else if row.status === 'approved'}
												<button class="a-btn a-btn-table" type="button" disabled={busy !== ''} onclick={() => act('return', `/plugins/storeops/admin/returns/${row.id}`, { status: 'in_transit', note: '' })}>In transit</button>
											{:else if row.status === 'in_transit'}
												<button class="a-btn a-btn-table" type="button" disabled={busy !== ''} onclick={() => act('return', `/plugins/storeops/admin/returns/${row.id}`, { status: 'received', note: '' })}>Received</button>
											{:else if row.status === 'received'}
												<button class="a-btn a-btn-table a-btn-primary" type="button" disabled={busy !== ''} onclick={() => act('return', `/plugins/storeops/admin/returns/${row.id}`, { status: 'restocked', note: '' })}>Restock</button>
											{/if}
										</div>
									</td>
								</tr>
							{/each}
						</tbody>
					</table>
				</div>
			{/if}
		</div>
	</section>

	<section class="a-panel">
		<div class="a-panel-head">
			<h2>Review moderation</h2>
			<span class="a-muted-sm">{reviews.length} pending</span>
		</div>
		<div class="a-panel-body">
			{#if reviews.length === 0}<p class="a-empty">Nothing to moderate.</p>{:else}
				<ul class="ops-list">
					{#each reviews as row (row.id)}
						<li>
							<div><strong>{row.title || 'Untitled review'}</strong><span class="a-cell-label">{row.author} · {row.rating}/5 · {row.product_id}</span></div>
							<div class="row-actions">
								<button class="a-btn a-btn-table a-btn-primary" type="button" disabled={busy !== ''} onclick={() => act('review', `/plugins/storeops/admin/reviews/${row.id}`, { status: 'approved' })}>Approve</button>
								<button class="a-btn a-btn-table a-btn-danger" type="button" disabled={busy !== ''} onclick={() => act('review', `/plugins/storeops/admin/reviews/${row.id}`, { status: 'rejected' })}>Reject</button>
							</div>
						</li>
					{/each}
				</ul>
			{/if}
		</div>
	</section>

	<section class="ops-grid">
		<div class="a-panel">
			<div class="a-panel-head"><h2>Promotions</h2><span class="a-muted-sm">{promotions.length}</span></div>
			<div class="a-panel-body">
				{#if promotions.length === 0}<p class="a-empty">No promotions.</p>{:else}
					<ul class="ops-list">
						{#each promotions as row (row.id)}
							<li><div><strong>{row.name}</strong><span class="a-cell-label">{row.code} · {row.kind} · {row.value}</span></div><span class="a-muted-sm">{row.active ? 'Active' : 'Off'}</span></li>
						{/each}
					</ul>
				{/if}
			</div>
		</div>

		<div class="a-panel">
			<div class="a-panel-head"><h2>Notifications</h2><button class="a-btn a-btn-secondary" type="button" disabled={busy !== ''} onclick={() => dispatch('notify', '/plugins/storeops/admin/notifications/dispatch')}>Dispatch</button></div>
			<div class="a-panel-body">
				{#if notifications.length === 0}<p class="a-empty">Outbox is empty.</p>{:else}
					<ul class="ops-list">
						{#each notifications.slice(0, 8) as row (row.id)}
							<li><div><strong>{row.channel}</strong><span class="a-cell-label">{row.recipient}</span></div><span class="a-muted-sm">{row.status} · {row.attempts}</span></li>
						{/each}
					</ul>
				{/if}
			</div>
		</div>

		<div class="a-panel">
			<div class="a-panel-head"><h2>Webhooks</h2><button class="a-btn a-btn-secondary" type="button" disabled={busy !== ''} onclick={() => dispatch('hooks', '/plugins/storeops/admin/webhooks/dispatch')}>Dispatch</button></div>
			<div class="a-panel-body">
				{#if hooks.length === 0}<p class="a-empty">No endpoints.</p>{:else}
					<ul class="ops-list">
						{#each hooks as row (row.id)}
							<li><div><strong>{row.url}</strong><span class="a-cell-label">{row.events.join(', ')}</span></div><span class="a-muted-sm">{row.active ? 'Active' : 'Off'}</span></li>
						{/each}
					</ul>
				{/if}
			</div>
		</div>

		<div class="a-panel">
			<div class="a-panel-head"><h2>Analytics, 30 days</h2></div>
			<div class="a-panel-body">
				{#if analytics}<pre class="ops-json">{JSON.stringify(analytics, null, 2)}</pre>{:else}<p class="a-empty">No events yet.</p>{/if}
			</div>
		</div>
	</section>
</div>

<style>
	.row-actions {
		display: flex;
		gap: 6px;
		flex-wrap: wrap;
	}

	.ops-grid {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(280px, 1fr));
		gap: 18px;
	}

	.ops-list {
		display: grid;
		gap: 12px;
		margin: 0;
		padding: 0;
		list-style: none;
	}

	.ops-list li {
		display: flex;
		align-items: start;
		justify-content: space-between;
		gap: 12px;
		padding-bottom: 10px;
		border-bottom: 1px solid var(--line);
	}

	.ops-list li:last-child {
		padding-bottom: 0;
		border-bottom: 0;
	}

	.ops-list strong {
		display: block;
		font-size: 14px;
	}

	.ops-json {
		max-height: 240px;
		margin: 0;
		overflow: auto;
		font-size: 12px;
	}
</style>
