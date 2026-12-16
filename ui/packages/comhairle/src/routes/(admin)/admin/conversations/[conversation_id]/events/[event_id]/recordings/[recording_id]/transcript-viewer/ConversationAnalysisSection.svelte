<script lang="ts">
	import { onDestroy } from 'svelte';
	import * as Card from '$lib/components/ui/card';
	import { Button } from '$lib/components/ui/button';
	import { Second } from '$lib/utils/units';
	import { type ConversationAnalysis, type TranscriptReference } from './conversationAnalysis';

	interface Props {
		analysisUrl: string;
		onSeekToUtterance: (utteranceIndex: number) => void;
		onGenerateAnalysis?: () => void;
	}

	let { analysisUrl, onSeekToUtterance, onGenerateAnalysis }: Props = $props();

	let loading = $state(true);
	let absent = $state(false);
	let fetchError = $state(false);
	let analysis = $state<ConversationAnalysis | null>(null);
	let retryToken = $state(0);

	// The generate job runs in the background (an LLM call, so it can take a
	// while), so after triggering it this polls for the result rather than
	// leaving the admin staring at "No analysis yet." with no feedback.
	const MAX_POLL_ATTEMPTS = 12;
	let pollTimer: ReturnType<typeof setInterval> | undefined;
	let polling = $state(false);

	function stopPolling() {
		clearInterval(pollTimer);
		pollTimer = undefined;
		polling = false;
	}

	function handleGenerate() {
		if (!onGenerateAnalysis) return;
		onGenerateAnalysis();
		stopPolling();
		polling = true;
		let attempts = 0;
		pollTimer = setInterval(() => {
			attempts += 1;
			retryToken += 1;
			if (attempts >= MAX_POLL_ATTEMPTS) stopPolling();
		}, 10 * Second);
	}

	onDestroy(stopPolling);

	$effect(() => {
		void retryToken;
		loading = true;
		absent = false;
		fetchError = false;
		analysis = null;

		(async () => {
			try {
				const response = await fetch(analysisUrl);
				if (response.status === 404) {
					absent = true;
					return;
				}
				if (!response.ok) throw new Error('Failed to load conversation analysis');
				analysis = await response.json();
				stopPolling();
			} catch {
				fetchError = true;
			} finally {
				loading = false;
			}
		})();
	});
</script>

{#snippet referenceQuotes(references: TranscriptReference[])}
	{#each references as reference, i (i)}
		<button
			type="button"
			onclick={() => onSeekToUtterance(reference.utterance_index)}
			class="group hover:bg-primary/10 relative block w-full overflow-hidden text-left transition-colors"
		>
			<div class="bg-primary absolute inset-y-0 left-0 w-[3px]"></div>
			<div class="flex flex-col gap-1 px-4 py-2">
				<p class="text-foreground text-sm leading-5">
					“{reference.quote}”
				</p>
				<span
					class="text-primary w-fit text-xs leading-4 font-medium transition-all group-hover:underline"
				>
					{reference.speaker_id} · VIEW IN CONTEXT →
				</span>
			</div>
		</button>
	{/each}
{/snippet}

<Card.Root class="mt-6 flex flex-col gap-4 rounded-[30px] p-10">
	<div class="flex items-center justify-between">
		<h2 class="text-foreground text-2xl font-bold">Conversation Analysis</h2>
		{#if onGenerateAnalysis && analysis}
			<Button variant="outline" size="sm" disabled={polling} onclick={handleGenerate}>
				{polling ? 'Regenerating…' : 'Regenerate'}
			</Button>
		{/if}
	</div>

	{#if loading}
		<div class="text-muted-foreground flex flex-col items-center justify-center gap-4 py-16">
			<div
				class="border-muted border-t-primary size-8 animate-spin rounded-full border-4"
			></div>
			<p>Loading analysis…</p>
		</div>
	{:else if absent}
		<div
			class="text-muted-foreground flex flex-col items-center justify-center gap-4 py-16 text-center"
		>
			<p class="text-lg font-medium">No analysis yet.</p>
			{#if onGenerateAnalysis}
				<Button variant="outline" disabled={polling} onclick={handleGenerate}>
					{polling ? 'Generating…' : 'Generate analysis'}
				</Button>
			{/if}
		</div>
	{:else if fetchError}
		<div
			class="text-muted-foreground flex flex-col items-center justify-center gap-4 py-16 text-center"
		>
			<p class="text-lg font-medium">We have a problem.</p>
			<p>Loading the analysis failed. This may be temporary.</p>
			<Button variant="outline" onclick={() => (retryToken += 1)}>Try again</Button>
		</div>
	{:else if analysis}
		<div class="flex flex-col gap-3">
			<p class="text-foreground text-lg leading-6">{analysis.summary}</p>
			{@render referenceQuotes(analysis.summary_references)}
		</div>

		{#if analysis.tensions.length > 0}
			<section class="flex flex-col gap-3">
				<h3 class="text-foreground text-xl font-semibold">Tensions</h3>
				{#each analysis.tensions as tension, i (i)}
					<div class="border-border flex flex-col gap-2 rounded-lg border p-4">
						<p class="text-foreground text-base">{tension.description}</p>
						<p class="text-muted-foreground text-xs uppercase">
							{tension.speaker_ids.join(', ')}
						</p>
						{@render referenceQuotes(tension.references)}
					</div>
				{/each}
			</section>
		{/if}

		{#if analysis.disagreements.length > 0}
			<section class="flex flex-col gap-3">
				<h3 class="text-foreground text-xl font-semibold">Disagreements</h3>
				{#each analysis.disagreements as disagreement, i (i)}
					<div class="border-border flex flex-col gap-3 rounded-lg border p-4">
						<p class="text-foreground text-base font-medium">{disagreement.topic}</p>
						{#each disagreement.positions as position, j (j)}
							<div class="flex flex-col gap-2 pl-3">
								<p class="text-foreground text-sm">
									<span class="text-muted-foreground uppercase"
										>{position.speaker_id}:</span
									>
									{position.position}
								</p>
								{@render referenceQuotes(position.references)}
							</div>
						{/each}
					</div>
				{/each}
			</section>
		{/if}

		{#if analysis.pivotal_moments.length > 0}
			<section class="flex flex-col gap-3">
				<h3 class="text-foreground text-xl font-semibold">Pivotal moments</h3>
				{#each analysis.pivotal_moments as moment, i (i)}
					<div class="border-border flex flex-col gap-2 rounded-lg border p-4">
						<p class="text-muted-foreground text-xs uppercase">{moment.speaker_id}</p>
						<p class="text-foreground text-sm">
							{moment.previous_view}
							<span class="text-muted-foreground"> → ({moment.trigger}) → </span>
							{moment.new_view}
						</p>
						{@render referenceQuotes(moment.references)}
					</div>
				{/each}
			</section>
		{/if}
	{/if}
</Card.Root>
