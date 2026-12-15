import type { PageLoad } from './$types';
import { notifications } from '$lib/notifications.svelte';
import { redirect } from '@sveltejs/kit';
import { resolve } from '$app/paths';
import { key } from '$lib/utils/invalidationKey';

export const load: PageLoad = async ({ params, parent, depends }) => {
	depends(key('admin/event'));
	const { conversation_id, event_id, recording_id } = params;
	const { api, conversation, events } = await parent();

	const eventPath = resolve('/(admin)/admin/conversations/[conversation_id]/events/[event_id]', {
		conversation_id,
		event_id
	});

	const event = events.find((e) => e.id === event_id);
	if (!event) {
		redirect(302, `${eventPath}?subtab=recordings`);
	}

	try {
		const detail = await api.GetAudioRecording({
			params: { conversation_id, event_id, recording_id }
		});

		return {
			conversation,
			event,
			recording: detail.recording,
			downloads: detail.downloads
		};
	} catch (e) {
		console.error(e);
		notifications.addFlash({ priority: 'WARNING', message: 'Problem loading recording' });
		redirect(302, `${eventPath}?subtab=recordings`);
	}
};
