import type { WorkflowStats, WorkflowStepStats } from '@crownshy/api-client/api';
import type { PartialStep, StepProgress } from './monitorUtils';

export const step = (id: string, name = `Step ${id}`, stepOrder = 0): PartialStep => ({
	id,
	name,
	stepOrder
});

export const stepStat = (
	id: string,
	overrides: Partial<WorkflowStepStats> = {}
): WorkflowStepStats => ({
	id,
	completed: 0,
	inProgress: 0,
	medianActiveSeconds: 0,
	...overrides
});

export const stats = (
	stepStats: WorkflowStepStats[],
	overrides: Partial<WorkflowStats> = {}
): WorkflowStats => ({
	activeUsers: 0,
	finishedUsers: 0,
	recruitedUsers: 0,
	signupStats: [],
	stepStats,
	totalActiveSeconds: 0,
	totalUsers: 100,
	...overrides
});

export const progress = (
	id: string,
	reached: number,
	completed: number,
	name = `Step ${id}`
): StepProgress => ({ id, name, reached, completed, medianActiveSeconds: 0 });
