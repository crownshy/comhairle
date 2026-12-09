import type { UserActivityDto, UserProgressDto, WorkflowStats } from '@crownshy/api-client/api';
import type { PartialStep, StepProgress } from '../monitorUtils';
import { transformStepStats, findWorstStep } from '../monitorUtils';

type VisitStatus = 'done' | 'in_progress' | 'left' | 'not_reached';

export type JourneyStepVisit = {
	workflowStepId: string;
	stepOrder: number;
	activeSeconds: number;
	status: VisitStatus;
	live: boolean;
	startedAt?: string;
	lastActiveAt?: string;
	startedBeforeToday: boolean;
};

export type ParticipantJourney = {
	userId: string;
	stepVisits: JourneyStepVisit[];
};

export type LivePulse = {
	steps: StepProgress[];
	worstStep: StepProgress | undefined;
	participantJourneys: ParticipantJourney[];
};

export const LEFT_AFTER_MINUTES = 20;

const visitKey = (userId: string, stepId: string) => `${userId}:${stepId}`;

function indexBy<T>(rows: T[], key: (row: T) => string): Map<string, T> {
	return new Map(rows.map((row) => [key(row), row]));
}

function isLive(activity: UserActivityDto): boolean {
	return activity.isActive && activity.endedAt == null;
}

function minutesSince(timestamp: string, now: Date): number {
	return (now.getTime() - new Date(timestamp).getTime()) / 60_000;
}

export function clipUserId(userId: string) {
	return userId.substring(0, 8);
}

function activeSecondsSoFar(activity: UserActivityDto, now: Date): number {
	if (!isLive(activity)) return activity.activeSeconds;
	const currentStretch = (now.getTime() - Date.parse(activity.activityChangedAt)) / 1000;
	return activity.activeSeconds + Math.max(0, Math.round(currentStretch));
}

export function visitStatus(
	progressStatus: UserProgressDto['status'] | undefined,
	activity: UserActivityDto | undefined,
	now: Date
): VisitStatus {
	if (activity && isLive(activity)) return 'in_progress';
	if (progressStatus === 'done') return 'done';
	if (!activity) return 'not_reached';
	if (minutesSince(activity.activityChangedAt, now) < LEFT_AFTER_MINUTES) return 'in_progress';
	return 'left';
}

export function buildTodayJourneys(
	workflowSteps: PartialStep[],
	activity: UserActivityDto[],
	progress: UserProgressDto[],
	now: Date,
	startOfToday: Date
): ParticipantJourney[] {
	const activityByVisit = indexBy(activity, (row) => visitKey(row.userId, row.workflowStepId));
	const progressByVisit = indexBy(progress, (row) => visitKey(row.userId, row.workflowStepId));
	const userIdsToday = new Set(activity.map((a) => a.userId));

	return [...userIdsToday].map((userId) => ({
		userId,
		stepVisits: workflowSteps.map((step) => {
			const stepActivity = activityByVisit.get(visitKey(userId, step.id));
			const stepProgress = progressByVisit.get(visitKey(userId, step.id));
			return {
				workflowStepId: step.id,
				stepOrder: step.stepOrder,
				activeSeconds: stepActivity ? activeSecondsSoFar(stepActivity, now) : 0,
				status: visitStatus(stepProgress?.status, stepActivity, now),
				live: stepActivity ? isLive(stepActivity) : false,
				startedAt: stepActivity?.startedAt,
				lastActiveAt: stepActivity
					? (stepActivity.endedAt ?? stepActivity.activityChangedAt)
					: undefined,
				startedBeforeToday: stepActivity
					? new Date(stepActivity.startedAt) < startOfToday
					: false
			};
		})
	}));
}

export function buildLivePulse(
	workflowSteps: PartialStep[],
	stats: WorkflowStats,
	userActivity: UserActivityDto[],
	userProgress: UserProgressDto[],
	now: Date,
	startOfToday: Date
): LivePulse {
	const steps = transformStepStats(workflowSteps, stats);
	const journeys = buildTodayJourneys(
		workflowSteps,
		userActivity,
		userProgress,
		now,
		startOfToday
	);

	return {
		steps,
		worstStep: findWorstStep(steps),
		participantJourneys: journeys
	};
}
