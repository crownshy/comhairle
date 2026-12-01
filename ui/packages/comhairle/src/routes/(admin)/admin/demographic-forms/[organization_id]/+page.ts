import { error } from '@sveltejs/kit';
import type { PageLoad } from './$types';
import { key } from '$lib/utils/invalidationKey';
import { tryCatchAsync } from '$lib/utils/errorHandling';
import { loadDemographics } from '../demographicApi';

export const load: PageLoad = async ({ parent, depends, params }) => {
	depends(key('admin/demographic-forms'));
	const { api, userOrganizations } = await parent();

	const organization =
		userOrganizations.find((org) => org.id === params.organization_id)?.organization ?? null;

	const result = await tryCatchAsync(() => loadDemographics(api, organization?.id ?? null));

	if (result.err !== null) {
		error(500, 'Could not load demographics');
	}

	return { ...result.ok, canEdit: true };
};
