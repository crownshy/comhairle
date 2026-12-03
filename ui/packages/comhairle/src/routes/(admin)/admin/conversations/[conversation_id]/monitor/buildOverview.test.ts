import { describe, it, expect } from 'vitest';
import { buildOverview } from './buildOverview';
import { step, stepStat, stats } from './monitorTestData';

const timeLabelFor = (...medianSeconds: (number | null)[]) =>
	buildOverview(
		[],
		stats(medianSeconds.map((seconds, i) => stepStat(`${i}`, { medianActiveSeconds: seconds })))
	).medianTimeLabel;

describe('buildOverview', () => {
	it('passes the workflow stats through unchanged', () => {
		const workflowStats = stats([], { finishedUsers: 7, totalUsers: 20 });

		expect(buildOverview([], workflowStats).workflowStats).toBe(workflowStats);
	});

	it('builds the steps and picks the worst one', () => {
		const overview = buildOverview(
			[step('a', 'Learn'), step('b', 'Survey')],
			stats([
				stepStat('a', { completed: 9, inProgress: 1 }),
				stepStat('b', { completed: 5, inProgress: 6 })
			])
		);

		expect(overview.steps.map((s) => s.id)).toEqual(['a', 'b']);
		expect(overview.worstStep?.name).toBe('Survey');
	});

	it('has no worst step when the workflow has no steps', () => {
		expect(buildOverview([], stats([])).worstStep).toBeUndefined();
	});

	describe('medianTimeLabel', () => {
		it('adds up the median time of every step', () => {
			expect(timeLabelFor(20, 25)).toBe('45 sec');
		});

		it('shows seconds under a minute', () => {
			expect(timeLabelFor(59)).toBe('59 sec');
		});

		it('switches to whole minutes at a minute', () => {
			expect(timeLabelFor(60)).toBe('1 min');
		});

		it('rounds to the nearest minute', () => {
			expect(timeLabelFor(89)).toBe('1 min');
			expect(timeLabelFor(90)).toBe('2 min');
		});

		it('counts a step with no median time as zero', () => {
			expect(timeLabelFor(30, null)).toBe('30 sec');
		});

		it('is zero seconds when there are no step stats', () => {
			expect(timeLabelFor()).toBe('0 sec');
		});
	});
});
