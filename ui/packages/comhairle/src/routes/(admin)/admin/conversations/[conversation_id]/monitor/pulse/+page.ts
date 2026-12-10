import type { PageLoad } from './$types';
import { key } from '$lib/utils/invalidationKey';
import { tryCatchAsync } from '$lib/utils/errorHandling';
import { buildLivePulse } from './buildLivePulse';
import { PLATFORM_TIME_ZONE } from '$lib/utils/date-time';
import { today } from '@internationalized/date';

export const load: PageLoad = async ({ parent, params, depends }) => {
	depends(key('admin/conversation/monitor'));

	const { workflowSteps, workflows, api, conversation } = await parent();
	const { conversation_id } = params;

	const workflow = workflows[0];

	const result = await tryCatchAsync(async (_ok, err) => {
		if (!workflow) err('This conversation has no workflow');

		const now = new Date();
		const startOfToday = today(PLATFORM_TIME_ZONE).toDate(PLATFORM_TIME_ZONE);

		const [stats, userActivity, userProgress, startsByHour] = await Promise.all([
			api.GetConversationWorkflowStats({
				params: { conversation_id: conversation_id, workflow_id: workflow.id }
			}),
			api.ListUserActivityForWorkflow({
				params: { conversation_id: conversation_id, workflow_id: workflow.id },
				queries: { activity_changed_after: startOfToday.toISOString() }
			}),
			api.ListUserProgress({
				params: { conversation_id: conversation_id, workflow_id: workflow.id }
			}),
			api.CountConversationStepStartsByHour({
				params: { conversation_id: conversation_id, workflow_id: workflow.id },
				queries: { since: conversation.launchDate }
			})
		]);

		return {
			...buildLivePulse(
				workflowSteps,
				stats,
				userActivity.records,
				userProgress.records,
				now,
				startOfToday
			),
			startsByHour
		};
	});

	return { result };
};
