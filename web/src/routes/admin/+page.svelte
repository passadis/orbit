<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { ArrowLeft, UserPlus, Trash2, KeyRound, Mail, Plus, RefreshCw } from 'lucide-svelte';
  import { auth } from '#lib/stores/auth.ts';
  import { orbit, shortId, serverOrigin, type UserView, type RepoInfo, type TrustRule, type InviteResponse, type Permissions } from '#lib/api/client.ts';

  let tab = $state<'users' | 'repos' | 'trust'>('users');
  let users = $state<UserView[]>([]);
  let repos = $state<RepoInfo[]>([]);
  let trusts = $state<TrustRule[]>([]);
  let error = $state('');
  let notice = $state('');
  let invite = $state<InviteResponse | null>(null);

  let newEmail = $state('');
  let newLevel = $state<'read' | 'write' | 'admin'>('write');
  let newGrants = $state('');

  let tIssuer = $state('https://token.actions.githubusercontent.com');
  let tAudience = $state('');
  let tSubject = $state('');
  let tEmail = $state('');
  let tTtl = $state(3600);

  const levelOf = (p: Permissions) => (p.admin ? 'admin' : p.write ? 'write' : 'read');
  const perms = (l: string): Permissions => ({ read: true, write: l !== 'read', admin: l === 'admin' });

  async function run(f: () => Promise<unknown>, ok?: string) {
    error = '';
    notice = '';
    try {
      await f();
      if (ok) notice = ok;
      await load();
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }
  }

  async function load() {
    [users, repos, trusts] = await Promise.all([orbit.users(), orbit.allRepos(), orbit.trusts()]);
  }

  onMount(async () => {
    const me = await auth.refresh();
    if (!me) return goto('/login', { replaceState: true });
    if (!me.permissions.admin) return goto('/dashboard', { replaceState: true });
    tAudience = serverOrigin();
    await run(async () => {});
  });

  const grantsList = (s: string) => s.split(/[\s,]+/).map((x) => x.trim()).filter(Boolean);

  function createUser(e: Event) {
    e.preventDefault();
    run(async () => {
      invite = await orbit.createUser(newEmail.trim().toLowerCase(), perms(newLevel), grantsList(newGrants));
      newEmail = '';
      newGrants = '';
    });
  }

  function addTrust(e: Event) {
    e.preventDefault();
    run(() => orbit.addTrust({ issuer: tIssuer, audience: tAudience, subject: tSubject, email: tEmail, max_ttl_secs: Number(tTtl) }), 'Trust rule added');
  }

  const loginCmd = (i: InviteResponse) => `orb login ${serverOrigin()} --invite ${i.invite}`;
  const webLink = (i: InviteResponse) => `${serverOrigin()}/login#invite=${i.invite}`;
</script>

{#if $auth.me?.permissions.admin}
  <div class="min-h-screen bg-gray-50">
    <header class="bg-white border-b">
      <div class="max-w-6xl mx-auto px-4 py-3 flex items-center gap-4">
        <a href="/dashboard" class="text-gray-500 hover:text-gray-900"><ArrowLeft class="h-5 w-5" /></a>
        <h1 class="font-semibold text-lg">Administration</h1>
        <nav class="flex gap-1 ml-6 text-sm">
          {#each [['users', 'Users & devices'], ['repos', 'Repositories'], ['trust', 'CI trust']] as [k, label]}
            <button onclick={() => (tab = k as typeof tab)} class="px-3 py-1.5 rounded {tab === k ? 'bg-blue-100 text-blue-800' : 'text-gray-600 hover:bg-gray-100'}">{label}</button>
          {/each}
        </nav>
        <button onclick={() => run(async () => {})} class="ml-auto text-gray-500 hover:text-gray-800" title="Refresh"><RefreshCw class="h-4 w-4" /></button>
      </div>
    </header>

    <main class="max-w-6xl mx-auto px-4 py-6 space-y-4">
      {#if error}<div class="bg-red-50 border border-red-200 text-red-700 px-4 py-3 rounded text-sm">{error}</div>{/if}
      {#if notice}<div class="bg-green-50 border border-green-200 text-green-800 px-4 py-3 rounded text-sm">{notice}</div>{/if}

      {#if invite}
        <div class="bg-amber-50 border border-amber-300 rounded p-4 text-sm space-y-2">
          <div class="font-medium">One-time invite for {invite.email} (expires {new Date(invite.expires_at).toLocaleString()}). It is shown only once.</div>
          <div>CLI: <code class="bg-white px-2 py-1 rounded font-mono select-all">{loginCmd(invite)}</code></div>
          <div>Browser: <code class="bg-white px-2 py-1 rounded font-mono select-all">{webLink(invite)}</code></div>
          <button onclick={() => (invite = null)} class="text-amber-800 underline">I sent it; hide</button>
        </div>
      {/if}

      {#if tab === 'users'}
        <form onsubmit={createUser} class="bg-white rounded-lg shadow p-4 flex flex-wrap gap-3 items-end">
          <label class="text-sm flex-1 min-w-56">Email<input bind:value={newEmail} type="email" required class="mt-1 block w-full border-gray-300 rounded-md" placeholder="teammate@example.com" /></label>
          <label class="text-sm">Access
            <select bind:value={newLevel} class="mt-1 block border-gray-300 rounded-md"><option value="read">read</option><option value="write">read-write</option><option value="admin">admin</option></select>
          </label>
          <label class="text-sm flex-1 min-w-56">Extra repositories <span class="text-gray-400">(owner/repo or owner/*)</span><input bind:value={newGrants} class="mt-1 block w-full border-gray-300 rounded-md" placeholder="shared/*" /></label>
          <button class="flex items-center gap-2 bg-blue-600 hover:bg-blue-700 text-white px-4 py-2 rounded-md"><UserPlus class="h-4 w-4" />Create &amp; invite</button>
        </form>

        <div class="bg-white rounded-lg shadow divide-y">
          {#each users as u (u.email)}
            <div class="p-4 space-y-2">
              <div class="flex flex-wrap items-center gap-3">
                <div class="font-medium">{u.email}</div>
                <span class="text-xs text-gray-500">ns {u.namespace}/*</span>
                {#if u.pending_invites}<span class="text-xs bg-amber-100 text-amber-800 px-2 rounded">{u.pending_invites} pending invite</span>{/if}
                <select value={levelOf(u.permissions)} onchange={(e) => run(() => orbit.setPermissions(u.email, perms((e.target as HTMLSelectElement).value)), `Updated ${u.email}`)} class="ml-auto text-sm border-gray-300 rounded-md py-1">
                  <option value="read">read</option><option value="write">read-write</option><option value="admin">admin</option>
                </select>
                <button onclick={() => run(async () => { invite = await orbit.invite(u.email); })} class="text-sm flex items-center gap-1 text-blue-700 hover:underline"><Mail class="h-4 w-4" />New invite</button>
                <button onclick={() => confirm(`Delete ${u.email} and all their device keys?`) && run(() => orbit.deleteUser(u.email), `Deleted ${u.email}`)} class="text-red-600 hover:text-red-800" title="Delete user"><Trash2 class="h-4 w-4" /></button>
              </div>
              <div class="text-sm text-gray-600 flex items-center gap-2">
                Extra repositories:
                <input value={u.repositories.join(', ')} onchange={(e) => run(() => orbit.setGrants(u.email, grantsList((e.target as HTMLInputElement).value)), `Grants updated for ${u.email}`)} class="flex-1 text-sm border-gray-300 rounded-md py-1" placeholder="none" />
              </div>
              {#if u.keys.length === 0}
                <div class="text-xs text-gray-400">No enrolled devices</div>
              {/if}
              {#each u.keys as k (k.id)}
                <div class="text-xs flex items-center gap-3 pl-2">
                  <KeyRound class="h-3.5 w-3.5 text-gray-400" />
                  <span class="font-mono">{k.id}</span>
                  <span>{k.name}</span>
                  <span class="text-gray-500">added {new Date(k.created_at).toLocaleDateString()}</span>
                  {#if k.last_used_at}<span class="text-gray-500">used {new Date(k.last_used_at).toLocaleString()}</span>{/if}
                  {#if k.expires_at}<span class="text-gray-500">expires {new Date(k.expires_at).toLocaleString()}</span>{/if}
                  {#if k.id === $auth.me?.key_id}<span class="bg-blue-100 text-blue-800 px-1.5 rounded">this browser</span>{/if}
                  <button onclick={() => confirm(`Revoke ${k.id} (${k.name})?`) && run(() => orbit.revokeKey(u.email, k.id), `Revoked ${k.id}`)} class="text-red-600 hover:underline ml-auto">revoke</button>
                </div>
              {/each}
            </div>
          {/each}
        </div>
      {:else if tab === 'repos'}
        <div class="bg-white rounded-lg shadow divide-y">
          {#if repos.length === 0}<p class="p-6 text-gray-500 text-center">No repositories yet.</p>{/if}
          {#each repos as r (r.name)}
            <div class="px-4 py-3 flex items-center gap-4 text-sm">
              <span class="font-medium">{r.name}</span>
              <span class="font-mono text-xs text-gray-500">main {shortId(r.branches['main'])}</span>
              <code class="ml-auto text-xs bg-gray-100 px-2 py-1 rounded">orb clone {serverOrigin()}/{r.name}</code>
            </div>
          {/each}
        </div>
      {:else}
        <div class="bg-white rounded-lg shadow p-4 text-sm text-gray-600 space-y-1">
          <p>Workload identity federation: CI jobs exchange their OIDC token for a short-lived device key. No secret is stored in CI.</p>
          <p>GitHub Actions: <code class="bg-gray-100 px-1 rounded">permissions: id-token: write</code> then <code class="bg-gray-100 px-1 rounded">orb login {serverOrigin()} --github-actions</code>.</p>
        </div>
        <form onsubmit={addTrust} class="bg-white rounded-lg shadow p-4 grid grid-cols-1 md:grid-cols-2 gap-3">
          <label class="text-sm">Issuer<input bind:value={tIssuer} required class="mt-1 block w-full border-gray-300 rounded-md" /></label>
          <label class="text-sm">Audience<input bind:value={tAudience} required class="mt-1 block w-full border-gray-300 rounded-md" /></label>
          <label class="text-sm">Subject (exact, or prefix ending in *)<input bind:value={tSubject} required class="mt-1 block w-full border-gray-300 rounded-md font-mono" placeholder="repo:acme/app:ref:refs/heads/main" /></label>
          <label class="text-sm">Acts as user<select bind:value={tEmail} required class="mt-1 block w-full border-gray-300 rounded-md">{#each users as u}<option value={u.email}>{u.email}</option>{/each}</select></label>
          <label class="text-sm">Max key lifetime (s)<input bind:value={tTtl} type="number" min="60" max="86400" class="mt-1 block w-full border-gray-300 rounded-md" /></label>
          <div class="flex items-end"><button class="flex items-center gap-2 bg-blue-600 hover:bg-blue-700 text-white px-4 py-2 rounded-md"><Plus class="h-4 w-4" />Add rule</button></div>
        </form>
        <div class="bg-white rounded-lg shadow divide-y text-sm">
          {#if trusts.length === 0}<p class="p-6 text-gray-500 text-center">No trust rules.</p>{/if}
          {#each trusts as t (t.id)}
            <div class="px-4 py-3 flex flex-wrap items-center gap-3">
              <span class="font-mono text-xs">{t.id}</span>
              <span>{t.issuer}</span>
              <span class="text-gray-500">aud</span><span class="font-mono text-xs">{t.audience}</span>
              <span class="text-gray-500">sub</span><span class="font-mono text-xs">{t.subject}</span>
              <span class="text-gray-500">→ {t.email}, ≤{t.max_ttl_secs}s</span>
              <button onclick={() => run(() => orbit.deleteTrust(t.id), 'Rule removed')} class="ml-auto text-red-600 hover:text-red-800"><Trash2 class="h-4 w-4" /></button>
            </div>
          {/each}
        </div>
      {/if}
    </main>
  </div>
{/if}
