<script lang="ts">
	import { themeStore } from '$lib/stores/theme.svelte';
	import Moon from '@lucide/svelte/icons/moon';
	import Sun from '@lucide/svelte/icons/sun';
	import { Button } from '$lib/components/ui/form';
	import { m } from '$lib/paraglide/messages';

	function toggleMode() {
		themeStore.toggleMode();
	}
</script>

<Button onclick={toggleMode} variant="ghost" class="w-full justify-start">
	{#if themeStore.isDark}
		<Sun class="h-4 w-4" aria-hidden="true" />
		{m.theme_light_mode()}
	{:else}
		<Moon class="h-4 w-4" aria-hidden="true" />
		{m.theme_dark_mode()}
	{/if}
</Button>
