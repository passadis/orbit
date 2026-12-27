<script lang="ts">
  import { onMount } from 'svelte';
  import { goto } from '$app/navigation';
  import { auth } from '#lib/stores/auth.ts';
  import orbitLogo from '#lib/assets/orbit-logo.png';

  onMount(async () => {
    goto((await auth.refresh()) ? '/dashboard' : '/login', { replaceState: true });
  });
</script>

<div class="min-h-screen bg-gradient-to-br from-blue-50 to-indigo-100 flex items-center justify-center">
  <div class="text-center">
    <img src={orbitLogo} alt="Orbit" class="mx-auto h-20 w-auto mb-4" />
    <div class="animate-spin rounded-full h-8 w-8 border-b-2 border-blue-600 mx-auto"></div>
  </div>
</div>
