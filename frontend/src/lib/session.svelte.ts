import { api, ApiError } from './api';

class Session {
	user = $state<string | null>(null);
	checked = $state(false);
}

export const session = new Session();

/** Asks the server who is logged in. Network errors are rethrown. */
export async function refreshSession(): Promise<string | null> {
	try {
		session.user = (await api.me()).username;
	} catch (e) {
		if (e instanceof ApiError && e.status === 401) session.user = null;
		else throw e;
	} finally {
		session.checked = true;
	}
	return session.user;
}
