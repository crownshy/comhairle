import type { WorkflowStats, WorkflowStepsListResponse } from '@crownshy/api-client/api';

export type StepProgress = {
	id: string;
	name: string;
	reached: number;
	completed: number;
	/** New: median seconds spent on the step by people who finished it. */
	medianActiveSeconds: number;
	// NOTE: will include this when required
	/** New: started the step but no activity for 3+ days. */
	// inactiveThreeDays: number;
};

export type PartialStep = Pick<WorkflowStepsListResponse[number], 'id' | 'name'>;

export function transformStepStats(
	workflowSteps: PartialStep[],
	stats: WorkflowStats
): StepProgress[] {
	return workflowSteps.map((step) => {
		const stat = stats.stepStats.find((stat) => stat.id === step.id);
		const completed = stat?.completed ?? 0;
		return {
			id: step.id,
			name: step.name,
			reached: completed + (stat?.inProgress ?? 0),
			completed,
			medianActiveSeconds: stat?.medianActiveSeconds ?? 0
		};
	});
}

export function findWorstStep(steps: StepProgress[]) {
	return steps.reduce<StepProgress | undefined>(
		(worst, step) =>
			!worst || step.reached - step.completed > worst.reached - worst.completed
				? step
				: worst,
		undefined
	);
}
