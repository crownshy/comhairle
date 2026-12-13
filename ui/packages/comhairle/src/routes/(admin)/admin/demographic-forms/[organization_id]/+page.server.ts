import { redirect } from '@sveltejs/kit';
import type { PageServerLoad } from './$types';
import { HttpStatus } from '$lib/utils/constants';
import { resolve } from '$app/paths';

export const load: PageServerLoad = async ({ params }) => {
	redirect(
		HttpStatus.SeeOther,
		resolve('/(admin)/admin/demographic-forms/[organization_id]/forms', {
			organization_id: params.organization_id
		})
	);
};
