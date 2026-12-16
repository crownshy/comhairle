import { describe, expect, it } from 'vitest';
import {
	formatConversationAnalysisMarkdown,
	type ConversationAnalysis
} from './conversationAnalysis';

const analysis: ConversationAnalysis = {
	summary: 'The group explored AI risk across jobs, environment, and privacy.',
	summary_references: [
		{ utterance_index: 0, speaker_id: 'spk_0', quote: 'We should be careful' }
	],
	tensions: [
		{
			description: 'Disagreement over the pace of AI adoption',
			speaker_ids: ['spk_0', 'spk_1'],
			references: [{ utterance_index: 2, speaker_id: 'spk_1', quote: 'Too fast, too soon' }]
		}
	],
	disagreements: [
		{
			topic: 'Regulation',
			positions: [
				{
					speaker_id: 'spk_0',
					position: 'Light-touch regulation is enough',
					references: [
						{ utterance_index: 3, speaker_id: 'spk_0', quote: 'Markets will adapt' }
					]
				},
				{
					speaker_id: 'spk_1',
					position: 'Strict regulation is needed now',
					references: [
						{ utterance_index: 4, speaker_id: 'spk_1', quote: 'We need rules first' }
					]
				}
			]
		}
	],
	pivotal_moments: [
		{
			speaker_id: 'spk_1',
			previous_view: 'Thought AI was purely a threat',
			trigger: 'Heard a counterexample about healthcare',
			new_view: 'Now sees upside alongside the risk',
			references: [
				{ utterance_index: 5, speaker_id: 'spk_1', quote: 'Okay, that changes things' }
			]
		}
	]
};

describe('formatConversationAnalysisMarkdown', () => {
	it('renders the summary with its evidence quote', () => {
		const md = formatConversationAnalysisMarkdown(analysis);
		expect(md).toContain('# Conversation Analysis');
		expect(md).toContain('The group explored AI risk');
		expect(md).toContain('"We should be careful"');
	});

	it('renders tensions, disagreements and pivotal moments with their quotes', () => {
		const md = formatConversationAnalysisMarkdown(analysis);
		expect(md).toContain('## Tensions');
		expect(md).toContain('Disagreement over the pace of AI adoption');
		expect(md).toContain('"Too fast, too soon"');

		expect(md).toContain('## Disagreements');
		expect(md).toContain('### Regulation');
		expect(md).toContain('Light-touch regulation is enough');
		expect(md).toContain('Strict regulation is needed now');

		expect(md).toContain('## Pivotal moments');
		expect(md).toContain('Thought AI was purely a threat');
		expect(md).toContain('Now sees upside alongside the risk');
	});

	it('omits empty sections', () => {
		const md = formatConversationAnalysisMarkdown({
			...analysis,
			tensions: [],
			disagreements: [],
			pivotal_moments: []
		});
		expect(md).not.toContain('## Tensions');
		expect(md).not.toContain('## Disagreements');
		expect(md).not.toContain('## Pivotal moments');
	});
});
