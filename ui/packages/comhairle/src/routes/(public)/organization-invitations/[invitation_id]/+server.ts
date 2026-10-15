import { error, redirect } from '@sveltejs/kit';
import { InvitationDetails } from '@crownshy/api-client/api';
import { tryCatchAsync, tryFetch } from '$lib/utils/errorHandling';
import type { RequestHandler } from './$types';

export const GET: RequestHandler = async ({ params, fetch }) => {
	const invitationId = encodeURIComponent(params.invitation_id);
	const result = await tryFetch(
		`/api/organization_invitations/${invitationId}/accept`,
		{ method: 'POST' },
		fetch
	);

	if (result.err !== null) {
		if (result.err.id === 'HTTP_ERROR') {
			if (result.err.status === 401) {
				const backTo = encodeURIComponent(`/organization-invitations/${invitationId}`);
				redirect(303, `/auth/login?backTo=${backTo}`);
			}
			if (result.err.status === 403) {
				error(
					403,
					'You must administer the invited organization, and the sender must still be allowed to grant these roles.'
				);
			}
			if (result.err.status === 404) {
				error(404, 'This invitation has expired, was already used, or does not exist.');
			}
		}
		error(502, 'Could not accept this invitation. Please try again.');
	}

	const invitation = await tryCatchAsync(async () =>
		InvitationDetails.parse(await result.ok.json())
	);
	if (invitation.err !== null) {
		error(502, 'The invitation was accepted, but its conversation could not be opened.');
	}

	redirect(303, `/admin/conversations/${invitation.ok.conversation_id}`);
};
