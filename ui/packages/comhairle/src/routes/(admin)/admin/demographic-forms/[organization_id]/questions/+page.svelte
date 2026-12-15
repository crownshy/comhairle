<script lang="ts">
	import { apiClient } from '@crownshy/api-client/client';
	import { Button } from '$lib/components/ui/button';
	import { notifications } from '$lib/notifications.svelte.js';
	import Copy from '@lucide/svelte/icons/copy';
	import { Badge } from '$lib/components/ui/badge';
	import TagBadge, { SPECIAL_CATEGORY_ID, SPECIAL_CATEGORY_NAME } from '../../TagBadge.svelte';
	import { Input } from '$lib/components/ui/input';
	import * as Table from '$lib/components/ui/table';
	import Callout from '$lib/components/Callout.svelte';
	import { Plus } from '@lucide/svelte';
	import FilterBadges from '$lib/components/FilterBadges.svelte';
	import QueryParams from '$lib/interfaces/QueryParams.svelte';
	import type { DemographicFormsParams } from '$lib/interfaces/QueryParams.types';
	import type { Option } from '$lib/components/EasyForm';
	import BinaryTree from '$lib/data-structures/BinaryTree';
	import { typed } from '$lib/utils/types';
	import QuestionSheet from '../../QuestionSheet.svelte';
	import { createDemographicTag, persistQuestion } from '../../demographicApi';
	import {
		blankQuestion,
		duplicateQuestionDraft,
		formsUsingQuestion,
		QUESTION_KIND_LABELS,
		type DemographicQuestion
	} from '../../demographicModel';
	import type { PageProps } from './$types';
	import { invalidate } from '$app/navigation';
	import { key } from '$lib/utils/invalidationKey';
	import type { FormEdit, QuestionEdit, QuestionSaveOptions } from '../types';
	import TabContent from '$lib/components/TabContent.svelte';
	import SectionHeader from '$lib/components/SectionHeader.svelte';
	import Tabs from '../Tabs.svelte';
	import type { Tag } from '../../types';
	import { tryCatchAsync } from '$lib/utils/errorHandling';

	let { data, params }: PageProps = $props();

	let formEdit = $state<FormEdit | null>(null);
	let questionEdit = $state<QuestionEdit | null>(null);
	let search = $state('');

	const usedInFormList = $derived(
		questionEdit?.question.id
			? formsUsingQuestion(questionEdit.question.id, data.forms).map((form) => ({
					id: form.id,
					name: form.name
				}))
			: []
	);

	const options = $derived.by<Option[]>(() => {
		const binaryTree = new BinaryTree<string, Option>();
		for (const question of data.questions) {
			for (const tag of question.tags) {
				binaryTree.insert(tag.name, [tag.id, tag.name]);
			}
			if (question.specialCategory) {
				binaryTree.insert(SPECIAL_CATEGORY_ID, [
					SPECIAL_CATEGORY_ID,
					SPECIAL_CATEGORY_NAME
				]);
			}
		}
		return typed<Option[]>([['', 'All']]).concat(binaryTree.toArray());
	});

	const visible = $derived.by(() => {
		const filter = QueryParams.get<DemographicFormsParams>('filter');
		return data.questions.filter((question) => {
			if (filter) {
				if (filter === SPECIAL_CATEGORY_ID) {
					if (!question.specialCategory) {
						return false;
					}
				} else if (question.tags.find((tag) => tag.id === filter) === undefined) {
					return false;
				}
			}
			return question.text.toLowerCase().includes(search.trim().toLowerCase());
		});
	});

	function newQuestion(addsToForm: boolean) {
		questionEdit = { question: blankQuestion(), isNew: true, addsToForm, focusConsent: false };
	}

	function editQuestion(questionId: string, focusConsent = false) {
		const question = data.questions.find((q) => q.id === questionId);
		if (question?.isDefault && !data.managingDefaults) {
			notifications.send({
				message: 'Duplicate the default question in the question bank before editing it',
				priority: 'ERROR'
			});
			return;
		}
		if (question) {
			questionEdit = {
				question: $state.snapshot(question),
				isNew: false,
				addsToForm: false,
				focusConsent
			};
		}
	}

	// Opens a pre-filled new question so nothing is written until the user saves it.
	function duplicateQuestion(questionId: string) {
		const source = data.questions.find((q) => q.id === questionId);
		if (!source) return;
		questionEdit = {
			question: duplicateQuestionDraft($state.snapshot(source)),
			isNew: true,
			addsToForm: false,
			focusConsent: false
		};
	}

	async function saveQuestion(question: DemographicQuestion, options: QuestionSaveOptions) {
		if (!data.canEdit) return;
		const addsToForm = questionEdit?.addsToForm ?? false;
		const original = data.questions.find((q) => q.id === question.id);
		const unchangedText =
			original !== undefined && question.text.trim() === original.text.trim();
		const toPersist: DemographicQuestion = options.asNew
			? {
					...question,
					id: null,
					text: unchangedText ? `${question.text.trim()} (copy)` : question.text
				}
			: question;
		const result = await persistQuestion(
			apiClient,
			params.organization_id !== 'default' ? params.organization_id : null,
			toPersist,
			options.publish
		);
		if (result.err !== null) {
			notifications.send({
				message: 'Could not save the question, please try again',
				priority: 'ERROR'
			});
			return;
		}
		if (addsToForm && options.publish && formEdit) {
			formEdit.form.questions.push({
				questionId: result.ok,
				required: false,
				text: question.text.trim()
			});
		}
		questionEdit = null;
		await invalidate(key('admin/demographic-forms'));
	}

	async function deleteQuestion() {
		const id = questionEdit?.question.id;
		if (!id || params.organization_id === null) return;

		const result = await tryCatchAsync(() =>
			apiClient.ArchiveDemographicQuestion(undefined, {
				params: { question_id: id },
				queries: { organization_id: params.organization_id }
			})
		);

		if (result.err !== null) {
			notifications.send({
				message: 'Could not delete the question, please try again',
				priority: 'ERROR'
			});
			return;
		}
		if (formEdit) {
			formEdit.form.questions = formEdit.form.questions.filter((q) => q.questionId !== id);
		}
		questionEdit = null;
		await invalidate(key('admin/demographic-forms'));
	}

	async function createTag(name: string): Promise<Tag | null> {
		if (params.organization_id === null && !data.managingDefaults) return null;
		const result = await createDemographicTag(apiClient, params.organization_id, name);
		if (result.err !== null) {
			notifications.send({
				message: 'Could not create the category, please try again',
				priority: 'ERROR'
			});
			return null;
		}
		await invalidate(key('admin/demographic-forms'));
		return result.ok;
	}
</script>

<SectionHeader
	hasTabs={!data.managingDefaults}
	content={{
		eyebrow: 'Library',
		title: `Demographic ${data.managingDefaults ? 'default ' : ''}questions`,
		description: data.organizationName
	}}
>
	{#snippet actions()}
		{#if data.canEdit}
			<Button onclick={() => newQuestion(false)}>
				New {data.managingDefaults ? 'default ' : ''}question
			</Button>
		{/if}
	{/snippet}
</SectionHeader>

{#if !data.managingDefaults}
	<Tabs organizationId={params.organization_id} />
{/if}

<TabContent>
	{#if data.questions.length === 0}
		{#if data.canEdit}
			<Callout
				variant="muted"
				class="mx-auto flex flex-col items-center gap-y-3 border-dashed p-8"
			>
				No questions exist for this organisation yet
				<Button icon={Plus} onclick={() => newQuestion(false)}>
					Add a new {data.managingDefaults ? 'default ' : ''}question
				</Button>
			</Callout>
		{/if}
	{:else}
		<div class="mb-4 flex flex-wrap items-center justify-between gap-3">
			<FilterBadges param="filter" {options} label="Question filter">
				{#snippet children(label, isActive)}
					<TagBadge tag={label} selected={isActive} />
				{/snippet}
			</FilterBadges>
			<Input
				class="w-64"
				bind:value={search}
				placeholder="Search questions"
				aria-label="Search questions"
			/>
		</div>

		<Table.Root>
			<Table.Header>
				<Table.Row>
					<Table.Head>Question</Table.Head>
					<Table.Head>Question type</Table.Head>
					<Table.Head>Version</Table.Head>
					<Table.Head>Demographic category</Table.Head>
					{#if data.canEdit}
						<Table.Head>
							<span class="sr-only">Is default?</span>
						</Table.Head>
					{/if}
				</Table.Row>
			</Table.Header>
			<Table.Body>
				{#each visible as question (question.id)}
					<Table.Row
						data-row-id={question.id}
						{...(!question.isDefault && data.canEdit) ||
						(question.isDefault && data.managingDefaults)
							? {
									as: 'button',
									'aria-label': `Edit ${question.text}`,
									onclick: () => editQuestion(question.id)
								}
							: { as: undefined }}
					>
						<Table.Cell class="font-semibold" title={question.text}>
							<div class="flex w-58 items-center gap-x-2">
								<div class="truncate">
									{question.text}
								</div>
								{#if data.canEdit}
									<Button
										variant="ghost"
										size="icon"
										class="text-foreground/80 size-8"
										title="Duplicate question"
										aria-label={`Duplicate ${question.text}`}
										onclick={(e) => {
											e.stopPropagation();
											duplicateQuestion(question.id);
										}}
										icon={Copy}
									/>
								{/if}
							</div>
						</Table.Cell>
						<Table.Cell class="text-muted-foreground text-sm">
							{QUESTION_KIND_LABELS[question.kind]}
						</Table.Cell>
						<Table.Cell>
							<Badge
								variant={question.publishedVersion === null ? 'draft' : 'primary'}
							>
								{question.publishedVersion === null
									? 'Unpublished'
									: `v${question.publishedVersion}`}
								{#if question.draftVersion !== null}
									, draft v{question.draftVersion}
								{/if}
							</Badge>
						</Table.Cell>
						<Table.Cell>
							<div class="flex flex-wrap gap-1">
								{#each question.tags as tag (tag.id)}
									<TagBadge tag={tag.name} />
								{/each}
								{#if question.specialCategory}
									<TagBadge tag={SPECIAL_CATEGORY_NAME} />
								{/if}
							</div>
						</Table.Cell>
						{#if data.canEdit}
							<Table.Cell>
								{#if question.isDefault}
									<Badge variant="secondary" class="text-xs">Default</Badge>
								{/if}
							</Table.Cell>
						{/if}
					</Table.Row>
				{/each}
			</Table.Body>
		</Table.Root>
	{/if}
</TabContent>

{#if questionEdit}
	<QuestionSheet
		question={questionEdit.question}
		isNew={questionEdit.isNew}
		addsToForm={questionEdit.addsToForm}
		focusConsent={questionEdit.focusConsent}
		tags={data.tags}
		{usedInFormList}
		onCreateTag={createTag}
		canDelete={!data.managingDefaults}
		onSave={saveQuestion}
		onDelete={deleteQuestion}
		onClose={() => (questionEdit = null)}
	/>
{/if}
