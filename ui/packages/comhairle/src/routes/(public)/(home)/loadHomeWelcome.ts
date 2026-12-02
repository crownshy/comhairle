import type { createApiClient } from '@crownshy/api-client/client';
import type {
	LocalizedConversationDto,
	LocalizedWorkflowStepWithProgressDto,
	UserDto
} from '@crownshy/api-client/api';
import { next_workflow_step_url } from '$lib/urls';
import { tryCatchAsync } from '$lib/utils/errorHandling';
import {
	inProgressCandidates,
	reportCandidates,
	stepPosition,
	welcomeName,
	type ConversationInProgress,
	type HomeWelcome
} from '$lib/utils/homeWelcome';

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

	const [inProgress, reportReady] = await Promise.all([
		findInProgress(api, inProgressCandidates(conversations)),
		findReportReady(api, reportCandidates(conversations))
	]);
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
	candidates: LocalizedConversationDto[]
): Promise<ConversationInProgress | null> {
	const loaded = await Promise.all(
		candidates.map((conversation) => loadInProgress(api, conversation))
	);
	return loaded.find((candidate) => candidate !== null) ?? null;
}

// A finished conversation doesn't always have a report, and the API also returns unpublished
// drafts, so only link to one that is public. Picks the first in candidate order.
async function findReportReady(
	api: Api,
	candidates: LocalizedConversationDto[]
): Promise<LocalizedConversationDto | null> {
	const published = await Promise.all(
		candidates.map(async (conversation) => {
			const report = await tryCatchAsync(() =>
				api.GetReportForConversation({ params: { conversation_id: conversation.id } })
			);
			return report.err === null && report.ok.isPublic;
		})
	);
	return candidates.find((_, index) => published[index]) ?? null;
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
