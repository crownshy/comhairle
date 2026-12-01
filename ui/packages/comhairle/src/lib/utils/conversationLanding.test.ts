import { describe, expect, it } from 'vitest';
import { conversationLandingUrl, publicConversationUrl } from './conversationLanding';

const BASE = '/admin/conversations/c1';

describe('conversationLandingUrl', () => {
	it('opens a draft on Configure', () => {
		expect(conversationLandingUrl({ id: 'c1', isLive: false, isComplete: false })).toBe(
			`${BASE}/configure`
		);
	});

	it('opens a live conversation on Monitor', () => {
		expect(conversationLandingUrl({ id: 'c1', isLive: true, isComplete: false })).toBe(
			`${BASE}/monitor`
		);
	});

	it('opens a completed conversation on its Report', () => {
		expect(conversationLandingUrl({ id: 'c1', isLive: true, isComplete: true })).toBe(
			`${BASE}/report`
		);
	});

	it('opens Configure for a completed conversation that never went live', () => {
		expect(conversationLandingUrl({ id: 'c1', isLive: false, isComplete: true })).toBe(
			`${BASE}/configure`
		);
	});

	it('opens Moderate for a moderator, whatever the status', () => {
		expect(
			conversationLandingUrl({ id: 'c1', isLive: true, isComplete: false }, 'moderation')
		).toBe(`${BASE}/moderate`);
		expect(
			conversationLandingUrl({ id: 'c1', isLive: false, isComplete: false }, 'moderation')
		).toBe(`${BASE}/moderate`);
	});
});

describe('publicConversationUrl', () => {
	it('opens a running conversation by its slug', () => {
		expect(publicConversationUrl({ id: 'c1', slug: 'climate', isComplete: false })).toBe(
			'/conversations/climate'
		);
	});

	it('opens the report of a completed conversation, by id when there is no slug', () => {
		expect(publicConversationUrl({ id: 'c1', slug: null, isComplete: true })).toBe(
			'/conversations/c1/report'
		);
	});
});
