// Who this browser is signed in as. The only credential is the device key in
// IndexedDB (see api/client.ts); this store just caches /v1/me.
import { writable } from 'svelte/store';
import { orbit, ApiError, type Me } from '../api/client';

export interface AuthState { me: Me | null; loading: boolean; error: string }

function createAuth() {
  const { subscribe, set, update } = writable<AuthState>({ me: null, loading: true, error: '' });

  return {
    subscribe,
    /** Load the session: returns the user, or null when this browser is not enrolled. */
    async refresh(): Promise<Me | null> {
      update((s) => ({ ...s, loading: true }));
      try {
        if (!(await orbit.hasKey())) {
          set({ me: null, loading: false, error: '' });
          return null;
        }
        const me = await orbit.me();
        set({ me, loading: false, error: '' });
        return me;
      } catch (e) {
        // A revoked or expired key: forget it so the user can enroll again.
        if (e instanceof ApiError && e.status === 401) await orbit.forget();
        set({ me: null, loading: false, error: e instanceof Error ? e.message : String(e) });
        return null;
      }
    },
    async enroll(invite: string, device: string) {
      await orbit.enroll(invite, device);
      return this.refresh();
    },
    async logout() {
      await orbit.logout();
      set({ me: null, loading: false, error: '' });
    }
  };
}

export const auth = createAuth();
