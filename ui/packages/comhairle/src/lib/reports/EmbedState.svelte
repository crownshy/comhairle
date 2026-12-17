<script lang="ts">
	import Loader from '@lucide/svelte/icons/loader-circle';
	import { m } from '$lib/paraglide/messages';

	/** Loading and unavailable shells shared by every tool's live report embed. */
	let { state }: { state: 'loading' | 'unavailable' } = $props();
</script>

{#if state === 'loading'}
	<div
		class="border-border text-muted-foreground flex items-center justify-center gap-2 rounded-xl border border-dashed p-8 text-base"
	>
		<Loader class="size-4 animate-spin" />
		{m.report_embed_loading()}
	</div>
{:else}
	<div
		class="border-border bg-card text-muted-foreground rounded-xl border border-dashed p-8 text-center text-base"
	>
		{m.report_embed_unavailable()}
	</div>
{/if}
