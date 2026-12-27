<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { KeyRound, Monitor } from 'lucide-svelte';
  import { auth } from '#lib/stores/auth.ts';
  import { ed25519Supported, serverOrigin } from '#lib/api/client.ts';
  import orbitLogo from '#lib/assets/orbit-logo.png';

  let invite = $state('');
  let device = $state('');
  let busy = $state(false);
  let error = $state('');

  onMount(async () => {
    const ua = navigator.userAgent;
    const browserName = /Edg\//.test(ua) ? 'Edge' : /Firefox\//.test(ua) ? 'Firefox' : /Chrome\//.test(ua) ? 'Chrome' : /Safari\//.test(ua) ? 'Safari' : 'Browser';
    const os = /Windows/.test(ua) ? 'Windows' : /Mac OS/.test(ua) ? 'macOS' : /Android/.test(ua) ? 'Android' : /iPhone|iPad/.test(ua) ? 'iOS' : /Linux/.test(ua) ? 'Linux' : '';
    device = `web: ${browserName}${os ? ' on ' + os : ''}`;
    const code = new URLSearchParams(location.hash.slice(1)).get('invite');
    if (code) {
      invite = code;
      history.replaceState(null, '', location.pathname); // keep the code out of history
    }
    if (await auth.refresh()) goto('/dashboard', { replaceState: true });
  });

  async function enroll(e: Event) {
    e.preventDefault();
    if (!invite.trim()) return;
    busy = true;
    error = '';
    try {
      await auth.enroll(invite, device || 'web');
      goto('/dashboard');
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      busy = false;
    }
  }
</script>

<div class="min-h-screen bg-gradient-to-br from-blue-50 to-indigo-100 flex items-center justify-center py-12 px-4">
  <div class="max-w-md w-full space-y-8">
    <div class="text-center">
      <img src={orbitLogo} alt="Orbit" class="mx-auto h-16 w-auto mb-4" />
      <h1 class="text-4xl font-bold text-blue-600 mb-2">Orbit</h1>
      <h2 class="text-lg text-gray-600">Enroll this browser</h2>
    </div>

    <div class="bg-white rounded-lg shadow-xl p-8">
      {#if !ed25519Supported()}
        <p class="text-red-700">This browser lacks WebCrypto/IndexedDB; use a current Chrome, Edge, Firefox or Safari.</p>
      {:else}
        <form onsubmit={enroll} class="space-y-5">
          {#if error}
            <div class="bg-red-50 border border-red-200 text-red-700 px-4 py-3 rounded text-sm">{error}</div>
          {/if}
          <div>
            <label for="invite" class="block text-sm font-medium text-gray-700 mb-1">One-time invite code</label>
            <div class="relative">
              <KeyRound class="absolute left-3 top-2.5 h-5 w-5 text-gray-400" />
              <input id="invite" bind:value={invite} required autocomplete="off" autocapitalize="characters" spellcheck="false"
                class="block w-full pl-10 pr-3 py-2 border border-gray-300 rounded-md font-mono tracking-wider focus:ring-blue-500 focus:border-blue-500"
                placeholder="XXXXX-XXXXX-XXXXX-XXXXX" />
            </div>
          </div>
          <div>
            <label for="device" class="block text-sm font-medium text-gray-700 mb-1">Device name</label>
            <div class="relative">
              <Monitor class="absolute left-3 top-2.5 h-5 w-5 text-gray-400" />
              <input id="device" bind:value={device} maxlength="64"
                class="block w-full pl-10 pr-3 py-2 border border-gray-300 rounded-md focus:ring-blue-500 focus:border-blue-500" />
            </div>
          </div>
          <button type="submit" disabled={busy}
            class="w-full py-2 px-4 rounded-md text-white bg-blue-600 hover:bg-blue-700 disabled:opacity-50 font-medium">
            {busy ? 'Enrolling…' : 'Enroll this browser'}
          </button>
        </form>
        <div class="mt-6 text-sm text-gray-600 space-y-2">
          <p>This browser creates its own signing key; the private half never leaves it. There is no password.</p>
          <p>Get an invite:</p>
          <ul class="list-disc pl-5 space-y-1">
            <li>New user: an administrator runs <code class="bg-gray-100 px-1 rounded">orb admin create you@example.com</code></li>
            <li>Already use the CLI: <code class="bg-gray-100 px-1 rounded">orb admin invite you@example.com --server {serverOrigin()}</code></li>
          </ul>
        </div>
      {/if}
    </div>
    <p class="text-center text-xs text-gray-500">Requests are signed with Ed25519 (RFC 9421) · Keccak-256 content addressing</p>
  </div>
</div>
