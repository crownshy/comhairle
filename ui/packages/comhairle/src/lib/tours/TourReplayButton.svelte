<script lang="ts">
	import { m } from '$lib/paraglide/messages';
	import CircleHelp from '@lucide/svelte/icons/circle-question-mark';
	import { Button } from '$lib/components/ui/button';
	import { tourStore } from './tourStore.svelte';
</script>

<!-- Replays the current page's tour, when it has one. -->
{#if tourStore.active}
	<Button
		variant="outline"
		size="icon"
		class="size-8 shadow-md"
		onclick={() => tourStore.replay()}
	>
		<CircleHelp class="size-4" />
		<span class="sr-only">{m.tour_replay()}</span>
	</Button>
{/if}
