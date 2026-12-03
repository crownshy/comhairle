import { describe, expect, it } from 'vitest';
import type {
	LocalizedConversationDto,
	LocalizedWorkflowStepWithProgressDto,
	ProgressStatus,
	UserDto
} from '@crownshy/api-client/api';
import {
	MAX_WELCOME_CANDIDATES,
	inProgressCandidates,
	reportCandidates,
	stepPosition,
	welcomeName
} from './homeWelcome';

function steps(...statuses: ProgressStatus[]) {
	return statuses.map((progressStatus) => ({
		progressStatus
	})) as LocalizedWorkflowStepWithProgressDto[];
}

function conversation(
	title: string,
	fields: Partial<LocalizedConversationDto> = {}
): LocalizedConversationDto {
	return { title, isLive: true, isComplete: false, ...fields } as LocalizedConversationDto;
}

function titles(conversations: LocalizedConversationDto[]) {
	return conversations.map((each) => each.title);
}

function user(fields: Partial<UserDto>): UserDto {
	return { authType: 'otp', emailVerified: true, id: 'user-id', ...fields };
}

describe('stepPosition', () => {
	it('is null before the first step is started', () => {
		expect(stepPosition(steps('not_started', 'not_started'))).toBeNull();
	});

	it('is null once every step is done', () => {
		expect(stepPosition(steps('done', 'done'))).toBeNull();
	});

	it('is null for a flow with no steps', () => {
		expect(stepPosition([])).toBeNull();
	});

	it('points at the step after the last one done', () => {
		expect(stepPosition(steps('done', 'done', 'not_started', 'not_started'))).toEqual({
			stepNumber: 3,
			stepCount: 4
		});
	});

	it('counts a first step that is open but not done', () => {
		expect(stepPosition(steps('in_progress', 'not_started'))).toEqual({
			stepNumber: 1,
			stepCount: 2
		});
	});
});

describe('welcomeName', () => {
	it('uses the username', () => {
		expect(welcomeName(user({ username: 'Ailsa' }))).toBe('Ailsa');
	});

	it('has no name for a guest', () => {
		expect(welcomeName(user({ authType: 'guest', username: 'guest-1234' }))).toBeNull();
	});

	it('has no name when the username is missing or blank', () => {
		expect(welcomeName(user({ username: null }))).toBeNull();
		expect(welcomeName(user({ username: '  ' }))).toBeNull();
	});
});

describe('inProgressCandidates', () => {
	it('keeps open conversations, closing soonest first and undated last', () => {
		const picked = inProgressCandidates([
			conversation('Undated'),
			conversation('Later', { closeDate: '2026-12-20' }),
			conversation('Finished', { isComplete: true, closeDate: '2026-11-01' }),
			conversation('Draft', { isLive: false }),
			conversation('Sooner', { closeDate: '2026-12-05' })
		]);
		expect(titles(picked)).toEqual(['Sooner', 'Later', 'Undated']);
	});
});

describe('candidate cap', () => {
	const many = Array.from({ length: 40 }, (_, index) =>
		conversation(`Conversation ${index}`, {
			closeDate: `2026-12-${String((index % 28) + 1).padStart(2, '0')}`
		})
	);

	it('checks only the first few open conversations', () => {
		expect(inProgressCandidates(many)).toHaveLength(MAX_WELCOME_CANDIDATES);
	});

	it('checks only the first few finished conversations', () => {
		const finished = many.map((each) => ({ ...each, isComplete: true }));
		expect(reportCandidates(finished)).toHaveLength(MAX_WELCOME_CANDIDATES);
	});
});

describe('reportCandidates', () => {
	it('keeps finished conversations, most recently closed first and undated last', () => {
		const picked = reportCandidates([
			conversation('Undated', { isComplete: true }),
			conversation('Older', { isComplete: true, closeDate: '2026-10-01' }),
			conversation('Open', { closeDate: '2026-12-20' }),
			conversation('Newer', { isComplete: true, closeDate: '2026-11-15' })
		]);
		expect(titles(picked)).toEqual(['Newer', 'Older', 'Undated']);
	});

	it('breaks ties by title so the pick is the same on every load', () => {
		const picked = reportCandidates([
			conversation('B', { isComplete: true }),
			conversation('A', { isComplete: true })
		]);
		expect(titles(picked)).toEqual(['A', 'B']);
	});
});
