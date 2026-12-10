import type { UserActivityDto, UserProgressDto, WorkflowStats } from '@crownshy/api-client/api';
import type { PartialStep, StepProgress } from '../monitorUtils';
import { transformStepStats, findWorstStep } from '../monitorUtils';
import { Minute, Second } from '$lib/utils/units';

type VisitStatus = 'done' | 'in_progress' | 'left' | 'not_reached';

export type TodayOverviewStats = {
	activeNow: number;
	joined: number;
	completed: number;
};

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
	overview: TodayOverviewStats;
};

export const LEFT_AFTER_MINUTES = 20;

function isLive(activity: UserActivityDto): boolean {
	return activity.isActive && activity.endedAt == null;
}

function minutesSince(timestamp: string, now: Date): number {
	return (now.getTime() - new Date(timestamp).getTime()) / Minute;
}

export function clipUserId(userId: string) {
	return userId.substring(0, 8);
}

function activeSecondsSoFar(activity: UserActivityDto, now: Date): number {
	if (!isLive(activity)) return activity.activeSeconds;
	const currentStretch = (now.getTime() - Date.parse(activity.activityChangedAt)) / Second;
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
	const userIdsToday = Array.from(new Set(activity.map((a) => a.userId)));

	return userIdsToday.map((userId) => ({
		userId,
		stepVisits: workflowSteps.map((step) => {
			const stepActivity = activity.find(
				(a) => a.userId === userId && a.workflowStepId === step.id
			);
			const stepProgress = progress.find(
				(a) => a.userId === userId && a.workflowStepId === step.id
			);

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

function earliestCreatedAtByUser(progress: UserProgressDto[]): Map<string, number> {
	const earliest = new Map<string, number>();
	for (const row of progress) {
		const createdAtTimestamp = Date.parse(row.createdAt);
		const current = earliest.get(row.userId);

		if (current === undefined || createdAtTimestamp < current)
			earliest.set(row.userId, createdAtTimestamp);
	}

	return earliest;
}

export function buildOverview(
	journeys: ParticipantJourney[],
	progress: UserProgressDto[],
	startOfToday: Date
): TodayOverviewStats {
	const activeCount = journeys.filter((journey) =>
		journey.stepVisits.some((visit) => visit.live)
	).length;
	const completedCount = journeys.filter(
		(journey) =>
			journey.stepVisits.length > 0 &&
			journey.stepVisits.every((visit) => visit.status === 'done')
	).length;
	const joinedCount = [...earliestCreatedAtByUser(progress).values()].filter(
		(createdAt) => createdAt >= startOfToday.getTime()
	).length;

	return {
		activeNow: activeCount,
		completed: completedCount,
		joined: joinedCount
	};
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
	const overview = buildOverview(journeys, userProgress, startOfToday);

	return {
		steps,
		worstStep: findWorstStep(steps),
		participantJourneys: journeys,
		overview
	};
}
