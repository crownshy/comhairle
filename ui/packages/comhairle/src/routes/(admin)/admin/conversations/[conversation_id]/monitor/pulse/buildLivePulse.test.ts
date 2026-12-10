import { describe, it, expect } from 'vitest';
import type { UserActivityDto, UserProgressDto } from '@crownshy/api-client/api';
import {
	LEFT_AFTER_MINUTES,
	buildOverview,
	buildLivePulse,
	buildTodayJourneys,
	visitStatus,
	type ParticipantJourney,
	type JourneyStepVisit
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
	status: UserProgressDto['status'],
	overrides: Partial<UserProgressDto> = {}
): UserProgressDto => ({
	id: `${userId}-${workflowStepId}`,
	userId,
	workflowStepId,
	status,
	permissionToShareWithOrganizers: false,
	createdAt: minutesAgo(60),
	...overrides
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
const visit = (overrides: Partial<JourneyStepVisit> = {}): JourneyStepVisit => ({
	workflowStepId: 'a',
	stepOrder: 1,
	activeSeconds: 0,
	status: 'not_reached',
	live: false,
	startedBeforeToday: false,
	...overrides
});

const journey = (userId: string, ...stepVisits: JourneyStepVisit[]): ParticipantJourney => ({
	userId,
	stepVisits
});

const liveVisit = visit({ status: 'in_progress', live: true });
const pausedVisit = visit({ status: 'in_progress', live: false });
const doneVisit = visit({ status: 'done' });
const leftVisit = visit({ status: 'left' });

const overviewFor = (journeys: ParticipantJourney[], progressRows: UserProgressDto[] = []) =>
	buildOverview(journeys, progressRows, START_OF_TODAY);

describe('buildOverview', () => {
	it('is all zeros with no journeys or progress', () => {
		expect(overviewFor([])).toEqual({ activeNow: 0, joined: 0, completed: 0 });
	});

	describe('activeNow', () => {
		it('counts each person on a step right now once', () => {
			const journeys = [
				journey('u1', liveVisit, liveVisit),
				journey('u2', doneVisit, liveVisit)
			];

			expect(overviewFor(journeys).activeNow).toBe(2);
		});

		it('keeps counting after someone who is not active', () => {
			const journeys = [
				journey('u1', liveVisit),
				journey('u2', leftVisit),
				journey('u3', liveVisit)
			];

			expect(overviewFor(journeys).activeNow).toBe(2);
		});

		it('does not count someone who has paused but not left yet', () => {
			expect(overviewFor([journey('u', doneVisit, pausedVisit)]).activeNow).toBe(0);
		});
	});

	describe('completed', () => {
		it('counts people who have done every step', () => {
			const journeys = [
				journey('u1', doneVisit, doneVisit),
				journey('u2', doneVisit, leftVisit),
				journey('u3', doneVisit, doneVisit)
			];

			expect(overviewFor(journeys).completed).toBe(2);
		});

		it('does not count someone with a step not yet reached', () => {
			expect(overviewFor([journey('u', doneVisit, visit())]).completed).toBe(0);
		});

		it('does not count a journey with no steps', () => {
			expect(overviewFor([journey('u')]).completed).toBe(0);
		});

		it.todo('only counts people who finished the last step today (needs progress updatedAt)');
	});

	describe('joined', () => {
		it('counts someone whose progress rows were all created today', () => {
			const rows = [
				progress('u', 'a', 'not_started', { createdAt: minutesAgo(30) }),
				progress('u', 'b', 'not_started', { createdAt: minutesAgo(30) })
			];

			expect(overviewFor([], rows).joined).toBe(1);
		});

		it('counts each person once however many steps they have', () => {
			const rows = ['a', 'b', 'c'].flatMap((stepId) => [
				progress('u1', stepId, 'not_started', { createdAt: minutesAgo(10) }),
				progress('u2', stepId, 'not_started', { createdAt: minutesAgo(20) })
			]);

			expect(overviewFor([], rows).joined).toBe(2);
		});

		it('goes by the earliest row, so a step added today does not make someone new', () => {
			const rows = [
				progress('u', 'new-step', 'not_started', { createdAt: minutesAgo(5) }),
				progress('u', 'a', 'done', { createdAt: '2026-12-08T09:00:00Z' })
			];

			expect(overviewFor([], rows).joined).toBe(0);
		});

		it('counts someone who registered exactly at midnight', () => {
			const rows = [
				progress('u', 'a', 'not_started', { createdAt: START_OF_TODAY.toISOString() })
			];

			expect(overviewFor([], rows).joined).toBe(1);
		});

		it('does not count someone who registered just before midnight', () => {
			const rows = [progress('u', 'a', 'not_started', { createdAt: '2026-12-08T23:59:59Z' })];

			expect(overviewFor([], rows).joined).toBe(0);
		});

		it('counts people who registered today but have not opened a step', () => {
			const rows = [progress('u', 'a', 'not_started', { createdAt: minutesAgo(15) })];

			expect(overviewFor([], rows).joined).toBe(1);
		});

		it('compares instants, not strings, when offsets differ', () => {
			const rows = [
				progress('u', 'a', 'not_started', { createdAt: '2026-12-09T00:30:00+01:00' })
			];

			expect(overviewFor([], rows).joined).toBe(0);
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

	it('includes the overview built from the same journeys and progress', () => {
		const pulse = buildLivePulse(
			STEPS,
			stats([]),
			[activity('u1', 'a')],
			[progress('u1', 'a', 'in_progress', { createdAt: minutesAgo(5) })],
			NOW,
			START_OF_TODAY
		);

		expect(pulse.overview).toEqual({ activeNow: 1, joined: 1, completed: 0 });
	});
});
