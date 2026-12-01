import type {
	LocalizedConversationDto,
	LocalizedWorkflowStepWithProgressDto,
	UserDto
} from '@crownshy/api-client/api';

export type StepPosition = {
	stepNumber: number;
	stepCount: number;
};

export type ConversationInProgress = StepPosition & {
	conversation: LocalizedConversationDto;
	continueHref: string;
};

export type HomeWelcome = {
	name: string | null;
	conversationCount: number;
	inProgress: ConversationInProgress | null;
	reportReady: LocalizedConversationDto | null;
};

/** Where someone is in a flow they have started but not finished, or null otherwise. */
export function stepPosition(steps: LocalizedWorkflowStepWithProgressDto[]): StepPosition | null {
	const doneCount = steps.filter((step) => step.progressStatus === 'done').length;
	const hasStarted = steps.some((step) => step.progressStatus !== 'not_started');
	if (!hasStarted || doneCount === steps.length) return null;
	return { stepNumber: doneCount + 1, stepCount: steps.length };
}

/** Guests have no name of their own, so they are welcomed without one. */
export function welcomeName(user: UserDto): string | null {
	if (user.authType === 'guest') return null;
	return user.username?.trim() || null;
}
