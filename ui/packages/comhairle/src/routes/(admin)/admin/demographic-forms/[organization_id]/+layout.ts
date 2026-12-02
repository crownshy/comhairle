import { error } from '@sveltejs/kit';
import type { LayoutLoad } from './$types';
import { key } from '$lib/utils/invalidationKey';
import { tryCatchAsync } from '$lib/utils/errorHandling';
import { loadDemographics } from '../demographicApi';

export const load: LayoutLoad = async ({ parent, depends, params }) => {
	depends(key('admin/demographic-forms'));
	const { api, userOrganizations, isSuperAdmin } = await parent();

	const organization =
		userOrganizations.find((org) => org.organization.id === params.organization_id)
			?.organization ?? null;

	const managingDefaults = params.organization_id === 'default' && isSuperAdmin === true;

	if (organization === null && !managingDefaults) {
		return {
			canEdit: false,
			questions: [],
			forms: [],
			tags: []
		};
	}

	const result = await tryCatchAsync(() => loadDemographics(api, organization?.id ?? null));

	if (result.err !== null) {
		error(500, 'Could not load demographics');
	}

	return { ...result.ok, canEdit: true, managingDefaults, organizationName: organization?.name };
};
