/**
 * Adapts comhairle's categorization webhook payload (`result.tree`, see
 * `fixtures/tttc-report.json`) into the Topic/Subtopic/Claim/Quote shapes
 * `ThemeSection.svelte` renders, and formats transcript/report JSON as
 * markdown for download.
 *
 * This is NOT the T3C shape (`{ data: [version, { topics, sources }] }`)
 * civic-os's equivalent assumes. Comhairle's claims are flat
 * (`{ claim, quote, commentId }`, one quote per claim) rather than nested
 * under `claim.quotes[]`, and topics live under `result.tree` rather than
 * `data[1].topics`.
 */

export interface ReportDataEntry {
	id?: string;
	comment?: string;
	interview?: string;
}

export interface ReportClaim {
	claim?: string;
	quote?: string;
	claimId?: string;
	commentId?: string;
	topicName?: string;
	subtopicName?: string;
	duplicated?: boolean;
}

export interface ReportSubtopicNode {
	subtopicName?: string;
	subtopicShortDescription?: string;
	claimsCount?: number;
	claims?: ReportClaim[];
}

export interface ReportTopicNode {
	topicName?: string;
	topicSummary?: string;
	topicShortDescription?: string;
	claimsCount?: number;
	subtopics?: ReportSubtopicNode[];
}

export interface ReportResult {
	title?: string;
	description?: string;
	question?: string;
	date?: string;
	data?: ReportDataEntry[];
	tree?: ReportTopicNode[];
}

/**
 * Unwraps the stored report payload down to the `result` object.
 *
 * Handles the webhook envelope (`{ event, jobId, status, result, analytics }`)
 * and the fact that comhairle currently persists that envelope
 * double-JSON-encoded (`audio_recordings.rs`'s `submit_report` serializes an
 * already-stringified request body), so a fetch of `report.json` returns a
 * JSON string of JSON, not an object.
 */
export function normalizeReport(raw: unknown): ReportResult {
	let value: unknown = raw;

	if (typeof value === 'string') {
		try {
			value = JSON.parse(value);
		} catch {
			return {};
		}
	}

	if (value && typeof value === 'object' && 'result' in value) {
		value = (value as { result: unknown }).result;
	}

	return (value as ReportResult) ?? {};
}

export interface Quote {
	text: string;
	reference?: { sourceId?: string };
}
export interface Claim {
	title: string;
	quotes?: Quote[];
}
export interface Subtopic {
	id: string;
	title: string;
	description?: string;
	claims?: Claim[];
}
export interface Topic {
	id: string;
	title: string;
}

/** Topic chips: one per entry in `result.tree`, keyed by topic name. */
export function topicsFromTree(tree: ReportTopicNode[] = []): Topic[] {
	return tree.map((topic) => ({
		id: topic.topicName ?? '',
		title: topic.topicName ?? 'Untitled topic'
	}));
}

/**
 * Every subtopic across every topic, flattened for the theme-section list.
 * Each flat `ReportClaim` becomes its own `Claim` carrying exactly one
 * `Quote`, since comhairle's claims are already one-claim-one-quote.
 */
export function subtopicsFromTree(tree: ReportTopicNode[] = []): Subtopic[] {
	return tree.flatMap((topic) =>
		(topic.subtopics ?? []).map((subtopic) => ({
			id: `${topic.topicName ?? ''}::${subtopic.subtopicName ?? ''}`,
			title: subtopic.subtopicName ?? 'Untitled subtopic',
			description: subtopic.subtopicShortDescription,
			claims: (subtopic.claims ?? []).map((claim) => ({
				title: claim.claim ?? '',
				quotes: claim.quote
					? [{ text: claim.quote, reference: { sourceId: claim.commentId } }]
					: []
			}))
		}))
	);
}

/**
 * Clears a quote's `sourceId` if it doesn't resolve to a transcript
 * timestamp, so `ThemeSection` renders it as a plain quote instead of a
 * "VIEW IN CONTEXT" link that does nothing.
 *
 * Reports generated before `commentId` became the source event's index
 * (see process_video_call_transcriptions.rs) carry a random UUID instead,
 * which will never appear in `sourceIdToTime` — this is what keeps old
 * recordings' reports from showing a dead seek affordance.
 */
export function resolveSeekableQuotes(
	subtopics: Subtopic[],
	sourceIdToTime: Map<string, number>
): Subtopic[] {
	return subtopics.map((subtopic) => ({
		...subtopic,
		claims: subtopic.claims?.map((claim) => ({
			...claim,
			quotes: claim.quotes?.map((quote) => ({
				...quote,
				reference:
					quote.reference?.sourceId && sourceIdToTime.has(quote.reference.sourceId)
						? quote.reference
						: undefined
			}))
		}))
	}));
}

export interface TranscriptEvent {
	text?: string;
	start_time?: number;
	speaker_id?: string;
}

export interface TranscriptData {
	events?: TranscriptEvent[];
}

/** Convert seconds to MM:SS format. */
function formatTimestamp(seconds: number): string {
	const total = Math.floor(seconds);
	const minutes = Math.floor(total / 60);
	const secs = total % 60;
	return `${String(minutes).padStart(2, '0')}:${String(secs).padStart(2, '0')}`;
}

/**
 * Format the transcript as markdown, grouping consecutive events by the same
 * speaker into a single paragraph with a leading timestamp.
 */
export function formatTranscriptMarkdown(transcript: TranscriptData): string {
	let md = '# Full Transcript\n\n';

	const events = transcript.events ?? [];
	let currentSpeaker: string | null = null;
	let speakerText: string[] = [];

	const flush = () => {
		if (currentSpeaker !== null && speakerText.length > 0) {
			md += `\n**${currentSpeaker}**: ${speakerText.join(' ')}\n`;
		}
	};

	for (const event of events) {
		const speaker = event.speaker_id ?? 'unknown';
		const text = (event.text ?? '').trim();
		const startTime = event.start_time ?? 0;

		if (speaker !== currentSpeaker) {
			flush();
			currentSpeaker = speaker;
			speakerText = [`[${formatTimestamp(startTime)}] ${text}`];
		} else {
			speakerText.push(text);
		}
	}

	flush();

	return md;
}

/** Format a single claim with its quote and speaker attribution. */
function formatClaim(claim: ReportClaim, commentById: Map<string, ReportDataEntry>): string {
	let md = `- **${claim.claim ?? 'Untitled claim'}**\n\n`;

	if (claim.quote) {
		const speaker = claim.commentId
			? (commentById.get(claim.commentId)?.interview ?? 'unknown')
			: 'unknown';
		md += `  > "${claim.quote}"\n`;
		md += `  > - *${speaker}*\n\n`;
	}

	return md;
}

/** Format a subtopic with its claims. */
function formatSubtopic(
	subtopic: ReportSubtopicNode,
	commentById: Map<string, ReportDataEntry>
): string {
	let md = '';

	const title = subtopic.subtopicName ?? 'Untitled subtopic';
	const description = subtopic.subtopicShortDescription ?? '';

	md += `### ${title}\n\n`;
	if (description && description !== title) {
		md += `${description}\n\n`;
	}

	for (const claim of subtopic.claims ?? []) {
		md += formatClaim(claim, commentById);
	}

	return md;
}

/** Format a topic with its subtopics. */
function formatTopic(topic: ReportTopicNode, commentById: Map<string, ReportDataEntry>): string {
	let md = '';

	const title = topic.topicName ?? 'Untitled topic';
	const description = topic.topicShortDescription ?? '';
	const summary = topic.topicSummary ?? '';

	md += `## ${title}\n\n`;

	if (description && description !== title) {
		md += `*${description}*\n\n`;
	}

	if (summary) {
		md += `**Summary**: ${summary}\n\n`;
	}

	for (const subtopic of topic.subtopics ?? []) {
		md += formatSubtopic(subtopic, commentById);
	}

	md += '---\n\n';
	return md;
}

/** Format the report (topics/subtopics/claims tree) as markdown. */
export function formatReportMarkdown(raw: unknown): string {
	const result = normalizeReport(raw);

	let md = '';

	const title = result.title ?? 'Event Report';
	const description = result.description ?? '';

	md += `# ${title}\n\n`;

	if (description) {
		md += `${description}\n\n`;
	}

	md += '---\n\n';

	const commentById = new Map((result.data ?? []).map((entry) => [entry.id ?? '', entry]));

	const tree = result.tree ?? [];
	if (tree.length > 0) {
		md += '# Analysis Topics\n\n';
		for (const topic of tree) {
			md += formatTopic(topic, commentById);
		}
	}

	return md;
}

/** Trigger a browser download for the given markdown text. */
export function downloadMarkdown(filename: string, markdown: string): void {
	const blob = new Blob([markdown], { type: 'text/markdown;charset=utf-8' });
	const url = URL.createObjectURL(blob);
	const a = document.createElement('a');
	a.href = url;
	a.download = filename.endsWith('.md') ? filename : `${filename}.md`;
	document.body.appendChild(a);
	a.click();
	a.remove();
	URL.revokeObjectURL(url);
}
