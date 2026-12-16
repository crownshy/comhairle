import { describe, expect, it } from 'vitest';
import {
	normalizeReport,
	topicsFromTree,
	subtopicsFromTree,
	topicsFromThemes,
	subtopicsFromThemes,
	topicsFromReport,
	subtopicsFromReport,
	resolveSeekableQuotes,
	formatTranscriptMarkdown,
	formatReportMarkdown,
	type ReportTopicNode,
	type ReportTheme,
	type ReportStatement
} from './report';

// Mirrors the real webhook payload comhairle persists for a completed
// categorization job (see fixtures/tttc-report.json at the repo root).
const webhookPayload = {
	event: 'job.completed',
	jobId: 'cf792fd6-22bf-4830-b87e-bd83bbaa0749',
	status: 'completed',
	result: {
		title: 'My Analysis',
		description: 'Analysis description',
		data: [
			{ id: '0', comment: 'I think dogs are amazing', interview: 'spk_0' },
			{ id: '1', comment: 'I dont think anyone should have pets', interview: 'spk_1' }
		],
		tree: [
			{
				topicName: 'Pet Ownership',
				topicSummary: 'A mix of pro- and anti-pet sentiment.',
				topicShortDescription: 'Pet Ownership',
				claimsCount: 2,
				subtopics: [
					{
						subtopicName: 'Pro-Pet Sentiments',
						subtopicShortDescription: 'Pro-Pet Sentiments',
						claimsCount: 1,
						claims: [
							{
								claim: 'Dogs are amazing companions.',
								quote: 'I think dogs are amazing',
								claimId: '2267bd48-68c6-4eaa-9c8a-e92306ffd008',
								topicName: 'Pet Ownership',
								subtopicName: 'Pro-Pet Sentiments',
								commentId: '0',
								duplicated: false
							}
						]
					},
					{
						subtopicName: 'Anti-Pet Views',
						subtopicShortDescription: 'Anti-Pet Views',
						claimsCount: 1,
						claims: [
							{
								claim: 'Owning pets is unnecessary and unethical.',
								quote: 'I dont think anyone should have pets',
								claimId: 'b50de00f-962d-4eee-8fbb-098c459f358f',
								topicName: 'Pet Ownership',
								subtopicName: 'Anti-Pet Views',
								commentId: '1',
								duplicated: false
							}
						]
					}
				]
			}
		]
	},
	analytics: { totalDurationMs: 11323 }
};

describe('normalizeReport', () => {
	it('unwraps the double-JSON-encoded webhook payload down to `result`', () => {
		// comhairle currently persists `report.json` as a JSON string of the
		// webhook body (audio_recordings.rs's submit_report serializes an
		// already-stringified request body), so a fetch + `.json()` yields a
		// string, not an object.
		const doubleEncoded = JSON.stringify(webhookPayload);
		const result = normalizeReport(doubleEncoded);
		expect(result.title).toBe('My Analysis');
		expect(result.tree).toHaveLength(1);
	});

	it('unwraps a plain (single-encoded) webhook object the same way', () => {
		const result = normalizeReport(webhookPayload);
		expect(result.title).toBe('My Analysis');
	});

	it('returns an empty object for unparseable input', () => {
		expect(normalizeReport('not json')).toEqual({});
	});
});

describe('topicsFromTree', () => {
	it('maps each tree node to a topic keyed by topic name', () => {
		const topics = topicsFromTree(normalizeReport(webhookPayload).tree);
		expect(topics).toEqual([{ id: 'Pet Ownership', title: 'Pet Ownership' }]);
	});
});

describe('subtopicsFromTree', () => {
	it('flattens every subtopic, turning each flat claim into a claim with one quote', () => {
		const subtopics = subtopicsFromTree(normalizeReport(webhookPayload).tree);
		expect(subtopics).toHaveLength(2);

		const proPet = subtopics.find((s) => s.title === 'Pro-Pet Sentiments');
		expect(proPet?.claims).toEqual([
			{
				title: 'Dogs are amazing companions.',
				quotes: [{ text: 'I think dogs are amazing', reference: { sourceId: '0' } }]
			}
		]);
	});

	it('carries the commentId through as the quote reference sourceId', () => {
		// This is what lets a click on the quote resolve back to a transcript
		// event's timestamp: `events[Number(sourceId)]`.
		const subtopics = subtopicsFromTree(normalizeReport(webhookPayload).tree);
		const antiPet = subtopics.find((s) => s.title === 'Anti-Pet Views');
		expect(antiPet?.claims?.[0]?.quotes?.[0]?.reference?.sourceId).toBe('1');
	});

	it('returns an empty list for an empty tree', () => {
		expect(subtopicsFromTree([] as ReportTopicNode[])).toEqual([]);
	});
});

describe('resolveSeekableQuotes', () => {
	it('keeps the sourceId when it resolves to a transcript timestamp', () => {
		const subtopics = subtopicsFromTree(normalizeReport(webhookPayload).tree);
		const sourceIdToTime = new Map([
			['0', 0],
			['1', 5]
		]);
		const resolved = resolveSeekableQuotes(subtopics, sourceIdToTime);
		const proPet = resolved.find((s) => s.title === 'Pro-Pet Sentiments');
		expect(proPet?.claims?.[0]?.quotes?.[0]?.reference?.sourceId).toBe('0');
	});

	it('clears the sourceId for old reports whose commentId predates the index-based id fix', () => {
		// Old reports carry a random UUID commentId that will never be a key in
		// sourceIdToTime, which is built from transcript event indices.
		const subtopics = subtopicsFromTree(normalizeReport(webhookPayload).tree);
		const sourceIdToTime = new Map<string, number>(); // nothing resolves
		const resolved = resolveSeekableQuotes(subtopics, sourceIdToTime);
		const proPet = resolved.find((s) => s.title === 'Pro-Pet Sentiments');
		expect(proPet?.claims?.[0]?.quotes?.[0]?.text).toBe('I think dogs are amazing');
		expect(proPet?.claims?.[0]?.quotes?.[0]?.reference).toBeUndefined();
	});
});

// New sensemakar shape: flat themes + statements, written directly by
// `generate_sensemaking_report_inner` (no webhook envelope).
const themeShapeReport = {
	title: 'Town Hall Analysis',
	description: 'Themes extracted from the recording',
	themes: [
		{ id: 'theme-1', title: 'Transport', description: 'Getting around town' },
		{ id: 'theme-2', title: 'Housing' }
	] satisfies ReportTheme[],
	statements: [
		{
			id: 'stmt-1',
			text: 'The bus service needs to run later into the evening.',
			speaker_id: 'spk_0',
			theme_ids: ['theme-1'],
			source_utterance_indices: [3]
		},
		{
			id: 'stmt-2',
			text: 'Rent control would help long-term residents.',
			speaker_id: 'spk_1',
			theme_ids: ['theme-2'],
			source_utterance_indices: [7, 8]
		},
		{
			id: 'stmt-3',
			text: 'Something vague that did not get a theme.',
			speaker_id: 'spk_0',
			theme_ids: [],
			source_utterance_indices: [12]
		}
	] satisfies ReportStatement[]
};

describe('topicsFromThemes', () => {
	it('maps each theme to a topic chip', () => {
		expect(topicsFromThemes(themeShapeReport.themes)).toEqual([
			{ id: 'theme-1', title: 'Transport' },
			{ id: 'theme-2', title: 'Housing' }
		]);
	});
});

describe('subtopicsFromThemes', () => {
	it('groups statements under their assigned theme, one quote per statement', () => {
		const subtopics = subtopicsFromThemes(themeShapeReport.themes, themeShapeReport.statements);
		const transport = subtopics.find((s) => s.id === 'theme-1');
		expect(transport?.claims).toEqual([
			{
				title: '',
				quotes: [
					{
						text: 'The bus service needs to run later into the evening.',
						reference: { sourceId: '3' }
					}
				]
			}
		]);
	});

	it('seeks to the first source utterance when a statement cites more than one', () => {
		const subtopics = subtopicsFromThemes(themeShapeReport.themes, themeShapeReport.statements);
		const housing = subtopics.find((s) => s.id === 'theme-2');
		expect(housing?.claims?.[0]?.quotes?.[0]?.reference?.sourceId).toBe('7');
	});

	it('puts statements with no theme_ids into a trailing Unsorted section instead of dropping them', () => {
		const subtopics = subtopicsFromThemes(themeShapeReport.themes, themeShapeReport.statements);
		const unsorted = subtopics.find((s) => s.title === 'Unsorted');
		expect(unsorted?.claims?.[0]?.quotes?.[0]?.text).toBe(
			'Something vague that did not get a theme.'
		);
		expect(subtopics[subtopics.length - 1]).toBe(unsorted);
	});

	it('omits the Unsorted section when every statement has a theme', () => {
		const subtopics = subtopicsFromThemes(themeShapeReport.themes, [
			themeShapeReport.statements[0]
		]);
		expect(subtopics.some((s) => s.title === 'Unsorted')).toBe(false);
	});
});

describe('topicsFromReport / subtopicsFromReport shape detection', () => {
	it('dispatches to the legacy tree adapter for TTTC-shaped reports', () => {
		const result = normalizeReport(webhookPayload);
		expect(topicsFromReport(result)).toEqual(topicsFromTree(result.tree));
		expect(subtopicsFromReport(result)).toEqual(subtopicsFromTree(result.tree));
	});

	it('dispatches to the theme adapter for the new flat shape', () => {
		expect(topicsFromReport(themeShapeReport)).toEqual(
			topicsFromThemes(themeShapeReport.themes)
		);
		expect(subtopicsFromReport(themeShapeReport)).toEqual(
			subtopicsFromThemes(themeShapeReport.themes, themeShapeReport.statements)
		);
	});
});

describe('formatTranscriptMarkdown', () => {
	it('groups consecutive same-speaker events into one paragraph with a leading timestamp', () => {
		const md = formatTranscriptMarkdown({
			events: [
				{ speaker_id: 'spk_0', text: 'Hello', start_time: 0 },
				{ speaker_id: 'spk_0', text: 'there', start_time: 1.5 },
				{ speaker_id: 'spk_1', text: 'Hi', start_time: 5 }
			]
		});
		expect(md).toContain('**spk_0**: [00:00] Hello there');
		expect(md).toContain('**spk_1**: [00:05] Hi');
	});
});

describe('formatReportMarkdown', () => {
	it('renders legacy topics, subtopics, claims and speaker-attributed quotes', () => {
		const md = formatReportMarkdown(webhookPayload);
		expect(md).toContain('# My Analysis');
		expect(md).toContain('## Pet Ownership');
		expect(md).toContain('### Pro-Pet Sentiments');
		expect(md).toContain('**Dogs are amazing companions.**');
		expect(md).toContain('"I think dogs are amazing"');
		expect(md).toContain('*spk_0*');
	});

	it('renders the new flat themes/statements shape, including an Unsorted section', () => {
		const md = formatReportMarkdown(themeShapeReport);
		expect(md).toContain('# Town Hall Analysis');
		expect(md).toContain('## Transport');
		expect(md).toContain('"The bus service needs to run later into the evening."');
		expect(md).toContain('*spk_0*');
		expect(md).toContain('## Housing');
		expect(md).toContain('"Rent control would help long-term residents."');
		expect(md).toContain('## Unsorted');
		expect(md).toContain('"Something vague that did not get a theme."');
	});
});
