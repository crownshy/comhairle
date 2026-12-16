<script lang="ts">
	import EventTranscriptViewer from './transcript-viewer/EventTranscriptViewer.svelte';
	import { apiClient } from '@crownshy/api-client/client';
	import { notifications } from '$lib/notifications.svelte';
	import { invalidate } from '$app/navigation';
	import { key } from '$lib/utils/invalidationKey';
	import { resolve } from '$app/paths';
	import { permissions } from '$lib/permissions.svelte';

	let { data } = $props();

	const conversation = $derived(data.conversation);
	const event = $derived(data.event);
	const recording = $derived(data.recording);
	const downloads = $derived(data.downloads);

	const canEdit = $derived(
		permissions.can('conversation', 'conversation_update', conversation.id)
	);

	const backHref = $derived(
		`${resolve('/(admin)/admin/conversations/[conversation_id]/events/[event_id]', {
			conversation_id: conversation.id,
			event_id: event.id
		})}?subtab=recordings`
	);

	async function retryProcessing() {
		if (!canEdit) return;
		try {
			await apiClient.ProcessAudioRecording(undefined, {
				params: {
					conversation_id: conversation.id,
					event_id: event.id,
					recording_id: recording.id
				}
			});
			notifications.send({ message: 'Processing restarted', priority: 'INFO' });
			await invalidate(key('admin/event'));
		} catch (e) {
			console.error(e);
			notifications.send({ message: 'Failed to restart processing', priority: 'ERROR' });
		}
	}

	async function regenerateReport() {
		if (!canEdit) return;
		try {
			await apiClient.RegenerateAudioRecordingReport(undefined, {
				params: {
					conversation_id: conversation.id,
					event_id: event.id,
					recording_id: recording.id
				}
			});
			notifications.send({ message: 'Report generation started', priority: 'INFO' });
		} catch (e) {
			console.error(e);
			notifications.send({ message: 'Failed to start report generation', priority: 'ERROR' });
		}
	}

	async function generateAnalysis() {
		if (!canEdit) return;
		try {
			await apiClient.AnalyzeAudioRecording(undefined, {
				params: {
					conversation_id: conversation.id,
					event_id: event.id,
					recording_id: recording.id
				}
			});
			notifications.send({ message: 'Conversation analysis started', priority: 'INFO' });
		} catch (e) {
			console.error(e);
			notifications.send({
				message: 'Failed to start conversation analysis',
				priority: 'ERROR'
			});
		}
	}
</script>

<div class="py-6">
	<EventTranscriptViewer
		name={recording.name}
		status={recording.status}
		eventTitle={event.name}
		audioUrl={downloads.recordingUrl}
		transcriptionUrl={downloads.transcriptUrl}
		reportUrl={downloads.reportUrl}
		analysisUrl={downloads.analysisUrl}
		{backHref}
		onRetry={canEdit ? retryProcessing : undefined}
		onRegenerateReport={canEdit ? regenerateReport : undefined}
		onGenerateAnalysis={canEdit ? generateAnalysis : undefined}
	/>
</div>
