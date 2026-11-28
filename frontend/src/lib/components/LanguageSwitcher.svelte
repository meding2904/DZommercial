<script lang="ts">
	import { LOCALES, locale, localeNames, t, type Locale } from '#lib/i18n';

	let { class: className = '' }: { class?: string } = $props();

	const id = $props.id();

	function choose(event: Event & { currentTarget: HTMLSelectElement }): void {
		locale.set(event.currentTarget.value as Locale);
	}
</script>

<div class="lang-switch {className}">
	<label class="sr-only" for={`${id}-select`}>{t('lang.label')}</label>
	<select id={`${id}-select`} class="lang-select" value={locale.current} onchange={choose}>
		{#each LOCALES as code}
			<option value={code}>{localeNames[code]}</option>
		{/each}
	</select>
	<svg class="lang-caret" viewBox="0 0 12 12" aria-hidden="true">
		<path d="m2.5 4.5 3.5 3.5 3.5-3.5" />
	</svg>
</div>
