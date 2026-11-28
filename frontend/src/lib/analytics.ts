import { CSRF_HEADER, readCsrfToken } from './csrf';

const SESSION_KEY = 'azahar_analytics_session';

function sessionId(): string {
	if (typeof sessionStorage === 'undefined') return '';
	try {
		let value = sessionStorage.getItem(SESSION_KEY);
		if (!value) {
			value =
				typeof crypto !== 'undefined' && 'randomUUID' in crypto
					? crypto.randomUUID()
					: `${Date.now()}-${Math.random().toString(16).slice(2)}`;
			sessionStorage.setItem(SESSION_KEY, value);
		}
		return value;
	} catch {
		// Storage can be blocked outright; the event still has a name and path.
		return '';
	}
}

// Order and receipt pages carry a token in the path. Analytics has no use for
// it, so the segment after those prefixes never leaves the page.
function sanitizedPath(pathname: string): string {
	return pathname.replace(/\/(order|receipt)\/[^/]+/g, '/$1/[token]');
}

export function trackEvent(name: string, properties: Record<string, unknown> = {}): void {
	if (typeof window === 'undefined') return;
	try {
		const params = new URLSearchParams(window.location.search);
		const headers: Record<string, string> = {
			'Content-Type': 'application/json',
			'X-Requested-With': 'azahar-web'
		};
		const csrf = readCsrfToken();
		if (csrf) headers[CSRF_HEADER] = csrf;
		const body = JSON.stringify({
			name,
			session_id: sessionId(),
			path: sanitizedPath(window.location.pathname),
			referrer: document.referrer,
			utm_source: params.get('utm_source') ?? '',
			utm_medium: params.get('utm_medium') ?? '',
			utm_campaign: params.get('utm_campaign') ?? '',
			value_cents: 0,
			metadata: properties
		});
		void fetch('/api/plugins/storeops/events', {
			method: 'POST',
			headers,
			body,
			keepalive: true,
			cache: 'no-store'
		}).catch(() => {
			// Analytics must never break a page.
		});
	} catch {
		// Storage, serialization and request setup all fail silently.
	}
}
