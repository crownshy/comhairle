import { describe, it, expect } from 'vitest';
import { buildJourneyFunnel } from './journeyFunnel';
import { step, stepStat, stats } from '../monitorTestData';

describe('buildJourneyFunnel', () => {
	it('builds the funnel steps from the workflow steps and their stats', () => {
		const funnel = buildJourneyFunnel(
			[step('a', 'Learn'), step('b', 'Survey')],
			stats([stepStat('a', { completed: 8, inProgress: 2 }), stepStat('b', { completed: 5 })])
		);

		expect(funnel.steps.map((s) => [s.name, s.reached, s.completed])).toEqual([
			['Learn', 10, 8],
			['Survey', 5, 5]
		]);
	});

	it('takes joined from the total users', () => {
		expect(buildJourneyFunnel([], stats([], { totalUsers: 42 })).joined).toBe(42);
	});

	it('names the step with the biggest drop-off as the worst step', () => {
		const funnel = buildJourneyFunnel(
			[step('a', 'Learn'), step('b', 'Survey')],
			stats([
				stepStat('a', { completed: 9, inProgress: 1 }),
				stepStat('b', { completed: 5, inProgress: 6 })
			])
		);

		expect(funnel.worstStepName).toBe('Survey');
	});

	it('has no worst step when the workflow has no steps', () => {
		const funnel = buildJourneyFunnel([], stats([]));

		expect(funnel.steps).toEqual([]);
		expect(funnel.worstStepName).toBeUndefined();
	});
});
