import { apiFetch, ApiError } from '#lib/api';
import type { User } from '#lib/types';

class Auth {
	user = $state<User | null>(null);
	loaded = $state(false);
	busy = $state(false);
	error = $state('');
	pendingTwoFactor = $state(false);

	get isAdmin(): boolean {
		return this.user?.role === 'admin';
	}

	get isEmployee(): boolean {
		return this.user?.role === 'employee';
	}

	get isStaff(): boolean {
		return this.isAdmin || this.isEmployee;
	}

	async refresh(): Promise<void> {
		try {
			const data = await apiFetch<{ user: User }>('/auth/me');
			this.user = data.user;
			this.pendingTwoFactor = false;
		} catch (error) {
			if (!(error instanceof ApiError) || error.status !== 401) {
				this.error = error instanceof Error ? error.message : 'Could not load your account.';
			}
			this.user = null;
		} finally {
			this.loaded = true;
		}
	}

	async login(email: string, password: string): Promise<User | null> {
		this.busy = true;
		this.error = '';
		try {
			const data = await apiFetch<{ user?: User; two_factor_required?: boolean }>('/auth/login', {
				method: 'POST',
				body: { email, password }
			});
			if (data.two_factor_required) {
				this.user = null;
				this.loaded = true;
				this.pendingTwoFactor = true;
				return null;
			}
			if (!data.user) throw new Error('Could not sign in.');
			this.user = data.user;
			this.loaded = true;
			this.pendingTwoFactor = false;
			return data.user;
		} catch (error) {
			this.error = error instanceof Error ? error.message : 'Could not sign in.';
			throw error;
		} finally {
			this.busy = false;
		}
	}

	async verifyTwoFactor(code: string): Promise<User> {
		this.busy = true;
		this.error = '';
		try {
			const data = await apiFetch<{ user: User }>('/auth/2fa/verify', {
				method: 'POST',
				body: { code }
			});
			this.user = data.user;
			this.loaded = true;
			this.pendingTwoFactor = false;
			return data.user;
		} catch (error) {
			this.error = error instanceof Error ? error.message : 'Could not verify the code.';
			throw error;
		} finally {
			this.busy = false;
		}
	}

	async register(name: string, email: string, password: string): Promise<User> {
		this.busy = true;
		this.error = '';
		try {
			const data = await apiFetch<{ user: User }>('/auth/register', {
				method: 'POST',
				body: { name, email, password }
			});
			this.user = data.user;
			this.loaded = true;
			this.pendingTwoFactor = false;
			return data.user;
		} catch (error) {
			this.error = error instanceof Error ? error.message : 'Could not create the account.';
			throw error;
		} finally {
			this.busy = false;
		}
	}

	async logout(): Promise<void> {
		this.busy = true;
		try {
			await apiFetch<void>('/auth/logout', { method: 'POST' });
		} finally {
			this.user = null;
			this.pendingTwoFactor = false;
			this.busy = false;
		}
	}
}

export const auth = new Auth();
