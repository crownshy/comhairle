import type { LayoutLoad } from './$types';
import { key } from '$lib/utils/invalidationKey';
import { loadHomeWelcome } from './loadHomeWelcome';

// The welcome loads here rather than in the page so searching or paging the list, which
// changes the URL and re-runs the page load, doesn't fetch it again.
export const load: LayoutLoad = async ({ parent, depends }) => {
	depends(key('public/participation'));
	depends(key('public/user-progress'));
	depends(key('public/report'));
	const { api, user } = await parent();

	return { homeWelcome: await loadHomeWelcome(api, user) };
};
