import { describe, expect, it, vi } from 'vitest';
import { GET } from './+server';

const invitationId = 'c0fcd991-38e3-459a-8be8-b6539c32dc33';
const conversationId = '3b96093d-cb2f-4dcf-aa70-e363fd7f8e71';

function event(fetch: typeof globalThis.fetch) {
	return { params: { invitation_id: invitationId }, fetch } as Parameters<typeof GET>[0];
}

describe('organization invitation email link', () => {
	it('accepts the invitation and redirects to its conversation without a review page', async () => {
		const fetch = vi.fn<typeof globalThis.fetch>().mockResolvedValue(
			Response.json({
				id: invitationId,
				conversation_id: conversationId,
				conversation_title: 'Example Conversation',
				organization_id: '98b9087a-c7f2-4c8b-9a7a-f2f6d1dde417',
				organization_name: 'Example Organization',
				roles: ['observer'],
				expires_at: '2026-12-16T00:00:00Z',
				can_accept: true
			})
		);

		await expect(GET(event(fetch))).rejects.toMatchObject({
			status: 303,
			location: `/admin/conversations/${conversationId}`
		});
		expect(fetch).toHaveBeenCalledWith(`/api/organization_invitations/${invitationId}/accept`, {
			method: 'POST',
			credentials: 'include'
		});
	});

	it('sends an unauthenticated recipient to sign in and return to the email link', async () => {
		const fetch = vi
			.fn<typeof globalThis.fetch>()
			.mockResolvedValue(Response.json({ err: 'No logged in user' }, { status: 401 }));

		await expect(GET(event(fetch))).rejects.toMatchObject({
			status: 303,
			location: `/auth/login?backTo=${encodeURIComponent(`/organization-invitations/${invitationId}`)}`
		});
	});

	it.each([403, 404, 500])(
		'surfaces an API %i instead of redirecting as accepted',
		async (status) => {
			const fetch = vi
				.fn<typeof globalThis.fetch>()
				.mockResolvedValue(Response.json({ err: 'Cannot accept invitation' }, { status }));

			await expect(GET(event(fetch))).rejects.toMatchObject({
				status: status === 500 ? 502 : status
			});
		}
	);

	it('reports a network failure without pretending the invitation was accepted', async () => {
		const fetch = vi.fn<typeof globalThis.fetch>().mockRejectedValue(new Error('offline'));

		await expect(GET(event(fetch))).rejects.toMatchObject({ status: 502 });
	});
});
