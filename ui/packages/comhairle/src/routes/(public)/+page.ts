import type { PageLoad } from './$types';
import { getPage, calcOffset } from '$lib/pagination';
import { tryCatchAsync } from '$lib/utils/errorHandling';
import QueryParams from '$lib/interfaces/QueryParams.svelte';
import type { ConversationsParams } from '$lib/interfaces/QueryParams.types';
import { key } from '$lib/utils/invalidationKey';
import Conversation from '$lib/interfaces/Conversation';
import { loadHomeWelcome } from './loadHomeWelcome';

const FEATURED_LIMIT = 5;

export const load: PageLoad = async ({ parent, url, depends }) => {
	depends(key('public/conversations'));
	depends(key('public/participation'));
	depends(key('public/user-progress'));
	depends(key('public/report'));
	const p = await parent();

	const CONVERSATION_PAGE_SIZE = 12;
	const search = QueryParams.get<ConversationsParams>('search', url);

	const [conversations, featured, homeWelcome] = await Promise.all([
		tryCatchAsync(() =>
			p.api.ListConversations({
				queries: {
					// Closed conversations stay off the home page until their reports are published.
					...Conversation.getParams('live'),
					keyword: search === undefined ? undefined : String(search),
					limit: CONVERSATION_PAGE_SIZE,
					offset: calcOffset({ page: getPage(url), pageSize: CONVERSATION_PAGE_SIZE })
				}
			})
		),
		tryCatchAsync(() =>
			p.api.ListConversations({
				queries: {
					...Conversation.getParams('live'),
					is_featured: true,
					limit: FEATURED_LIMIT
				}
			})
		),
		loadHomeWelcome(p.api, p.user)
	]);

	return {
		conversations,
		homeWelcome,
		// The carousel is extra, so a failed request hides it rather than erroring the page.
		featuredConversations: featured.err === null ? featured.ok.records : [],
		CONVERSATION_PAGE_SIZE,
		// Read once here so the browser reuses the server's clock when it hydrates, and closing
		// labels don't flip between "today" and "tomorrow" around midnight.
		now: new Date()
	};
};
