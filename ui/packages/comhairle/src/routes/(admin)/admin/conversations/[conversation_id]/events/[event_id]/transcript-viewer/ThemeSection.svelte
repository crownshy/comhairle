<script lang="ts" module>
	export interface Quote {
		text: string;
		reference?: { sourceId?: string };
	}
	export interface Claim {
		title: string;
		quotes?: Quote[];
	}
	export interface Subtopic {
		id: string;
		title: string;
		description?: string;
		claims?: Claim[];
	}
</script>

<script lang="ts">
	interface Props {
		subtopic: Subtopic;
		open?: boolean;
		onQuoteClick?: (quote: Quote) => void;
	}

	let { subtopic, open = false, onQuoteClick = () => {} }: Props = $props();

	// Initial expanded state only. The parent auto-opens the first section, then
	// the user toggles freely (so this intentionally captures `open` once).
	// svelte-ignore state_referenced_locally
	let expanded = $state(open);

	// Flatten claims → quotes, carrying the claim title as each quote's summary line.
	const quotes = $derived(
		(subtopic.claims ?? []).flatMap((claim) =>
			(claim.quotes ?? []).map((q) => ({ summary: claim.title, quote: q }))
		)
	);
</script>

<section class="border-border border-t last:border-b">
	<button
		type="button"
		onclick={() => (expanded = !expanded)}
		class="hover:bg-primary/10 flex min-h-12 w-full cursor-pointer items-center gap-2.5 px-5 py-2 text-left transition-colors"
	>
		{#if expanded}
			<span class="bg-primary size-2 shrink-0 rounded-full"></span>
			<span class="text-foreground text-2xl font-medium">{subtopic.title}</span>
		{:else}
			<span class="text-foreground text-lg font-medium">{subtopic.title}</span>
		{/if}
		{#if quotes.length > 0}
			<span class="text-primary text-sm font-medium">
				{quotes.length}
				{quotes.length === 1 ? 'QUOTE' : 'QUOTES'}
			</span>
		{/if}
	</button>

	{#if expanded}
		<div class="pb-2">
			{#each quotes as item, i (i)}
				{@const seekable = !!item.quote.reference?.sourceId}
				<svelte:element
					this={seekable ? 'button' : 'div'}
					type={seekable ? 'button' : undefined}
					onclick={seekable ? () => onQuoteClick(item.quote) : undefined}
					role={seekable ? 'button' : undefined}
					class={`group relative block w-full overflow-hidden text-left transition-colors ${
						seekable ? 'hover:bg-primary/10 cursor-pointer' : ''
					}`}
				>
					<div class="bg-primary absolute inset-y-0 left-0 w-[5px]"></div>
					<div class="flex flex-col gap-[5px] px-6 py-2.5">
						{#if item.summary}
							<p class="text-primary text-xs leading-4 font-medium">
								{item.summary}
							</p>
						{/if}
						<p class="text-foreground text-lg leading-6 font-normal">
							“{item.quote.text}”
						</p>
						{#if seekable}
							<span
								class="text-primary w-fit text-xs leading-4 font-medium transition-all group-hover:underline"
							>
								VIEW IN CONTEXT →
							</span>
						{/if}
					</div>
				</svelte:element>
			{/each}
		</div>
	{/if}
</section>
