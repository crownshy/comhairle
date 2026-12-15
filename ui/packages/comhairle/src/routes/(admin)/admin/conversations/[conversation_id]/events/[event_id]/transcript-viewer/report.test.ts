import { describe, expect, it } from 'vitest';
import {
	normalizeReport,
	topicsFromTree,
	subtopicsFromTree,
	resolveSeekableQuotes,
	formatTranscriptMarkdown,
	formatReportMarkdown,
	type ReportTopicNode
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
	it('renders topics, subtopics, claims and speaker-attributed quotes', () => {
		const md = formatReportMarkdown(webhookPayload);
		expect(md).toContain('# My Analysis');
		expect(md).toContain('## Pet Ownership');
		expect(md).toContain('### Pro-Pet Sentiments');
		expect(md).toContain('**Dogs are amazing companions.**');
		expect(md).toContain('"I think dogs are amazing"');
		expect(md).toContain('*spk_0*');
	});
});
