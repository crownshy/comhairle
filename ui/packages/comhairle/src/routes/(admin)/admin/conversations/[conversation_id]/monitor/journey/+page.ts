import type { PageLoad } from './$types';
import { key } from '$lib/utils/invalidationKey';
import { tryCatchAsync } from '$lib/utils/errorHandling';
import { buildJourneyFunnel } from './journeyFunnel';

export const load: PageLoad = async ({ parent, params, depends }) => {
	depends(key('admin/conversation/monitor'));

	const { workflowSteps, workflows, api } = await parent();
	const { conversation_id } = params;

	const workflow = workflows[0];

	const result = await tryCatchAsync(async (_ok, err) => {
		if (!workflow) err('This conversation has no workflow');
		const stats = await api.GetConversationWorkflowStats({
			params: { conversation_id: conversation_id, workflow_id: workflow.id }
		});
		return buildJourneyFunnel(workflowSteps, stats);
	});

	return { funnel: result };
};
