<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { LogOut, Shield, FolderGit2, Copy, RefreshCw } from 'lucide-svelte';
  import { auth } from '#lib/stores/auth.ts';
  import { orbit, shortId, serverOrigin, type RepoInfo } from '#lib/api/client.ts';
  import orbitLogo from '#lib/assets/orbit-logo.png';

  let repos = $state<RepoInfo[]>([]);
  let error = $state('');
  let copied = $state('');

  async function load() {
    error = '';
    try {
      repos = await orbit.repos();
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
  }

  onMount(async () => {
    if (!(await auth.refresh())) return goto('/login', { replaceState: true });
    await load();
  });

  async function copy(text: string) {
    await navigator.clipboard.writeText(text);
    copied = text;
    setTimeout(() => (copied = ''), 1500);
  }

  async function logout() {
    await auth.logout();
    goto('/login');
  }
</script>

{#if $auth.me}
  {const me = $derived($auth.me)}
  <div class="min-h-screen bg-gray-50">
    <header class="bg-white border-b">
      <div class="max-w-6xl mx-auto px-4 py-3 flex items-center gap-4">
        <img src={orbitLogo} alt="Orbit" class="h-8" />
        <span class="font-semibold text-blue-600 text-lg">Orbit</span>
        <nav class="flex gap-4 ml-6 text-sm">
          <a href="/dashboard" class="font-medium text-gray-900">Repositories</a>
          {#if me.permissions.admin}<a href="/admin" class="text-gray-600 hover:text-gray-900 flex items-center gap-1"><Shield class="h-4 w-4" />Admin</a>{/if}
        </nav>
        <div class="ml-auto flex items-center gap-3 text-sm text-gray-600">
          <span>{me.email}</span>
          <span class="font-mono text-xs bg-gray-100 px-2 py-0.5 rounded" title="This browser's device key">{me.key_id}</span>
          <button onclick={logout} class="flex items-center gap-1 hover:text-red-600" title="Revoke this browser's key and sign out"><LogOut class="h-4 w-4" />Sign out</button>
        </div>
      </div>
    </header>

    <main class="max-w-6xl mx-auto px-4 py-8 space-y-6">
      <section class="bg-white rounded-lg shadow p-6">
        <h2 class="text-lg font-semibold mb-2">Your access</h2>
        <p class="text-sm text-gray-600">
          Namespace <code class="bg-gray-100 px-1 rounded">{me.namespace}/*</code>
          · {me.permissions.write ? 'read-write' : 'read-only'}{me.permissions.admin ? ' · administrator' : ''}
          {#if me.repositories.length} · also: {me.repositories.join(', ')}{/if}
        </p>
        <p class="text-sm text-gray-600 mt-2">Start a repository from any folder:
          <code class="bg-gray-100 px-1 rounded">orb init &amp;&amp; orb save -m "first" &amp;&amp; orb sync {serverOrigin()}/{me.namespace}/my-project</code>
        </p>
      </section>

      <section class="bg-white rounded-lg shadow">
        <div class="flex items-center px-6 py-4 border-b">
          <h2 class="text-lg font-semibold">Repositories</h2>
          <button onclick={load} class="ml-auto text-gray-500 hover:text-gray-800" title="Refresh"><RefreshCw class="h-4 w-4" /></button>
        </div>
        {#if error}<p class="px-6 py-4 text-red-700">{error}</p>{/if}
        {#if repos.length === 0 && !error}
          <p class="px-6 py-8 text-gray-500 text-center">No repositories yet.</p>
        {/if}
        <ul class="divide-y">
          {#each repos as r (r.name)}
            {const cmd = $derived(`orb clone ${serverOrigin()}/${r.name}`)}
            <li class="px-6 py-4 flex items-center gap-4">
              <FolderGit2 class="h-5 w-5 text-blue-500" />
              <div>
                <div class="font-medium">{r.name}</div>
                <div class="text-xs text-gray-500 font-mono">main {shortId(r.branches['main'])}</div>
              </div>
              <button onclick={() => copy(cmd)} class="ml-auto flex items-center gap-2 text-xs font-mono bg-gray-100 hover:bg-gray-200 px-3 py-1.5 rounded">
                <Copy class="h-3.5 w-3.5" />{copied === cmd ? 'copied' : cmd}
              </button>
            </li>
          {/each}
        </ul>
      </section>
    </main>
  </div>
{/if}
