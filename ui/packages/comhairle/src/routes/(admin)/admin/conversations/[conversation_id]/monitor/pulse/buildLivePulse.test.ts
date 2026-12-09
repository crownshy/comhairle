import { describe, it, expect } from 'vitest';
import type { UserActivityDto, UserProgressDto } from '@crownshy/api-client/api';
import {
	LEFT_AFTER_MINUTES,
	buildLivePulse,
	buildTodayJourneys,
	clipUserId,
	visitStatus,
	type ParticipantJourney
} from './buildLivePulse';
import { step, stepStat, stats } from '../monitorTestData';
import { Minute } from '$lib/utils/units';

const NOW = new Date('2026-12-09T12:00:00Z');
const START_OF_TODAY = new Date('2026-12-09T00:00:00Z');

const minutesAgo = (minutes: number) => new Date(NOW.getTime() - minutes * Minute).toISOString();

/** Live by default: opened a minute ago and still on the step. */
const activity = (
	userId: string,
	workflowStepId: string,
	overrides: Partial<UserActivityDto> = {}
): UserActivityDto => ({
	id: `${userId}-${workflowStepId}`,
	userId,
	workflowStepId,
	startedAt: minutesAgo(1),
	activityChangedAt: minutesAgo(1),
	activeSeconds: 0,
	isActive: true,
	endedAt: null,
	endReason: null,
	sessions: 1,
	...overrides
});

const pausedFor = (minutes: number): Partial<UserActivityDto> => ({
	isActive: false,
	activityChangedAt: minutesAgo(minutes)
});

const closedFor = (minutes: number): Partial<UserActivityDto> => ({
	isActive: false,
	endedAt: minutesAgo(minutes),
	activityChangedAt: minutesAgo(minutes),
	endReason: 'navigation'
});

const progress = (
	userId: string,
	workflowStepId: string,
	status: UserProgressDto['status']
): UserProgressDto => ({
	id: `${userId}-${workflowStepId}`,
	userId,
	workflowStepId,
	status,
	permissionToShareWithOrganizers: false,
	createdAt: minutesAgo(60)
});

const STEPS = [step('a', 'Learn', 1), step('b', 'Survey', 2), step('c', 'Wrap-up', 3)];

const journeysFor = (activityRows: UserActivityDto[], progressRows: UserProgressDto[] = []) =>
	buildTodayJourneys(STEPS, activityRows, progressRows, NOW, START_OF_TODAY);

const visitsOf = (journeys: ParticipantJourney[], userId: string) =>
	journeys.find((journey) => journey.userId === userId)?.stepVisits ?? [];

describe('visitStatus', () => {
	it('is in progress while the person is on the step, whatever their progress', () => {
		for (const status of [undefined, 'not_started', 'in_progress', 'done'] as const) {
			expect(visitStatus(status, activity('u', 'a'), NOW)).toBe('in_progress');
		}
	});

	it('is done once finished and no longer on the step', () => {
		expect(visitStatus('done', activity('u', 'a', closedFor(5)), NOW)).toBe('done');
	});

	it('is done without activity, for steps finished before activity was tracked', () => {
		expect(visitStatus('done', undefined, NOW)).toBe('done');
	});

	it('is not reached without activity unless done', () => {
		for (const status of [undefined, 'not_started', 'in_progress'] as const) {
			expect(visitStatus(status, undefined, NOW)).toBe('not_reached');
		}
	});

	it('stays in progress through a short pause', () => {
		const visit = activity('u', 'a', pausedFor(LEFT_AFTER_MINUTES - 1));
		expect(visitStatus('in_progress', visit, NOW)).toBe('in_progress');
	});

	it('counts as left once quiet for the threshold', () => {
		const visit = activity('u', 'a', pausedFor(LEFT_AFTER_MINUTES));
		expect(visitStatus('in_progress', visit, NOW)).toBe('left');
	});

	it('counts a closed, unfinished step as left after the threshold', () => {
		const visit = activity('u', 'a', closedFor(LEFT_AFTER_MINUTES + 10));
		expect(visitStatus('in_progress', visit, NOW)).toBe('left');
	});

	it('treats activity that arrived before the progress write as in progress', () => {
		expect(visitStatus('not_started', activity('u', 'a', pausedFor(2)), NOW)).toBe(
			'in_progress'
		);
	});

	it('does not treat a closed row as live even if isActive is still set', () => {
		const visit = activity('u', 'a', {
			isActive: true,
			endedAt: minutesAgo(60),
			activityChangedAt: minutesAgo(60)
		});
		expect(visitStatus('in_progress', visit, NOW)).toBe('left');
	});
});

describe('buildTodayJourneys', () => {
	it('has no journeys without activity', () => {
		expect(journeysFor([], [progress('u', 'a', 'done')])).toEqual([]);
	});

	it('makes one journey per person with activity, not per registered person', () => {
		const journeys = journeysFor(
			[activity('u1', 'a'), activity('u1', 'b'), activity('u2', 'a')],
			[progress('u1', 'a', 'done'), progress('registered-only', 'a', 'not_started')]
		);

		expect(journeys.map((journey) => journey.userId).sort()).toEqual(['u1', 'u2']);
	});

	it('gives every journey one visit per step, in step order', () => {
		const visits = visitsOf(journeysFor([activity('u', 'b')]), 'u');

		expect(visits.map((visit) => visit.workflowStepId)).toEqual(['a', 'b', 'c']);
		expect(visits.map((visit) => visit.stepOrder)).toEqual([1, 2, 3]);
		expect(visits.map((visit) => visit.status)).toEqual([
			'not_reached',
			'in_progress',
			'not_reached'
		]);
	});

	it('matches activity and progress by person and step', () => {
		const journeys = journeysFor(
			[activity('u1', 'a', closedFor(5)), activity('u2', 'a', closedFor(60))],
			[progress('u1', 'a', 'done'), progress('u2', 'a', 'in_progress')]
		);

		expect(visitsOf(journeys, 'u1')[0].status).toBe('done');
		expect(visitsOf(journeys, 'u2')[0].status).toBe('left');
	});

	it('shows earlier steps as done from progress alone', () => {
		const journeys = journeysFor([activity('u', 'b')], [progress('u', 'a', 'done')]);

		expect(visitsOf(journeys, 'u')[0]).toMatchObject({
			status: 'done',
			activeSeconds: 0,
			live: false,
			startedAt: undefined
		});
	});

	describe('activeSeconds', () => {
		it('uses the stored total once the person has stopped', () => {
			const journeys = journeysFor([
				activity('u', 'a', { ...closedFor(5), activeSeconds: 42 })
			]);
			expect(visitsOf(journeys, 'u')[0].activeSeconds).toBe(42);
		});

		it('adds the current stretch while live', () => {
			const journeys = journeysFor([
				activity('u', 'a', { activeSeconds: 30, activityChangedAt: minutesAgo(1.5) })
			]);
			expect(visitsOf(journeys, 'u')[0].activeSeconds).toBe(120);
		});

		it('counts a first live stretch that has not been credited yet', () => {
			const journeys = journeysFor([
				activity('u', 'a', { activityChangedAt: minutesAgo(2) })
			]);
			expect(visitsOf(journeys, 'u')[0].activeSeconds).toBe(120);
		});

		it('never goes negative when the server clock is ahead', () => {
			const ahead = new Date(NOW.getTime() + 30_000).toISOString();
			const journeys = journeysFor([
				activity('u', 'a', { activeSeconds: 30, activityChangedAt: ahead })
			]);
			expect(visitsOf(journeys, 'u')[0].activeSeconds).toBe(30);
		});
	});

	describe('live and lastActiveAt', () => {
		it('is live and last active at the start of the stretch while on the step', () => {
			const changedAt = minutesAgo(3);
			const journeys = journeysFor([activity('u', 'a', { activityChangedAt: changedAt })]);

			expect(visitsOf(journeys, 'u')[0]).toMatchObject({
				live: true,
				lastActiveAt: changedAt
			});
		});

		it('uses when the row closed as the last activity', () => {
			const journeys = journeysFor([activity('u', 'a', closedFor(7))]);

			expect(visitsOf(journeys, 'u')[0]).toMatchObject({
				live: false,
				lastActiveAt: minutesAgo(7)
			});
		});

		it('uses when they paused while the row is still open', () => {
			const journeys = journeysFor([activity('u', 'a', pausedFor(4))]);

			expect(visitsOf(journeys, 'u')[0]).toMatchObject({
				live: false,
				lastActiveAt: minutesAgo(4)
			});
		});
	});

	describe('startedBeforeToday', () => {
		it('is true for a step first opened before midnight', () => {
			const journeys = journeysFor([
				activity('u', 'a', { startedAt: '2026-12-08T23:59:00Z' })
			]);
			expect(visitsOf(journeys, 'u')[0].startedBeforeToday).toBe(true);
		});

		it('is false for a step opened exactly at midnight', () => {
			const journeys = journeysFor([
				activity('u', 'a', { startedAt: START_OF_TODAY.toISOString() })
			]);
			expect(visitsOf(journeys, 'u')[0].startedBeforeToday).toBe(false);
		});

		it('is false for a step never opened', () => {
			const journeys = journeysFor([activity('u', 'a')]);
			expect(visitsOf(journeys, 'u')[1].startedBeforeToday).toBe(false);
		});
	});
});

describe('buildLivePulse', () => {
	it('builds the steps, the worst step and today’s journeys together', () => {
		const pulse = buildLivePulse(
			STEPS,
			stats([
				stepStat('a', { completed: 9, inProgress: 1 }),
				stepStat('b', { completed: 5, inProgress: 6 })
			]),
			[activity('u1', 'a')],
			[progress('u1', 'a', 'in_progress')],
			NOW,
			START_OF_TODAY
		);

		expect(pulse.steps.map((s) => s.id)).toEqual(['a', 'b', 'c']);
		expect(pulse.worstStep?.id).toBe('b');
		expect(pulse.participantJourneys.map((journey) => journey.userId)).toEqual(['u1']);
	});

	it('has no worst step or journeys for an empty workflow', () => {
		const pulse = buildLivePulse([], stats([]), [], [], NOW, START_OF_TODAY);

		expect(pulse.worstStep).toBeUndefined();
		expect(pulse.participantJourneys).toEqual([]);
	});
});
