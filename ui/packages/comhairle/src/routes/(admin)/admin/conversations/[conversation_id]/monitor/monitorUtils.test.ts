import { describe, it, expect } from 'vitest';
import { transformStepStats, findWorstStep } from './monitorUtils';
import { step, stepStat, stats, progress } from './monitorTestData';

describe('transformStepStats', () => {
	it('counts people still on a step as having reached it', () => {
		const steps = transformStepStats(
			[step('a', 'Learn')],
			stats([stepStat('a', { completed: 8, inProgress: 2, medianActiveSeconds: 300 })])
		);

		expect(steps).toEqual([
			{ id: 'a', name: 'Learn', reached: 10, completed: 8, medianActiveSeconds: 300 }
		]);
	});

	it('keeps the workflow step order, not the stats order', () => {
		const steps = transformStepStats(
			[step('a'), step('b')],
			stats([stepStat('b', { completed: 1 }), stepStat('a', { completed: 2 })])
		);

		expect(steps.map((s) => [s.id, s.completed])).toEqual([
			['a', 2],
			['b', 1]
		]);
	});

	it('shows a step with no stats as zero rather than dropping it', () => {
		const steps = transformStepStats([step('a')], stats([]));

		expect(steps[0]).toMatchObject({ reached: 0, completed: 0, medianActiveSeconds: 0 });
	});

	it('ignores stats for steps that are not in the workflow', () => {
		const steps = transformStepStats(
			[step('a')],
			stats([stepStat('a'), stepStat('gone', { completed: 5 })])
		);

		expect(steps.map((s) => s.id)).toEqual(['a']);
	});

	it('treats a missing or null median time as zero', () => {
		const steps = transformStepStats(
			[step('a'), step('b')],
			stats([
				stepStat('a', { medianActiveSeconds: null }),
				stepStat('b', { medianActiveSeconds: undefined })
			])
		);

		expect(steps.map((s) => s.medianActiveSeconds)).toEqual([0, 0]);
	});

	it('returns nothing for a workflow with no steps', () => {
		expect(transformStepStats([], stats([stepStat('a')]))).toEqual([]);
	});
});

describe('findWorstStep', () => {
	it('picks the step with the most people who started but did not finish', () => {
		const worst = findWorstStep([
			progress('a', 10, 9),
			progress('b', 11, 5),
			progress('c', 5, 2)
		]);

		expect(worst?.id).toBe('b');
	});

	it('picks the earlier step when two have the same drop-off', () => {
		const worst = findWorstStep([progress('a', 3, 0), progress('b', 3, 0)]);

		expect(worst?.id).toBe('a');
	});

	it('still picks a step when nobody has dropped off', () => {
		const worst = findWorstStep([progress('a', 4, 4), progress('b', 2, 2)]);

		expect(worst?.id).toBe('a');
	});

	it('is undefined when there are no steps', () => {
		expect(findWorstStep([])).toBeUndefined();
	});
});
