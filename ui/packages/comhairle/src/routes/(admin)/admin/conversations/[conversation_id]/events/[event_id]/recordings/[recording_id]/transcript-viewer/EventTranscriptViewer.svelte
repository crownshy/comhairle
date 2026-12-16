<script lang="ts">
	import * as Card from '$lib/components/ui/card';
	import { Button } from '$lib/components/ui/button';
	import ArrowLeft from '@lucide/svelte/icons/arrow-left';
	import TranscriptRail, { type TranscriptEvent } from './TranscriptRail.svelte';
	import ThemeSection, { type Quote } from './ThemeSection.svelte';
	import DownloadMenu from './DownloadMenu.svelte';
	import {
		normalizeReport,
		topicsFromReport,
		subtopicsFromReport,
		resolveSeekableQuotes,
		type ReportResult
	} from './report';
	import ConversationAnalysisSection from './ConversationAnalysisSection.svelte';
	import type { AudioRecordingStatus } from '@crownshy/api-client/api';

	interface Props {
		name: string;
		status: AudioRecordingStatus;
		eventTitle: string;
		audioUrl: string;
		transcriptionUrl: string;
		reportUrl: string;
		analysisUrl: string;
		backHref: string;
		onRetry?: () => void;
		onRegenerateReport?: () => void;
		regeneratingReport?: boolean;
		onGenerateAnalysis?: () => void;
	}

	let {
		name,
		status,
		eventTitle,
		audioUrl,
		transcriptionUrl,
		reportUrl,
		analysisUrl,
		backHref,
		onRetry,
		onRegenerateReport,
		regeneratingReport = false,
		onGenerateAnalysis
	}: Props = $props();

	const awaitingUpload = $derived(status === 'awaiting_upload');
	const transcribing = $derived(status === 'transcribing');
	const transcriptionFailed = $derived(status === 'transcription_failed');
	const categorizationFailed = $derived(status === 'categorization_failed');
	// The transcript is written before the recording moves to 'categorizing', so
	// it's already there even if categorization itself goes on to fail.
	const transcriptAvailable = $derived(
		status === 'categorizing' || status === 'complete' || categorizationFailed
	);
	const reportAvailable = $derived(status === 'complete');

	let transcriptEvents = $state<TranscriptEvent[]>([]);
	let reportResult = $state<ReportResult>({});
	// True when the report genuinely doesn't exist yet (a 404 on `reportUrl`),
	// as opposed to a transient fetch failure - kept separate from
	// `fetchError` so a missing report doesn't drag down the transcript
	// rail/download menu, which only need the transcript to have loaded.
	let reportMissing = $state(false);
	let rail = $state<TranscriptRail | undefined>();
	// `$effect` never runs during SSR, so statuses that need no fetch (awaiting
	// upload, transcribing, transcription failed) must start as "not loading"
	// rather than relying on the effect below to flip this synchronously.
	// Otherwise server-rendered HTML gets stuck on the spinner forever.
	// svelte-ignore state_referenced_locally
	let loading = $state(transcriptAvailable);
	let fetchError = $state(false);
	let retryToken = $state(0);

	$effect(() => {
		// Reset when navigating between recordings so the spinner shows instead of
		// flashing the previous recording's data. Reading `retryToken` here makes
		// "Try again" re-run this effect after a transient fetch failure. Reading
		// `status` here (not just derivations of it) guarantees a refetch once
		// background report regeneration flips the status to `complete` (or back
		// to `categorization_failed`), even when that transition doesn't change
		// `transcriptAvailable`'s own value.
		void retryToken;
		void status;
		loading = transcriptAvailable;
		fetchError = false;
		reportMissing = false;
		transcriptEvents = [];
		reportResult = {};

		if (!transcriptAvailable) {
			return;
		}

		(async () => {
			try {
				const transcriptResponse = await fetch(transcriptionUrl);
				if (!transcriptResponse.ok) throw new Error('Failed to load transcript');
				transcriptEvents = (await transcriptResponse.json())?.events ?? [];

				if (reportAvailable) {
					const reportResponse = await fetch(reportUrl);
					if (reportResponse.status === 404) {
						reportMissing = true;
					} else if (!reportResponse.ok) {
						throw new Error('Failed to load report');
					} else {
						reportResult = normalizeReport(await reportResponse.json());
					}
				}
			} catch {
				fetchError = true;
			} finally {
				loading = false;
			}
		})();
	});

	const topics = $derived(topicsFromReport(reportResult));

	// `commentId` on a claim's quote is the source event's index in the
	// original transcript (see process_video_call_transcriptions.rs), so this
	// is a direct index lookup rather than a positional array zip. Reports
	// generated before that fix carry a random UUID instead, which will
	// never appear here.
	const sourceIdToTime = $derived(
		new Map(transcriptEvents.map((event, i) => [String(i), event.start_time]))
	);

	// Chips = topic titles; theme sections = every subtopic across topics.
	const subtopics = $derived(
		resolveSeekableQuotes(subtopicsFromReport(reportResult), sourceIdToTime)
	);

	function onQuoteClick(quote: Quote) {
		const sourceId = quote.reference?.sourceId;
		if (!sourceId) return;
		const time = sourceIdToTime.get(sourceId);
		if (time != null && rail) {
			rail.seekTo(time);
			rail.play();
		}
	}

	// Conversation analysis quotes carry a plain `utterance_index` (no id
	// indirection needed, unlike the report's `commentId` workaround), so
	// this reuses the same index-keyed map directly.
	function seekToUtterance(utteranceIndex: number) {
		const time = sourceIdToTime.get(String(utteranceIndex));
		if (time != null && rail) {
			rail.seekTo(time);
			rail.play();
		}
	}
</script>

{#snippet message(heading: string, body: string, retryLabel?: string, onRetryClick?: () => void)}
	<div class="flex flex-1 flex-col items-center justify-center gap-4 px-10 text-center">
		<h2 class="text-foreground text-4xl font-bold">{heading}</h2>
		<p class="text-muted-foreground max-w-lg text-xl font-medium">{body}</p>
		{#if retryLabel && onRetryClick}
			<Button variant="outline" onclick={onRetryClick}>{retryLabel}</Button>
		{/if}
	</div>
{/snippet}

<Card.Root class="flex flex-col overflow-hidden rounded-[30px] lg:h-[600px] lg:flex-row">
	{#if loading}
		<div
			class="text-muted-foreground flex flex-1 flex-col items-center justify-center gap-4 py-24"
		>
			<div
				class="border-muted border-t-primary size-10 animate-spin rounded-full border-4"
			></div>
			<p>Loading recording…</p>
		</div>
	{:else}
		<!-- Left: header + themes -->
		<div class="flex min-w-0 flex-1 flex-col overflow-hidden">
			<div class="shrink-0 px-10 pt-10 pb-4">
				<Button variant="ghost" size="sm" class="mb-2 -ml-3" href={backHref}>
					<ArrowLeft class="mr-2 h-4 w-4" />
					Back to recordings
				</Button>
				<div class="text-muted-foreground text-sm font-medium uppercase">
					From “{eventTitle}”
				</div>
				<div class="mt-1 flex flex-wrap items-center gap-3">
					<h1 class="text-foreground max-w-full min-w-0 text-4xl font-bold break-words">
						{name}
					</h1>
					{#if transcriptAvailable && !fetchError}
						<DownloadMenu
							{name}
							transcriptUrl={transcriptionUrl}
							{reportUrl}
							{analysisUrl}
							recordingUrl={audioUrl}
							reportAvailable={reportAvailable && !reportMissing}
						/>
					{/if}
					{#if transcriptAvailable && onRegenerateReport}
						<Button
							variant="outline"
							size="sm"
							disabled={regeneratingReport}
							onclick={onRegenerateReport}
						>
							{#if regeneratingReport}
								{reportAvailable && !reportMissing
									? 'Regenerating…'
									: 'Generating…'}
							{:else}
								{reportAvailable && !reportMissing
									? 'Regenerate report'
									: 'Generate report'}
							{/if}
						</Button>
					{/if}
				</div>

				{#if reportAvailable && !reportMissing && !fetchError && topics.length > 0}
					<div class="mt-4 flex flex-wrap gap-2">
						{#each topics as topic (topic.id)}
							<span
								class="bg-muted rounded-[3px] px-[5px] py-[3px] text-sm font-medium text-amber-800 uppercase"
							>
								{topic.title}
							</span>
						{/each}
					</div>
				{/if}
			</div>

			{#if regeneratingReport}
				<div
					class="text-muted-foreground flex flex-1 flex-col items-center justify-center gap-4 py-24"
				>
					<div
						class="border-muted border-t-primary size-10 animate-spin rounded-full border-4"
					></div>
					<p>
						{reportAvailable && !reportMissing
							? 'Regenerating report…'
							: 'Generating report…'}
					</p>
				</div>
			{:else if awaitingUpload}
				{@render message(
					'Upload in progress.',
					"This recording is still uploading. Check back shortly, or add a new recording if it doesn't finish."
				)}
			{:else if transcribing}
				{@render message(
					'Transcribing audio.',
					'This usually takes a few minutes. The transcript and report will appear here once ready.'
				)}
			{:else if transcriptionFailed}
				{@render message(
					'We have a problem.',
					'Transcribing this recording failed.',
					'Retry',
					onRetry
				)}
			{:else if fetchError}
				{@render message(
					'We have a problem.',
					'Loading this recording failed. This may be temporary.',
					'Try again',
					() => (retryToken += 1)
				)}
			{:else if reportAvailable && reportMissing}
				{@render message(
					'Report not generated yet.',
					"This recording's theme report hasn't been generated, or the file is missing. Use the Generate report button above to build it from the existing transcript."
				)}
			{:else if reportAvailable}
				<div class="min-h-0 flex-1 overflow-y-auto">
					{#each subtopics as subtopic, i (subtopic.id)}
						<ThemeSection {subtopic} open={i === 0} {onQuoteClick} />
					{/each}
				</div>
			{:else if categorizationFailed}
				{@render message(
					'Report generation failed.',
					'The transcript is ready, on the right, but building the report failed. Use the Generate report button above to try again.'
				)}
			{:else}
				{@render message(
					'Generating report.',
					'The transcript is ready, on the right. The report will appear here once ready.'
				)}
			{/if}
		</div>

		<!-- Right: transcript rail -->
		{#if transcriptEvents.length > 0}
			<TranscriptRail bind:this={rail} events={transcriptEvents} audioSrc={audioUrl} />
		{/if}
	{/if}
</Card.Root>

<ConversationAnalysisSection
	{analysisUrl}
	onSeekToUtterance={seekToUtterance}
	{onGenerateAnalysis}
/>
