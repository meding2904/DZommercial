import { browser } from '$app/env';
import type { Locale } from './index';

export const LOCALE_STORAGE_KEY = 'azahar_locale';

const SUPPORTED: Locale[] = ['en', 'fr', 'ar'];

export function isLocale(value: unknown): value is Locale {
	return typeof value === 'string' && (SUPPORTED as string[]).includes(value);
}

export function direction(locale: Locale): 'ltr' | 'rtl' {
	return locale === 'ar' ? 'rtl' : 'ltr';
}

function readStored(): Locale {
	if (!browser) return 'en';

	try {
		const saved = localStorage.getItem(LOCALE_STORAGE_KEY);
		if (isLocale(saved)) return saved;
	} catch {
		// Storage can be unavailable in private modes.
	}

	// locale-init.js writes the stored language onto <html> before hydration.
	const attribute = document.documentElement.getAttribute('lang');
	if (isLocale(attribute)) return attribute;

	return 'en';
}

class LocaleStore {
	current = $state<Locale>('en');

	constructor() {
		if (!browser) return;
		this.current = readStored();
		this.apply();
	}

	apply(): void {
		if (!browser) return;
		document.documentElement.lang = this.current;
		document.documentElement.dir = direction(this.current);
	}

	/** The admin is not translated, so leaving the storefront returns the document to English. */
	clear(): void {
		if (!browser) return;
		document.documentElement.lang = 'en';
		document.documentElement.dir = 'ltr';
	}

	set(next: Locale): void {
		if (next === this.current) return;
		this.current = next;
		this.apply();

		try {
			localStorage.setItem(LOCALE_STORAGE_KEY, next);
		} catch {
			// The language still changes if storage is unavailable.
		}
	}
}

export const locale = new LocaleStore();
