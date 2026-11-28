<script lang="ts">
	import { money } from '#lib/format';
	import { cart } from '#lib/stores/cart.svelte';
	import { toast } from '#lib/stores/toast.svelte';
	import Dropdown from '#lib/components/Dropdown.svelte';
	import { t, type TranslationKey } from '#lib/i18n';
	import type { Product } from '#lib/types';
	import type { PageData } from './$types';

	type PartProduct = {
		id: string;
		slug: string;
		name: string;
		subtitle: string;
		description: string;
		price_cents: number;
		sale_price_cents: number | null;
		sale_starts_at: string;
		sale_ends_at: string;
		effective_price_cents: number;
		on_sale: boolean;
		currency: string;
		image: string;
		stock: number;
		plugin_id: string;
		attributes: Record<string, string[]>;
		category: { slug: string; name: string; plugin_id: string };
	};

	type PartCategory = {
		slug: string;
		name: string;
		products: PartProduct[];
	};

	type Slot = {
		slug: string;
		labelKey: TranslationKey;
		required: boolean;
	};

	let { data }: { data: PageData } = $props();

	const slots: Slot[] = [
		{ slug: 'cpus', labelKey: 'pcb.slot.cpu', required: true },
		{ slug: 'motherboards', labelKey: 'pcb.slot.motherboard', required: true },
		{ slug: 'memory', labelKey: 'pcb.slot.memory', required: true },
		{ slug: 'storage', labelKey: 'pcb.slot.storage', required: true },
		{ slug: 'psus', labelKey: 'pcb.slot.psu', required: true },
		{ slug: 'cases', labelKey: 'pcb.slot.case', required: true },
		{ slug: 'gpus', labelKey: 'pcb.slot.gpu', required: false },
		{ slug: 'cooling', labelKey: 'pcb.slot.cooling', required: false }
	];

	const slotGroups: { id: string; titleKey: TranslationKey; slots: Slot[] }[] = [
		{
			id: 'required-parts',
			titleKey: 'pcb.groupRequired',
			slots: slots.filter((slot) => slot.required)
		},
		{
			id: 'optional-parts',
			titleKey: 'pcb.groupOptional',
			slots: slots.filter((slot) => !slot.required)
		}
	];

	const specUnits: Record<string, string> = {
		tdp_watts: 'W',
		wattage_watts: 'W',
		length_mm: 'mm',
		max_gpu_length_mm: 'mm'
	};

	const specFields: { key: string; labelKey: TranslationKey }[] = [
		{ key: 'socket', labelKey: 'pcb.spec.socket' },
		{ key: 'memory_type', labelKey: 'pcb.spec.memory' },
		{ key: 'form_factor', labelKey: 'pcb.spec.formFactor' },
		{ key: 'interface', labelKey: 'pcb.spec.interface' },
		{ key: 'tdp_watts', labelKey: 'pcb.spec.tdp' },
		{ key: 'wattage_watts', labelKey: 'pcb.spec.wattage' },
		{ key: 'length_mm', labelKey: 'pcb.spec.length' },
		{ key: 'max_gpu_length_mm', labelKey: 'pcb.spec.maxGpu' },
		{ key: 'supported_form_factor', labelKey: 'pcb.spec.boardSizes' }
	];

	const optionFields: Record<string, string[]> = {
		cpus: ['socket', 'tdp_watts'],
		gpus: ['length_mm', 'tdp_watts'],
		motherboards: ['socket', 'memory_type', 'form_factor'],
		memory: ['memory_type'],
		storage: ['interface'],
		psus: ['wattage_watts'],
		cases: ['supported_form_factor', 'max_gpu_length_mm'],
		cooling: ['socket']
	};

	let selections = $state<Record<string, string>>({});

	const categories = $derived(
		new Map<string, PartCategory>(
			data.categories.map((category) => [category.slug, category] as const)
		)
	);

	const chosen = $derived.by(() => {
		const picked: Record<string, PartProduct | undefined> = {};
		for (const slot of slots) {
			const products = categories.get(slot.slug)?.products ?? [];
			picked[slot.slug] = products.find((product) => product.id === selections[slot.slug]);
		}
		return picked;
	});

	const selectedProducts = $derived(
		slots
			.map((slot) => chosen[slot.slug])
			.filter((product): product is PartProduct => product !== undefined)
	);

	const missingRequired = $derived(
		slots
			.filter((slot) => slot.required && !chosen[slot.slug])
			.map((slot) => t(slot.labelKey))
	);

	const total = $derived(
		selectedProducts.reduce(
			(sum, product) => sum + (product.effective_price_cents ?? product.price_cents),
			0
		)
	);
	const currency = $derived(selectedProducts[0]?.currency ?? 'DZD');

	const blockers = $derived.by(() => {
		const reasons: string[] = [];
		if (missingRequired.length > 0) {
			reasons.push(t('pcb.reason.missingRequired', { parts: missingRequired.join(', ') }));
		}

		const cpu = chosen['cpus'];
		const board = chosen['motherboards'];
		const memory = chosen['memory'];
		const psu = chosen['psus'];
		const pcCase = chosen['cases'];
		const gpu = chosen['gpus'];
		const cooling = chosen['cooling'];

		const cpuSocket = firstAttribute(cpu, 'socket');
		const boardSocket = firstAttribute(board, 'socket');
		if (cpu && !cpuSocket) {
			reasons.push(t('pcb.reason.missingSocket', { product: cpu.name }));
		}
		if (board && !boardSocket) {
			reasons.push(t('pcb.reason.missingSocket', { product: board.name }));
		}
		if (
			cpu &&
			board &&
			cpuSocket &&
			boardSocket &&
			normalize(cpuSocket) !== normalize(boardSocket)
		) {
			reasons.push(
				t('pcb.reason.socketMismatch', {
					cpu: cpu.name,
					cpuSocket,
					board: board.name,
					boardSocket
				})
			);
		}

		const memoryType = firstAttribute(memory, 'memory_type');
		const boardMemory = firstAttribute(board, 'memory_type');
		if (memory && !memoryType) {
			reasons.push(t('pcb.reason.missingMemory', { product: memory.name }));
		}
		if (board && !boardMemory) {
			reasons.push(t('pcb.reason.missingMemory', { product: board.name }));
		}
		if (
			memory &&
			board &&
			memoryType &&
			boardMemory &&
			normalize(memoryType) !== normalize(boardMemory)
		) {
			reasons.push(
				t('pcb.reason.memoryMismatch', {
					memory: memory.name,
					memoryType,
					board: board.name,
					boardMemory
				})
			);
		}

		if (psu && cpu) {
			const wattage = numberAttribute(psu, 'wattage_watts');
			const cpuTdp = numberAttribute(cpu, 'tdp_watts');
			const gpuTdp = numberAttribute(gpu, 'tdp_watts');
			if (cpuTdp === null) {
				reasons.push(t('pcb.reason.missingTdp', { product: cpu.name }));
			}
			if (gpu && gpuTdp === null) {
				reasons.push(t('pcb.reason.missingTdp', { product: gpu.name }));
			}
			const needed = (cpuTdp ?? 0) + (gpuTdp ?? 0) + 150;
			if (wattage === null) {
				reasons.push(t('pcb.reason.missingWattage', { product: psu.name }));
			} else if (wattage < needed) {
				reasons.push(
					t('pcb.reason.psuShort', { psu: psu.name, wattage, needed })
				);
			}
		}

		const boardForm = firstAttribute(board, 'form_factor');
		const caseForms = listAttribute(pcCase, 'supported_form_factor');
		if (board && !boardForm) {
			reasons.push(t('pcb.reason.missingForm', { product: board.name }));
		}
		if (pcCase && caseForms.length === 0) {
			reasons.push(t('pcb.reason.missingCaseForms', { product: pcCase.name }));
		}
		if (
			board &&
			pcCase &&
			boardForm &&
			caseForms.length > 0 &&
			!caseForms.some((form) => normalize(form) === normalize(boardForm))
		) {
			reasons.push(
				t('pcb.reason.formMismatch', {
					board: board.name,
					boardForm,
					case: pcCase.name,
					caseForms: displayAttribute(pcCase, 'supported_form_factor')
				})
			);
		}

		const gpuLength = numberAttribute(gpu, 'length_mm');
		const maxGpuLength = numberAttribute(pcCase, 'max_gpu_length_mm');
		if (gpu && gpuLength === null) {
			reasons.push(t('pcb.reason.missingGpuLength', { product: gpu.name }));
		}
		if (gpu && pcCase && maxGpuLength === null) {
			reasons.push(t('pcb.reason.missingCaseMaxGpu', { product: pcCase.name }));
		}
		if (
			gpu &&
			pcCase &&
			gpuLength !== null &&
			maxGpuLength !== null &&
			gpuLength > maxGpuLength
		) {
			reasons.push(
				t('pcb.reason.gpuTooLong', {
					gpu: gpu.name,
					gpuLength,
					case: pcCase.name,
					maxLength: maxGpuLength
				})
			);
		}

		const coolingSockets = listAttribute(cooling, 'socket');
		if (cooling && coolingSockets.length === 0) {
			reasons.push(t('pcb.reason.missingCooling', { product: cooling.name }));
		}
		if (
			cooling &&
			cpu &&
			cpuSocket &&
			coolingSockets.length > 0 &&
			!coolingSockets.some((socket) => normalize(socket) === normalize(cpuSocket))
		) {
			reasons.push(
				t('pcb.reason.coolingMismatch', {
					cooling: cooling.name,
					sockets: coolingSockets.join(', '),
					socket: cpuSocket,
					cpu: cpu.name
				})
			);
		}

		return reasons;
	});

	const canAdd = $derived(blockers.length === 0);

	function normalize(value: string): string {
		return value.trim().toLowerCase();
	}

	function firstAttribute(product: PartProduct | undefined, key: string): string {
		const values = product?.attributes?.[key] ?? [];
		for (const value of values) {
			const trimmed = value.trim();
			if (trimmed) return trimmed;
		}
		return '';
	}

	function displayAttribute(product: PartProduct | undefined, key: string): string {
		return (product?.attributes?.[key] ?? [])
			.map((value) => value.trim())
			.filter(Boolean)
			.join(', ');
	}

	function listAttribute(product: PartProduct | undefined, key: string): string[] {
		return (product?.attributes?.[key] ?? [])
			.flatMap((value) => value.split(','))
			.map((value) => value.trim())
			.filter(Boolean);
	}

	function numberAttribute(product: PartProduct | undefined, key: string): number | null {
		const raw = firstAttribute(product, key);
		if (!raw) return null;
		const parsed = Number.parseFloat(raw);
		return Number.isFinite(parsed) ? parsed : null;
	}

	function specValue(key: string, value: string): string {
		const unit = specUnits[key];
		if (!unit) return value;
		return value.toLowerCase().endsWith(unit.toLowerCase()) ? value : `${value} ${unit}`;
	}

	function specRows(product: PartProduct): { label: string; value: string }[] {
		const rows: { label: string; value: string }[] = [];
		for (const field of specFields) {
			const value = displayAttribute(product, field.key);
			if (!value) continue;
			rows.push({ label: t(field.labelKey), value: specValue(field.key, value) });
		}
		return rows;
	}

	function optionLabel(product: PartProduct, slotSlug: string): string {
		const details: string[] = [];
		for (const key of optionFields[slotSlug] ?? []) {
			const value = displayAttribute(product, key);
			if (value) details.push(specValue(key, value));
		}
		const price = money(product.effective_price_cents ?? product.price_cents, product.currency);
		return details.length > 0
			? `${product.name} · ${price} · ${details.join(' · ')}`
			: `${product.name} · ${price}`;
	}

	function productsFor(slot: Slot): PartProduct[] {
		return categories.get(slot.slug)?.products ?? [];
	}

	function toCartProduct(part: PartProduct): Product {
		return {
			...part,
			option_schema: [],
			sale_price_cents: part.sale_price_cents,
			sale_starts_at: part.sale_starts_at,
			sale_ends_at: part.sale_ends_at,
			effective_price_cents: part.effective_price_cents,
			on_sale: part.on_sale,
			compare_at_cents: null,
			size: '',
			concerns: [],
			ingredients: [],
			how_to: '',
			gallery: [],
			featured: false,
			active: true,
			plugin_name: t('pcb.pluginName'),
			plugin_summary: t('pcb.pluginSummary')
		};
	}

	function addBuild(): void {
		if (!canAdd) return;
		let added = 0;
		for (const part of selectedProducts) {
			if (cart.add(toCartProduct(part), 1)) added += 1;
		}
		toast.show(t('pcb.added', { count: added }), '/cart', t('pcb.viewBag'));
	}
</script>

<svelte:head>
	<title>{t('pcb.seoTitle', { brand: data.theme.brand_name })}</title>
	<meta
		name="description"
		content={t('pcb.seoDescription')}
	/>
	<meta property="og:title" content={t('pcb.seoTitle', { brand: data.theme.brand_name })} />
	<meta
		property="og:description"
		content={t('pcb.seoOgDescription')}
	/>
	<meta property="og:type" content="website" />
</svelte:head>

<div class="wrap page-head">
	<p class="meta">{t('pcb.kicker')}</p>
	<h1>{t('pcb.title')}</h1>
	<p class="lead">{t('pcb.lead')}</p>
</div>

{#if data.apiDown}
	<div class="wrap">
		<div class="empty-state build-state">
			<p class="meta">{t('pcb.offlineKicker')}</p>
			<h2>{t('pcb.offlineTitle')}</h2>
			<p class="muted">{t('pcb.offlineBody')}</p>
			<button class="btn btn-secondary" type="button" onclick={() => location.reload()}>
				{t('pcb.reload')}
			</button>
		</div>
	</div>
{:else}
	<div class="wrap builder-layout">
		<div class="parts">
			{#each slotGroups as group (group.id)}
				<section class="part-group" aria-labelledby={group.id}>
					<div class="group-head">
						<h2 id={group.id}>{t(group.titleKey)}</h2>
						<span class="meta">{t('pcb.slots', { count: group.slots.length })}</span>
					</div>

					<div class="slot-grid">
						{#each group.slots as slot (slot.slug)}
							{@const products = productsFor(slot)}
							{@const available = products.filter((product) => product.stock > 0)}
							{@const picked = chosen[slot.slug]}
							<fieldset class="slot">
								<legend>
									{t(slot.labelKey)}
									<span class="meta">{t(slot.required ? 'pcb.required' : 'pcb.optional')}</span>
								</legend>

								{#if products.length === 0}
									<p class="slot-empty muted">{t('pcb.empty', { part: t(slot.labelKey) })}</p>
								{:else if available.length === 0}
									<p class="slot-empty muted">{t('pcb.soldOut')}</p>
								{:else}
									<Dropdown
										id={`slot-${slot.slug}`}
										class="builder-dropdown"
										label={t('pcb.choose', { part: t(slot.labelKey) })}
										value={selections[slot.slug] ?? ''}
										options={[
											{ value: '', label: t('pcb.choose', { part: t(slot.labelKey) }) },
											...available.map((product) => ({
												value: product.id,
												label: optionLabel(product, slot.slug)
											}))
										]}
										onchange={(value) => {
											selections = { ...selections, [slot.slug]: value };
										}}
									/>

									{#if picked}
										{@const specs = specRows(picked)}
										<div class="chosen">
											<div class="chosen-head">
												<span class="chosen-name">{picked.name}</span>
												<span class="chosen-price">
													{money(
														picked.effective_price_cents ?? picked.price_cents,
														picked.currency
													)}
												</span>
											</div>
											{#if specs.length > 0}
												<ul class="specs">
													{#each specs as spec (spec.label)}
														<li>
															<span class="spec-label">{spec.label}</span>
															<span>{spec.value}</span>
														</li>
													{/each}
												</ul>
											{/if}
										</div>
									{/if}
								{/if}
							</fieldset>
						{/each}
					</div>
				</section>
			{/each}
		</div>

		<aside class="summary" aria-labelledby="summary-title">
			<h2 id="summary-title">{t('pcb.summary')}</h2>

			<dl class="build-lines">
				{#each slots as slot (slot.slug)}
					{@const picked = chosen[slot.slug]}
					<div class="build-line">
						<dt>{t(slot.labelKey)}</dt>
						<dd>
							{#if picked}
								<span class="build-name">{picked.name}</span>
								<span class="build-price">
									{money(
										picked.effective_price_cents ?? picked.price_cents,
										picked.currency
									)}
								</span>
							{:else}
								<span class="build-missing">
									{t(slot.required ? 'pcb.notChosenRequired' : 'pcb.notChosen')}
								</span>
							{/if}
						</dd>
					</div>
				{/each}
			</dl>

			<div class="summary-total">
				<span>{t('pcb.total')}</span>
				<span>{money(total, currency)}</span>
			</div>

			<p class="meta">{t('pcb.oneEach')}</p>

			{#if blockers.length > 0}
				<div class="blockers" role="status">
					<h3>{t('pcb.blockers')}</h3>
					<ul>
						{#each blockers as reason}
							<li>{reason}</li>
						{/each}
					</ul>
				</div>
				<button class="btn btn-primary btn-block" type="button" disabled>
					{t('pcb.add')}
				</button>
			{:else}
				<p class="ready">
					<span class="meta">{t('pcb.ready')}</span>
					{t('pcb.readyBody')}
				</p>
				<button class="btn btn-primary btn-block" type="button" onclick={addBuild}>
					{t('pcb.add')}
				</button>
			{/if}

			<a class="text-link summary-link" href="/cart">{t('pcb.viewBag')}</a>
		</aside>
	</div>
{/if}

<style>
	.build-state {
		margin-top: 0;
		border-top: 0;
	}

	.builder-layout {
		display: grid;
		grid-template-columns: minmax(0, 1.65fr) minmax(300px, 0.85fr);
		gap: clamp(32px, 5vw, 72px);
		align-items: start;
		padding-bottom: 100px;
	}

	.parts {
		display: grid;
		gap: 42px;
	}

	.group-head {
		display: flex;
		align-items: baseline;
		justify-content: space-between;
		gap: 16px;
		padding-bottom: 14px;
		border-bottom: 1px solid var(--line);
	}

	.group-head h2 {
		font-size: clamp(24px, 2.8vw, 34px);
	}

	.slot-grid {
		display: grid;
		grid-template-columns: repeat(2, minmax(0, 1fr));
		gap: 14px;
		padding-top: 14px;
	}

	.slot {
		display: grid;
		gap: 12px;
		align-content: start;
		min-width: 0;
		margin: 0;
		padding: 16px;
		border: 1px solid var(--line);
		border-radius: var(--radius);
	}

	.slot legend {
		padding: 0 6px;
		font-family: var(--font-mono);
		font-size: 12px;
		line-height: 1.4;
		color: var(--ink);
	}

	.slot legend .meta {
		margin-left: 6px;
	}

	.slot :global(.builder-dropdown) {
		width: 100%;
	}

	.slot :global(.builder-dropdown .dropdown-trigger) {
		width: 100%;
		min-height: 44px;
		font-size: 13px;
	}

	.slot-empty {
		font-size: 13px;
	}

	.chosen {
		display: grid;
		gap: 8px;
		padding-top: 12px;
		border-top: 1px solid var(--line);
	}

	.chosen-head {
		display: flex;
		align-items: baseline;
		justify-content: space-between;
		gap: 12px;
	}

	.chosen-name {
		font-size: 14px;
		font-weight: 500;
		overflow-wrap: anywhere;
	}

	.chosen-price {
		font-family: var(--font-mono);
		font-size: 12px;
		white-space: nowrap;
	}

	.specs {
		display: flex;
		flex-wrap: wrap;
		gap: 4px 14px;
		margin: 0;
		padding: 0;
		list-style: none;
		font-size: 11px;
		line-height: 1.4;
		color: var(--muted);
	}

	.specs li {
		display: flex;
		gap: 5px;
	}

	.spec-label {
		font-family: var(--font-mono);
	}

	.build-lines {
		display: grid;
		gap: 8px;
		margin: 0;
	}

	.build-line {
		display: grid;
		grid-template-columns: 82px minmax(0, 1fr);
		gap: 2px 10px;
		padding-bottom: 8px;
		border-bottom: 1px solid var(--line);
	}

	.build-line dt {
		font-family: var(--font-mono);
		font-size: 11px;
		line-height: 1.4;
		color: var(--muted);
	}

	.build-line dd {
		display: flex;
		justify-content: space-between;
		gap: 10px;
		margin: 0;
		font-size: 13px;
		line-height: 1.4;
	}

	.build-name {
		overflow-wrap: anywhere;
	}

	.build-price {
		font-family: var(--font-mono);
		font-size: 12px;
		white-space: nowrap;
	}

	.build-missing {
		color: var(--muted);
	}

	.blockers {
		display: grid;
		gap: 8px;
		padding: 12px 14px;
		border: 1px solid var(--line-strong);
		border-radius: var(--radius);
	}

	.blockers h3 {
		font-size: 14px;
		letter-spacing: -0.01em;
	}

	.blockers ul {
		display: grid;
		gap: 6px;
		margin: 0;
		padding-left: 18px;
		font-size: 13px;
		line-height: 1.45;
	}

	.ready {
		font-size: 13px;
		line-height: 1.45;
		color: var(--muted);
	}

	.summary-link {
		justify-content: flex-start;
	}

	@media (max-width: 900px) {
		.builder-layout {
			grid-template-columns: 1fr;
			gap: 40px;
			padding-bottom: 72px;
		}

		.summary {
			position: static;
		}
	}

	@media (max-width: 560px) {
		.slot-grid {
			grid-template-columns: 1fr;
			gap: 12px;
		}

		.slot {
			padding: 14px;
		}

		.build-line {
			grid-template-columns: 72px minmax(0, 1fr);
		}
	}
</style>
