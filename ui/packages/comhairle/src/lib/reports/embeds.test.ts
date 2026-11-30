import { describe, it, expect } from 'vitest';
import {
	embeddedSectionBlockLabel,
	embeddedSectionBlocksForStep,
	embeddableStepsBefore,
	hasSectionBlocks,
	publicResultsByStep,
	sectionBlocksInDocument,
	sectionBlocksForTool,
	toolTypeForSectionBlock
} from './embeds';
import { POLIS_EMBEDDABLE_COMPONENTS } from './polis/embeddableComponents';

describe('sectionBlocksForTool', () => {
	it('lists the Polis section blocks', () => {
		expect(sectionBlocksForTool('polis')).toBe(POLIS_EMBEDDABLE_COMPONENTS);
	});

	it('is empty for a tool with no section blocks or no tool at all', () => {
		expect(sectionBlocksForTool('learn')).toEqual([]);
		expect(sectionBlocksForTool(null)).toEqual([]);
		expect(sectionBlocksForTool(undefined)).toEqual([]);
	});
});

describe('hasSectionBlocks', () => {
	it('is true only for tools with section blocks', () => {
		expect(hasSectionBlocks('polis')).toBe(true);
		expect(hasSectionBlocks('heyform')).toBe(true);
		expect(hasSectionBlocks('prioritization')).toBe(true);
		expect(hasSectionBlocks('thinkingspace')).toBe(true);
		expect(hasSectionBlocks('learn')).toBe(false);
		expect(hasSectionBlocks(null)).toBe(false);
	});
});

describe('toolTypeForSectionBlock', () => {
	it('finds the tool that owns a stored section block type', () => {
		expect(toolTypeForSectionBlock('polis-key-stats')).toBe('polis');
		expect(toolTypeForSectionBlock('polis-themes')).toBe('polis');
		expect(toolTypeForSectionBlock('prioritization-proposal')).toBe('prioritization');
		expect(toolTypeForSectionBlock('thinkingspace-questions')).toBe('thinkingspace');
	});

	it('is null for a type no tool owns', () => {
		expect(toolTypeForSectionBlock('not-a-section-block')).toBeNull();
	});
});

describe('embeddedSectionBlocksForStep', () => {
	const STEP_ID = 'step-1';
	const OTHER_STEP_ID = 'step-2';

	it("lists only this step's embedded section blocks, in registry order", () => {
		const embedded = [
			{ workflowStepId: STEP_ID, sectionBlock: 'polis-opinion-groups' },
			{ workflowStepId: OTHER_STEP_ID, sectionBlock: 'polis-area-consensus' },
			{ workflowStepId: STEP_ID, sectionBlock: 'polis-key-stats' }
		];

		expect(
			embeddedSectionBlocksForStep(embedded, STEP_ID, 'polis').map((block) => block.label)
		).toEqual(['Key stats', 'Opinion groups']);
	});

	it('counts the distinct items of a per-item block', () => {
		const embedded = [
			{ workflowStepId: STEP_ID, sectionBlock: 'heyform-question', item: 'q1' },
			{ workflowStepId: STEP_ID, sectionBlock: 'heyform-question', item: 'q2' },
			{ workflowStepId: STEP_ID, sectionBlock: 'heyform-question', item: 'q1' },
			{ workflowStepId: STEP_ID, sectionBlock: 'heyform-question' }
		];

		const [questions] = embeddedSectionBlocksForStep(embedded, STEP_ID, 'heyform');
		expect(questions.itemCount).toBe(2);
		expect(embeddedSectionBlockLabel(questions)).toBe('2 questions');
	});

	it("ignores embedded types the step's tool does not own", () => {
		const embedded = [{ workflowStepId: STEP_ID, sectionBlock: 'not-a-section-block' }];

		expect(embeddedSectionBlocksForStep(embedded, STEP_ID, 'polis')).toEqual([]);
	});
});

function embedNode(stepId: string, sectionBlock: string, item?: string) {
	return {
		type: 'reportComponentEmbed',
		attrs: { toolStepId: stepId, componentType: sectionBlock, config: item ? { item } : {} }
	};
}

describe('sectionBlocksInDocument', () => {
	it('finds embeds at any depth', () => {
		const document = JSON.stringify({
			type: 'doc',
			content: [
				{ type: 'paragraph', content: [{ type: 'text', text: 'Intro' }] },
				embedNode('step-1', 'polis-key-stats'),
				{ type: 'blockquote', content: [embedNode('step-1', 'polis-opinion-groups')] },
				embedNode('step-2', 'heyform-question', 'q1')
			]
		});

		expect(sectionBlocksInDocument(document)).toEqual([
			{ workflowStepId: 'step-1', sectionBlock: 'polis-key-stats' },
			{ workflowStepId: 'step-1', sectionBlock: 'polis-opinion-groups' },
			{ workflowStepId: 'step-2', sectionBlock: 'heyform-question', item: 'q1' }
		]);
	});

	it('finds nothing in text that is not TipTap JSON', () => {
		expect(sectionBlocksInDocument('A plain summary')).toEqual([]);
		expect(sectionBlocksInDocument('')).toEqual([]);
	});
});

describe('publicResultsByStep', () => {
	const STEPS = [
		{ id: 'step-1', name: 'Housing priorities', toolType: 'polis' },
		{ id: 'step-2', name: 'Transport', toolType: 'polis' }
	];

	it('groups embeds from every document by step, leaving out steps with none', () => {
		const summary = JSON.stringify({
			type: 'doc',
			content: [embedNode('step-1', 'polis-key-stats')]
		});
		const body = JSON.stringify({
			type: 'doc',
			content: [
				embedNode('step-1', 'polis-opinion-groups'),
				embedNode('step-1', 'polis-key-stats')
			]
		});

		expect(publicResultsByStep([summary, body], STEPS)).toEqual([
			{
				stepId: 'step-1',
				stepName: 'Housing priorities',
				sectionBlocks: sectionBlocksForTool('polis')
					.filter((block) =>
						['polis-key-stats', 'polis-opinion-groups'].includes(block.type)
					)
					.map((block) => ({ ...block, itemCount: 1 }))
			}
		]);
	});
});

describe('embeddableStepsBefore', () => {
	const step = (id: string, type: string, live = true) => ({
		id,
		name: `Step ${id}`,
		toolConfig: live ? { type } : null,
		previewToolConfig: { type }
	});

	it('offers report-capable steps before the Learn step only', () => {
		const steps = [
			step('a', 'polis'),
			step('b', 'learn'),
			step('c', 'heyform'),
			step('d', 'polis')
		];
		expect(embeddableStepsBefore(steps, 'c')).toEqual([
			{ id: 'a', name: 'Step a', toolType: 'polis' }
		]);
	});

	it('reads the draft tool before launch', () => {
		const steps = [step('a', 'prioritization', false), step('b', 'learn', false)];
		expect(embeddableStepsBefore(steps, 'b')).toEqual([
			{ id: 'a', name: 'Step a', toolType: 'prioritization' }
		]);
	});

	it('offers nothing when the step is not in the list', () => {
		expect(embeddableStepsBefore([step('a', 'polis')], 'missing')).toEqual([]);
	});
});
