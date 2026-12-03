import { transformStepStats, findWorstStep } from './monitorUtils';
import type { WorkflowStats } from '@crownshy/api-client/api';
import type { PartialStep, StepProgress } from './monitorUtils';

export type Overview = {
	workflowStats: WorkflowStats;
	steps: StepProgress[];
	worstStep: StepProgress | undefined;
	medianTimeLabel: string;
};

export function buildOverview(
	workflowSteps: PartialStep[],
	workflowStats: WorkflowStats
): Overview {
	const steps = transformStepStats(workflowSteps, workflowStats);
	const medianActiveSecs = workflowStats.stepStats.reduce(
		(acc, step) => acc + (step.medianActiveSeconds ?? 0),
		0
	);
	const medianTimeLabel =
		medianActiveSecs < 60
			? `${medianActiveSecs} sec`
			: `${Math.round(medianActiveSecs / 60)} min`;

	return {
		workflowStats,
		steps,
		worstStep: findWorstStep(steps),
		medianTimeLabel
	};
}
