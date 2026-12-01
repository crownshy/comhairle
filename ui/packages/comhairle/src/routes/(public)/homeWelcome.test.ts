import { describe, expect, it } from 'vitest';
import type {
	LocalizedWorkflowStepWithProgressDto,
	ProgressStatus,
	UserDto
} from '@crownshy/api-client/api';
import { stepPosition, welcomeName } from './homeWelcome';

function steps(...statuses: ProgressStatus[]) {
	return statuses.map((progressStatus) => ({
		progressStatus
	})) as LocalizedWorkflowStepWithProgressDto[];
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
