<script lang="ts">
	import FileAudio from '@lucide/svelte/icons/file-audio';
	import Trash2 from '@lucide/svelte/icons/trash-2';
	import Plus from '@lucide/svelte/icons/plus';
	import RefreshCw from '@lucide/svelte/icons/refresh-cw';
	import { Button } from '$lib/components/ui/button';
	import { Input } from '$lib/components/ui/input';
	import { Progress } from '$lib/components/ui/progress';
	import { notifications } from '$lib/notifications.svelte';
	import { invalidate } from '$app/navigation';
	import { key } from '$lib/utils/invalidationKey';
	import { apiClient } from '@crownshy/api-client/client';
	import type {
		AudioRecordingDto,
		AudioRecordingStatus,
		RecordingDownloadUrls
	} from '@crownshy/api-client/api';
	import { Second } from '$lib/utils/units';
	import EventTranscriptViewer from './transcript-viewer/EventTranscriptViewer.svelte';

	type Props = {
		conversation_id: string;
		event_id: string;
		event_name: string;
		recordings: AudioRecordingDto[];
		editable?: boolean;
	};

	let { conversation_id, event_id, event_name, recordings, editable = true }: Props = $props();

	// The recording the viewer currently shows. `null` means "no explicit pick
	// yet, use the default" so a deleted selection (or the initial render)
	// falls back cleanly instead of pointing at a recording that's gone.
	let explicitSelectionId = $state<string | null>(null);

	const defaultRecordingId = $derived(
		[...recordings].sort((a, b) => b.createdAt.localeCompare(a.createdAt))[0]?.id ?? null
	);

	const selectedRecordingId = $derived(
		explicitSelectionId && recordings.some((r) => r.id === explicitSelectionId)
			? explicitSelectionId
			: defaultRecordingId
	);

	const selectedRecording = $derived(recordings.find((r) => r.id === selectedRecordingId));

	// TODO: Merge with interfaces/Media.ts
	const maxSizeMB = 500;
	const maxSizeBytes = maxSizeMB * 1024 * 1024;
	const accept = '.wav,.mp3,.m4a,.mp4,.ogg,.webm,.flac,audio/*';
	const supportedExtensions = ['wav', 'mp3', 'm4a', 'mp4', 'ogg', 'webm', 'flac'] as const;
	type SupportedExtension = (typeof supportedExtensions)[number];

	function extractExtension(name: string): SupportedExtension | null {
		const dot = name.lastIndexOf('.');
		if (dot < 0) return null;
		const ext = name.slice(dot + 1).toLowerCase();
		const normalised = ext === 'oga' ? 'ogg' : ext;
		return (supportedExtensions as readonly string[]).includes(normalised)
			? (normalised as SupportedExtension)
			: null;
	}

	type UploadRow = {
		key: string;
		name: string;
		file: File | null;
		progress: number;
		state: 'idle' | 'uploading' | 'done' | 'error';
		error?: string;
	};

	function makeRow(): UploadRow {
		return {
			key: crypto.randomUUID(),
			name: '',
			file: null,
			progress: 0,
			state: 'idle'
		};
	}

	let rows = $state<UploadRow[]>([makeRow()]);
	let isUploading = $state(false);
	let isDraggingOver = $state<string | null>(null);

	let downloads = $state<Record<string, RecordingDownloadUrls>>({});
	let loadingDownloads = $state<Set<string>>(new Set());
	let deletingIds = $state<Set<string>>(new Set());

	const isInFlight = (s: AudioRecordingStatus) => s === 'transcribing' || s === 'categorizing';
	const hasInFlight = $derived(recordings.some((r) => isInFlight(r.status)));

	function addRow() {
		if (!editable) return;
		rows = [...rows, makeRow()];
	}

	function removeRow(key: string) {
		if (!editable) return;
		rows = rows.filter((r) => r.key !== key);
		if (rows.length === 0) rows = [makeRow()];
	}

	function chooseFile(row: UploadRow, file: File | null) {
		if (!editable || !file) return;
		if (file.size > maxSizeBytes) {
			notifications.send({
				message: `File "${file.name}" exceeds ${maxSizeMB}MB limit`,
				priority: 'ERROR'
			});
			return;
		}
		row.file = file;
		row.progress = 0;
		row.state = 'idle';
		row.error = undefined;
		if (!row.name.trim()) {
			const dot = file.name.lastIndexOf('.');
			row.name = dot > 0 ? file.name.slice(0, dot) : file.name;
		}
		rows = [...rows];
	}

	function uploadToSignedUrl(
		file: File,
		url: string,
		onProgress: (pct: number) => void
	): Promise<void> {
		return new Promise((resolve, reject) => {
			const xhr = new XMLHttpRequest();
			xhr.open('PUT', url, true);
			xhr.upload.onprogress = (e) => {
				if (e.lengthComputable) {
					onProgress(Math.round((e.loaded / e.total) * 100));
				}
			};
			xhr.onload = () => {
				if (xhr.status >= 200 && xhr.status < 300) {
					onProgress(100);
					resolve();
				} else {
					reject(new Error(`Upload failed (${xhr.status})`));
				}
			};
			xhr.onerror = () => reject(new Error('Network error during upload'));
			xhr.send(file);
		});
	}

	async function uploadRow(row: UploadRow): Promise<boolean> {
		if (!editable) return false;
		const name = row.name.trim();
		if (!row.file) {
			row.state = 'error';
			row.error = 'Choose a file';
			rows = [...rows];
			return false;
		}
		const ext = extractExtension(row.file.name);
		if (!ext) {
			row.state = 'error';
			row.error = `Unsupported format. Use: ${supportedExtensions.join(', ')}.`;
			rows = [...rows];
			return false;
		}
		row.state = 'uploading';
		row.progress = 0;
		row.error = undefined;
		rows = [...rows];
		try {
			const created = await apiClient.CreateAudioRecording(
				{ name, fileExtension: ext },
				{ params: { conversation_id, event_id } }
			);
			if (!editable) throw new Error('Event Edit access is required');
			await uploadToSignedUrl(row.file, created.uploadUrl, (pct) => {
				row.progress = pct;
				rows = [...rows];
			});
			if (!editable) throw new Error('Event Edit access is required');
			await apiClient.ProcessAudioRecording(undefined, {
				params: { conversation_id, event_id, recording_id: created.recording.id }
			});
			row.state = 'done';
			rows = [...rows];
			return true;
		} catch (e) {
			console.error(e);
			row.state = 'error';
			row.error = e instanceof Error ? e.message : 'Upload failed';
			rows = [...rows];
			return false;
		}
	}

	async function startUpload() {
		if (!editable || isUploading) return;
		const pending = rows.filter((r) => r.state !== 'done');
		const names = pending.map((r) => r.name.trim());
		if (names.some((n) => !n)) {
			notifications.send({ message: 'Each recording needs a name', priority: 'ERROR' });
			return;
		}
		if (new Set(names).size !== names.length) {
			notifications.send({
				message: 'Recording names must be unique within this batch',
				priority: 'ERROR'
			});
			return;
		}
		const existing = new Set(recordings.map((r) => r.name));
		const clash = names.find((n) => existing.has(n));
		if (clash) {
			notifications.send({
				message: `"${clash}" is already used by an existing recording`,
				priority: 'ERROR'
			});
			return;
		}
		if (pending.some((r) => !r.file)) {
			notifications.send({ message: 'Each row needs an audio file', priority: 'ERROR' });
			return;
		}

		isUploading = true;
		let successCount = 0;
		try {
			for (const row of pending) {
				const ok = await uploadRow(row);
				if (ok) successCount += 1;
			}
		} finally {
			isUploading = false;
		}

		if (successCount > 0) {
			notifications.send({
				message: `Uploaded ${successCount} recording${successCount === 1 ? '' : 's'} — transcription started`,
				priority: 'INFO'
			});
			// Keep failed rows so the user can fix and retry; drop successful ones.
			rows = rows.filter((r) => r.state !== 'done');
			if (rows.length === 0) rows = [makeRow()];
			await invalidate(key('admin/event'));
		}
	}

	async function deleteRecording(recording: AudioRecordingDto) {
		if (!editable) return;
		const ok = window.confirm(
			`Delete recording "${recording.name}"? This removes its audio, transcript, and report. This cannot be undone.`
		);
		if (!ok) return;
		deletingIds.add(recording.id);
		deletingIds = new Set(deletingIds);
		try {
			await apiClient.DeleteAudioRecording(undefined, {
				params: { conversation_id, event_id, recording_id: recording.id }
			});
			notifications.send({ message: `Deleted "${recording.name}"`, priority: 'INFO' });
			await invalidate(key('admin/event'));
		} catch (e) {
			console.error(e);
			notifications.send({
				message: `Failed to delete "${recording.name}"`,
				priority: 'ERROR'
			});
		} finally {
			deletingIds.delete(recording.id);
			deletingIds = new Set(deletingIds);
		}
	}

	function deleteRecordingById(ref: { id: string; name: string }) {
		const full = recordings.find((r) => r.id === ref.id);
		if (full) deleteRecording(full);
	}

	async function retryProcessing(recordingId: string) {
		if (!editable) return;
		try {
			await apiClient.ProcessAudioRecording(undefined, {
				params: { conversation_id, event_id, recording_id: recordingId }
			});
			notifications.send({ message: 'Processing restarted', priority: 'INFO' });
			await invalidate(key('admin/event'));
		} catch (e) {
			console.error(e);
			notifications.send({ message: 'Failed to restart processing', priority: 'ERROR' });
		}
	}

	async function refreshStatus() {
		await invalidate(key('admin/event'));
	}

	async function loadDownloads(recordingId: string) {
		if (downloads[recordingId] || loadingDownloads.has(recordingId)) return;
		loadingDownloads.add(recordingId);
		loadingDownloads = new Set(loadingDownloads);
		try {
			const detail = await apiClient.GetAudioRecording({
				params: { conversation_id, event_id, recording_id: recordingId }
			});
			downloads = { ...downloads, [recordingId]: detail.downloads };
		} catch (e) {
			console.error(e);
		} finally {
			loadingDownloads.delete(recordingId);
			loadingDownloads = new Set(loadingDownloads);
		}
	}

	// Statuses where we know the audio is in storage (so download URLs are
	// worth pre-fetching). `awaiting_upload` and `transcription_failed` rows
	// may have no audio at all, so we skip them.
	function hasStoredAudio(status: AudioRecordingStatus): boolean {
		return (
			status === 'transcribing' ||
			status === 'categorizing' ||
			status === 'complete' ||
			status === 'categorization_failed'
		);
	}

	$effect(() => {
		for (const r of recordings) {
			if (hasStoredAudio(r.status) && !downloads[r.id] && !loadingDownloads.has(r.id)) {
				loadDownloads(r.id);
			}
		}
	});

	$effect(() => {
		if (!hasInFlight) return;
		const interval = setInterval(() => {
			invalidate(key('admin/event'));
		}, 10 * Second);
		return () => clearInterval(interval);
	});
</script>

{#snippet dropZone(row: UploadRow)}
	<div
		role="button"
		tabindex="0"
		class="border-input dark:bg-input/30 flex cursor-pointer flex-col items-center gap-3 rounded-xl border bg-gray-50 p-6 transition-colors"
		class:bg-gray-100={isDraggingOver === row.key}
		class:border-primary={isDraggingOver === row.key}
		ondrop={(e) => {
			e.preventDefault();
			isDraggingOver = null;
			const f = e.dataTransfer?.files?.[0];
			if (f) chooseFile(row, f);
		}}
		ondragover={(e) => {
			e.preventDefault();
			isDraggingOver = row.key;
		}}
		ondragleave={(e) => {
			e.preventDefault();
			isDraggingOver = null;
		}}
		onkeydown={(e) => {
			if (e.key === 'Enter') {
				(
					e.currentTarget.querySelector('input[type=file]') as HTMLInputElement | null
				)?.click();
			}
		}}
	>
		<FileAudio class="h-7 w-7 text-gray-400" />
		{#if row.file}
			<div class="text-foreground text-sm font-medium">{row.file.name}</div>
			<div class="text-muted-foreground text-xs">
				{(row.file.size / 1024 / 1024).toFixed(1)} MB
			</div>
		{:else}
			<div class="text-foreground text-sm">Drag an audio file here, or</div>
		{/if}
		<label class="cursor-pointer">
			<input
				type="file"
				{accept}
				class="hidden"
				disabled={isUploading}
				onchange={(e) => {
					const f = (e.target as HTMLInputElement).files?.[0] ?? null;
					chooseFile(row, f);
				}}
			/>
			<span
				class="border-input hover:bg-accent bg-background inline-flex items-center rounded-md border px-3 py-1.5 text-sm"
			>
				{row.file ? 'Choose a different file' : 'Choose file'}
			</span>
		</label>
		{#if row.state === 'uploading' || row.state === 'done'}
			<div class="w-full">
				<Progress value={row.progress} class="h-2" />
				<div class="text-muted-foreground mt-1 text-center text-xs">
					{row.state === 'done' ? 'Uploaded' : `${row.progress}%`}
				</div>
			</div>
		{:else if row.state === 'error'}
			<div class="text-destructive text-xs">{row.error}</div>
		{/if}
	</div>
{/snippet}

<div class="flex flex-col gap-8 py-6">
	{#if recordings.length > 0}
		<section class="flex flex-col gap-3">
			<div class="flex items-center justify-between">
				<h2 class="text-2xl font-bold">Recordings</h2>
				<Button variant="outline" size="sm" onclick={refreshStatus}>
					<RefreshCw class="mr-2 h-4 w-4" />
					Refresh
				</Button>
			</div>

			{#if selectedRecording}
				{@const current = selectedRecording}
				{@const recordingDownloads = downloads[current.id]}
				{#if recordingDownloads || !hasStoredAudio(current.status)}
					<EventTranscriptViewer
						recordingId={current.id}
						name={current.name}
						status={current.status}
						eventTitle={event_name}
						audioUrl={recordingDownloads?.recordingUrl ?? ''}
						transcriptionUrl={recordingDownloads?.transcriptUrl ?? ''}
						reportUrl={recordingDownloads?.reportUrl ?? ''}
						recordings={recordings.map((r) => ({ id: r.id, name: r.name }))}
						{editable}
						onSelectRecording={(id) => (explicitSelectionId = id)}
						onDeleteRecording={editable ? deleteRecordingById : undefined}
						onRetry={editable ? () => retryProcessing(current.id) : undefined}
					/>
				{:else}
					<!-- hasStoredAudio is true but loadDownloads hasn't resolved yet -->
					<div
						class="border-border text-muted-foreground flex min-h-[200px] items-center justify-center rounded-[30px] border"
					>
						<div
							class="border-muted border-t-primary size-8 animate-spin rounded-full border-4"
						></div>
					</div>
				{/if}
			{/if}

			{#if hasInFlight}
				<p class="text-muted-foreground text-xs">
					Processing audio… status will refresh automatically every 10 seconds.
				</p>
			{/if}
		</section>
	{/if}

	{#if editable}
		<section class="flex flex-col gap-4">
			<div class="flex flex-col gap-1">
				<h2 class="text-2xl font-bold">
					{recordings.length > 0 ? 'Add more recordings' : 'Upload recordings'}
				</h2>
				<p class="text-muted-foreground text-sm">
					Audio up to {maxSizeMB}MB per file. Upload one recording per room — add a row
					for each.
				</p>
			</div>

			{#each rows as row (row.key)}
				<div class="border-border flex flex-col gap-3 rounded-lg border p-4">
					<div class="flex items-center justify-between gap-3">
						<div class="flex flex-1 items-center gap-2">
							<label
								class="text-sm font-semibold whitespace-nowrap"
								for="name-{row.key}"
							>
								Name
							</label>
							<Input
								id="name-{row.key}"
								class="max-w-xs"
								bind:value={row.name}
								disabled={isUploading}
								placeholder="e.g. Main room, Breakout 1"
							/>
						</div>
						<Button
							variant="ghost"
							title="Delete recording entry"
							size="sm"
							onclick={() => removeRow(row.key)}
							disabled={isUploading || rows.length === 1}
						>
							<Trash2 class="h-4 w-4" />
						</Button>
					</div>
					{@render dropZone(row)}
				</div>
			{/each}

			<div class="flex flex-wrap items-center gap-3">
				<Button variant="outline" onclick={addRow} disabled={isUploading}>
					<Plus class="mr-2 h-4 w-4" /> Add another recording
				</Button>
				<Button onclick={startUpload} disabled={isUploading}>
					{isUploading ? 'Uploading…' : 'Upload'}
				</Button>
			</div>
		</section>
	{:else if recordings.length === 0}
		<p class="text-muted-foreground text-base">No recordings yet.</p>
	{/if}
</div>
