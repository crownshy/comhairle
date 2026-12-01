import type { createApiClient } from '@crownshy/api-client/client';
import type {
	LocalizedConversationDto,
	LocalizedWorkflowStepWithProgressDto,
	UserDto
} from '@crownshy/api-client/api';
import { next_workflow_step_url } from '$lib/urls';
import { tryCatchAsync } from '$lib/utils/errorHandling';
import {
	stepPosition,
	welcomeName,
	type ConversationInProgress,
	type HomeWelcome
} from './homeWelcome';

type Api = ReturnType<typeof createApiClient>;

/**
 * The signed-in welcome for the home page, or null when there is nothing personal to show.
 * Any failed request just leaves its part out, so the home page still loads.
 */
export async function loadHomeWelcome(api: Api, user: UserDto | null): Promise<HomeWelcome | null> {
	if (!user) return null;

	const participating = await tryCatchAsync(() => api.GetConversationsUserIsParticipatingIn());
	if (participating.err !== null) return null;
	const conversations = participating.ok;

	const reportReady = conversations.find((conversation) => conversation.isComplete) ?? null;
	const inProgress = await findInProgress(
		api,
		conversations.filter((conversation) => conversation.isLive && !conversation.isComplete)
	);
	if (!inProgress && !reportReady) return null;

	return {
		name: welcomeName(user),
		conversationCount: conversations.length,
		inProgress,
		reportReady
	};
}

async function findInProgress(
	api: Api,
	conversations: LocalizedConversationDto[]
): Promise<ConversationInProgress | null> {
	const candidates = await Promise.all(
		conversations.map((conversation) => loadInProgress(api, conversation))
	);
	return candidates.find((candidate) => candidate !== null) ?? null;
}

// Every conversation runs its flow in its first workflow, the same one the conversation page uses.
async function loadInProgress(
	api: Api,
	conversation: LocalizedConversationDto
): Promise<ConversationInProgress | null> {
	const workflows = await tryCatchAsync(() =>
		api.ListConversationWorkflows({ params: { conversation_id: conversation.id } })
	);
	if (workflows.err !== null || workflows.ok.length === 0) return null;
	const workflowId = workflows.ok[0].id;

	const steps = await tryCatchAsync(() =>
		api.ListConversationWorkflowSteps({
			params: { conversation_id: conversation.id, workflow_id: workflowId },
			queries: { withUserProgress: true }
		})
	);
	if (steps.err !== null) return null;

	const position = stepPosition(steps.ok as LocalizedWorkflowStepWithProgressDto[]);
	if (!position) return null;

	return {
		...position,
		conversation,
		continueHref: next_workflow_step_url(conversation.id, workflowId)
	};
}
