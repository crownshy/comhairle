<script lang="ts">
	import type { PrioritizationPublicQuestion } from '@crownshy/api-client/api';
	import ContentRenderer from '$lib/components/RichTextEditor/ContentRenderer/ContentRenderer.svelte';
	import MetricOverviewCard from '$lib/reports/MetricOverviewCard.svelte';
	import { m } from '$lib/paraglide/messages';
	import PrioritizationQuestionChart, {
		type QuestionChart
	} from './PrioritizationQuestionChart.svelte';
	import PrioritizationRankingTable from './PrioritizationRankingTable.svelte';
	import PrioritizationThemes from './PrioritizationThemes.svelte';
	import { bucketAnswers, rankingDomain, type PrioritizationEmbedData } from './embedData';

	/**
	 * Renders one embeddable Prioritization section block from its public report data, with
	 * the same charts the step's Insights page uses.
	 */
	let { data }: { data: PrioritizationEmbedData } = $props();

	function questionChart(question: PrioritizationPublicQuestion): QuestionChart {
		if (question.scale) {
			return {
				kind: 'continuous',
				label: question.question,
				values: bucketAnswers(question.scale),
				min: question.scale.min,
				max: question.scale.max,
				minLabel: question.scale.minLabel,
				maxLabel: question.scale.maxLabel
			};
		}
		return { kind: 'likert', choices: question.choices };
	}
</script>

{#snippet questionResults(question: PrioritizationPublicQuestion)}
	<div class="flex flex-col gap-2">
		<div>
			<h4 class="text-base font-bold">{question.question}</h4>
			<p class="text-muted-foreground text-sm">
				{question.answered === 1
					? m.report_response_count_one({ count: question.answered })
					: m.report_response_count({ count: question.answered })}
			</p>
		</div>
		{#if question.tooFewAnswers}
			<p class="text-muted-foreground text-base">
				{m.report_prioritization_too_few_answers()}
			</p>
		{:else}
			<PrioritizationQuestionChart chart={questionChart(question)} />
		{/if}
	</div>
{/snippet}

{#if data.componentType === 'prioritization-key-stats'}
	<div class="flex flex-wrap gap-4">
		<MetricOverviewCard
			superText={m.report_participants()}
			metric={data.stats.participants}
			subText={m.report_metric_unique_reviewers()}
		/>
		<MetricOverviewCard
			superText={m.report_metric_proposals()}
			metric={data.stats.proposals}
			subText={m.report_metric_reviewed()}
		/>
		<MetricOverviewCard
			superText={m.report_metric_reviews()}
			metric={data.stats.reviews}
			subText={m.report_metric_handed_in()}
		/>
	</div>
{:else if data.componentType === 'prioritization-ranking'}
	{@const ranking = data.ranking}
	{#if ranking.alignmentQuestion}
		<div class="bg-card overflow-hidden rounded-xl border">
			<PrioritizationRankingTable
				rows={ranking.proposals.map((proposal, index) => ({
					key: String(index),
					title: proposal.title,
					alignment: proposal.alignment ?? null
				}))}
				domain={rankingDomain(ranking.alignmentQuestion, ranking.proposals)}
				scoreHeading={ranking.alignmentQuestion.text}
			/>
		</div>
	{:else}
		<p
			class="border-border bg-card text-muted-foreground rounded-xl border border-dashed p-8 text-center text-base"
		>
			{m.report_prioritization_no_alignment_question()}
		</p>
	{/if}
{:else if data.componentType === 'prioritization-proposal'}
	{@const proposal = data.proposal}
	<div class="bg-card flex flex-col gap-6 rounded-xl border p-4">
		<div>
			<h3 class="text-lg font-bold">{proposal.title}</h3>
			<p class="text-muted-foreground text-sm">
				{proposal.reviews === 1
					? m.report_prioritization_review_count_one({ count: proposal.reviews })
					: m.report_prioritization_review_count({ count: proposal.reviews })}
			</p>
		</div>
		{#each proposal.questions as question (question.question)}
			{@render questionResults(question)}
		{/each}
		{#each proposal.sections as section, index (index)}
			{#if section.questions.length > 0}
				<section class="flex flex-col gap-4 rounded-xl border p-4">
					<ContentRenderer content={section.body} />
					{#each section.questions as question (question.question)}
						{@render questionResults(question)}
					{/each}
				</section>
			{/if}
		{/each}
		{#if proposal.questions.length === 0 && proposal.sections.every((s) => s.questions.length === 0)}
			<p class="text-muted-foreground text-base">
				{m.report_prioritization_no_rated_questions()}
			</p>
		{/if}
	</div>
{:else if data.componentType === 'prioritization-themes'}
	<PrioritizationThemes themes={data.themes} />
{/if}
