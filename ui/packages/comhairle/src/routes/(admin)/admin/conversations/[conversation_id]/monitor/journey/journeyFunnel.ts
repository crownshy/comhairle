import type { WorkflowStats } from '@crownshy/api-client/api';
import { transformStepStats, findWorstStep } from '../monitorUtils';
import type { StepProgress, PartialStep } from '../monitorUtils';

export type JourneyFunnel = {
	steps: StepProgress[];
	joined: number;
	worstStepName: string | undefined;
};

export function buildJourneyFunnel(
	workflowSteps: PartialStep[],
	stats: WorkflowStats
): JourneyFunnel {
	const steps = transformStepStats(workflowSteps, stats);

	return { steps, joined: stats.totalUsers, worstStepName: findWorstStep(steps)?.name };
}
