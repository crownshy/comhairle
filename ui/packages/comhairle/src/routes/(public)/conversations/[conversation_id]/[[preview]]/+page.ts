import type { PageLoad } from './$types';
import { tryCatchAsync } from '$lib/utils/errorHandling';
import { key } from '$lib/utils/invalidationKey';

// A finished conversation doesn't always have a published report, so the landing page
// checks publication itself rather than assuming "closed" means "report ready".
export const load: PageLoad = async ({ parent, depends }) => {
	depends(key('public/report'));
	const { api, conversation } = await parent();

	if (!conversation.isComplete) {
		return { reportPublished: false };
	}

	const report = await tryCatchAsync(() =>
		api.GetReportForConversation({ params: { conversation_id: conversation.id } })
	);

	return { reportPublished: report.err === null && report.ok.isPublic };
};
