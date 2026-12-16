/**
 * Types and markdown formatting for sensemakar's conversation analysis
 * (`sensemakar_types::conversation_analysis`), stored at `{prefix}/analysis.json`.
 *
 * Unlike `report.json`, this file is written directly via `serde_json::to_vec`
 * on the Rust struct with no webhook envelope and no `#[serde(rename_all)]`,
 * so the JSON keys are plain snake_case and need no unwrapping.
 */

export interface TranscriptReference {
	utterance_index: number;
	speaker_id: string;
	quote: string;
}

export interface TensionPoint {
	description: string;
	speaker_ids: string[];
	references: TranscriptReference[];
}

export interface DisagreementPosition {
	speaker_id: string;
	position: string;
	references: TranscriptReference[];
}

export interface Disagreement {
	topic: string;
	positions: DisagreementPosition[];
}

export interface PivotalMoment {
	speaker_id: string;
	previous_view: string;
	trigger: string;
	new_view: string;
	references: TranscriptReference[];
}

export interface ConversationAnalysis {
	summary: string;
	summary_references: TranscriptReference[];
	tensions: TensionPoint[];
	disagreements: Disagreement[];
	pivotal_moments: PivotalMoment[];
}

function formatReferences(references: TranscriptReference[]): string {
	let md = '';
	for (const r of references) {
		md += `  > "${r.quote}"\n`;
		md += `  > - *${r.speaker_id}*\n`;
	}
	return md;
}

export function formatConversationAnalysisMarkdown(analysis: ConversationAnalysis): string {
	let md = '# Conversation Analysis\n\n';

	md += `${analysis.summary}\n\n`;
	md += formatReferences(analysis.summary_references);
	md += '\n---\n\n';

	if (analysis.tensions.length > 0) {
		md += '## Tensions\n\n';
		for (const tension of analysis.tensions) {
			md += `- **${tension.speaker_ids.join(', ')}**: ${tension.description}\n\n`;
			md += formatReferences(tension.references);
			md += '\n';
		}
	}

	if (analysis.disagreements.length > 0) {
		md += '## Disagreements\n\n';
		for (const disagreement of analysis.disagreements) {
			md += `### ${disagreement.topic}\n\n`;
			for (const position of disagreement.positions) {
				md += `- **${position.speaker_id}**: ${position.position}\n\n`;
				md += formatReferences(position.references);
				md += '\n';
			}
		}
	}

	if (analysis.pivotal_moments.length > 0) {
		md += '## Pivotal moments\n\n';
		for (const moment of analysis.pivotal_moments) {
			md += `- **${moment.speaker_id}**: ${moment.previous_view} → (${moment.trigger}) → ${moment.new_view}\n\n`;
			md += formatReferences(moment.references);
			md += '\n';
		}
	}

	return md;
}
