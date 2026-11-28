<script lang="ts">
	import { t } from '#lib/i18n';
	import type { StorefrontTheme } from '#lib/theme/storefront';
	import { DEFAULT_THEME } from '#lib/theme/storefront';

	let { theme = DEFAULT_THEME }: { theme?: StorefrontTheme } = $props();
</script>

<footer class="closing">
	<div class="wrap">
		<p class="closing-word" aria-hidden="true">{theme.brand_name}</p>

		<div class="closing-grid">
			<div>
				<p class="closing-note">{theme.footer_note}</p>
				<p class="meta" style="margin-top: 18px;">
					<a href={`mailto:${theme.contact_email}`}>{theme.contact_email}</a>
				</p>
			</div>

			<div class="footer-group">
				<h3>{t('footer.shop')}</h3>
				<a href="/shop">{theme.shop_title}</a>
				<a href="/about">{theme.house_label}</a>
				<a href="/contact">{t('footer.contact')}</a>
			</div>

			<div class="footer-group">
				<h3>{t('footer.practical')}</h3>
				<a href="/policies/shipping">{t('footer.shipping')}</a>
				<a href="/policies/returns">{t('footer.returns')}</a>
				<a href="/policies/privacy">{t('footer.privacy')}</a>
				<a href="/policies/terms">{t('footer.terms')}</a>
				<a href="/credits">{t('footer.credits')}</a>
			</div>
		</div>

		<div class="footer-base">
			<span>© 2026 {theme.brand_name}.</span>
			<span>{theme.footer_credit}</span>
		</div>
	</div>
</footer>
