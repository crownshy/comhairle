<script lang="ts">
	import * as Popover from '$lib/components/ui/popover';
	import { buttonVariants } from '$lib/components/ui/button';
	import { cn } from '$lib/utils';
	import Download from '@lucide/svelte/icons/download';
	import FileText from '@lucide/svelte/icons/file-text';
	import FileBarChart2 from '@lucide/svelte/icons/file-bar-chart-2';
	import FileSearch from '@lucide/svelte/icons/file-search';
	import FileAudio from '@lucide/svelte/icons/file-audio';
	import { formatTranscriptMarkdown, formatReportMarkdown, downloadMarkdown } from './report';
	import { formatConversationAnalysisMarkdown } from './conversationAnalysis';

	interface Props {
		name: string;
		transcriptUrl: string;
		reportUrl: string;
		analysisUrl: string;
		recordingUrl: string;
		/** Hides the Report option when no report has been generated yet. */
		reportAvailable?: boolean;
	}

	let {
		name,
		transcriptUrl,
		reportUrl,
		analysisUrl,
		recordingUrl,
		reportAvailable = true
	}: Props = $props();

	let open = $state(false);
	let busy = $state<'transcript' | 'report' | 'analysis' | null>(null);

	async function downloadTranscript() {
		busy = 'transcript';
		try {
			const res = await fetch(transcriptUrl);
			if (!res.ok) throw new Error('Failed to fetch transcript');
			const data = await res.json();
			downloadMarkdown(`${name} - Transcript`, formatTranscriptMarkdown(data));
			open = false;
		} catch (err) {
			console.error(err);
		} finally {
			busy = null;
		}
	}

	async function downloadReport() {
		busy = 'report';
		try {
			const res = await fetch(reportUrl);
			if (!res.ok) throw new Error('Failed to fetch report');
			const data = await res.json();
			downloadMarkdown(`${name} - Report`, formatReportMarkdown(data));
			open = false;
		} catch (err) {
			console.error(err);
		} finally {
			busy = null;
		}
	}

	async function downloadAnalysis() {
		busy = 'analysis';
		try {
			const res = await fetch(analysisUrl);
			if (!res.ok) throw new Error('Failed to fetch conversation analysis');
			const data = await res.json();
			downloadMarkdown(`${name} - Analysis`, formatConversationAnalysisMarkdown(data));
			open = false;
		} catch (err) {
			console.error(err);
		} finally {
			busy = null;
		}
	}
</script>

<Popover.Root bind:open>
	<Popover.Trigger
		class={cn(
			buttonVariants({ variant: 'secondary' }),
			'h-auto rounded-[30px] px-3 py-2 text-lg leading-6'
		)}
	>
		Download
		<Download class="size-4" />
	</Popover.Trigger>
	<Popover.Content
		align="start"
		sideOffset={8}
		class="border-muted-foreground/20 w-52 overflow-hidden rounded-xl border p-1 shadow-lg"
	>
		<button
			type="button"
			onclick={downloadTranscript}
			disabled={busy !== null}
			class="text-foreground hover:bg-muted flex w-full items-center gap-2.5 rounded-lg px-3 py-2.5 text-base font-medium disabled:opacity-50"
		>
			<FileText class="text-primary size-4" />
			{busy === 'transcript' ? 'Preparing…' : 'Transcript'}
		</button>
		{#if reportAvailable}
			<button
				type="button"
				onclick={downloadReport}
				disabled={busy !== null}
				class="text-foreground hover:bg-muted flex w-full items-center gap-2.5 rounded-lg px-3 py-2.5 text-base font-medium disabled:opacity-50"
			>
				<FileBarChart2 class="text-primary size-4" />
				{busy === 'report' ? 'Preparing…' : 'Report'}
			</button>
		{/if}
		<button
			type="button"
			onclick={downloadAnalysis}
			disabled={busy !== null}
			class="text-foreground hover:bg-muted flex w-full items-center gap-2.5 rounded-lg px-3 py-2.5 text-base font-medium disabled:opacity-50"
		>
			<FileSearch class="text-primary size-4" />
			{busy === 'analysis' ? 'Preparing…' : 'Analysis'}
		</button>
		<!-- eslint-disable svelte/no-navigation-without-resolve -- external presigned S3 URL, not an app route -->
		<a
			href={recordingUrl}
			download={`${name} - Audio`}
			onclick={() => (open = false)}
			class="text-foreground hover:bg-muted flex items-center gap-2.5 rounded-lg px-3 py-2.5 text-base font-medium"
		>
			<FileAudio class="text-primary size-4" />
			Audio
		</a>
		<!-- eslint-enable svelte/no-navigation-without-resolve -->
	</Popover.Content>
</Popover.Root>
