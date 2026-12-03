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

function closeTime(conversation: LocalizedConversationDto): number | null {
	return conversation.closeDate ? Date.parse(conversation.closeDate) : null;
}

// The API returns someone's conversations in no fixed order, so the candidates are sorted to
// give the same pick on every load. Conversations with no close date go last.
function byCloseDate(direction: 'soonest' | 'latest') {
	return (a: LocalizedConversationDto, b: LocalizedConversationDto) => {
		const aTime = closeTime(a);
		const bTime = closeTime(b);
		if (aTime === bTime) return a.title.localeCompare(b.title);
		if (aTime === null) return 1;
		if (bTime === null) return -1;
		return direction === 'soonest' ? aTime - bTime : bTime - aTime;
	};
}

// Each candidate costs one to two API requests, so someone in dozens of conversations would
// trip the API rate limit on every home page load. Only the first few are checked.
export const MAX_WELCOME_CANDIDATES = 5;

/** Open conversations someone might be part way through, closing soonest first. */
export function inProgressCandidates(
	conversations: LocalizedConversationDto[]
): LocalizedConversationDto[] {
	return conversations
		.filter((conversation) => conversation.isLive && !conversation.isComplete)
		.toSorted(byCloseDate('soonest'))
		.slice(0, MAX_WELCOME_CANDIDATES);
}

/** Finished conversations that may have a report, most recently closed first. */
export function reportCandidates(
	conversations: LocalizedConversationDto[]
): LocalizedConversationDto[] {
	return conversations
		.filter((conversation) => conversation.isComplete)
		.toSorted(byCloseDate('latest'))
		.slice(0, MAX_WELCOME_CANDIDATES);
}
