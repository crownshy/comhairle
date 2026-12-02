<script lang="ts">
	import { apiClient } from '@crownshy/api-client/client';
	import { Button } from '$lib/components/ui/button';
	import { notifications } from '$lib/notifications.svelte.js';
	import QuestionBankTab from '../../QuestionBankTab.svelte';
	import QuestionSheet from '../../QuestionSheet.svelte';
	import { archiveQuestion, createDemographicTag, persistQuestion } from '../../demographicApi';
	import {
		blankQuestion,
		duplicateQuestionDraft,
		formsUsingQuestion,
		type DemographicQuestion,
		type Tag
	} from '../../demographicModel';
	import type { PageProps } from './$types';
	import { invalidate } from '$app/navigation';
	import { key } from '$lib/utils/invalidationKey';
	import type { FormEdit, QuestionEdit, QuestionSaveOptions } from '../types';
	import TabContent from '$lib/components/TabContent.svelte';
	import SectionHeader from '$lib/components/SectionHeader.svelte';
	import Tabs from '../Tabs.svelte';

	let { data, params }: PageProps = $props();

	let formEdit = $state<FormEdit | null>(null);
	let questionEdit = $state<QuestionEdit | null>(null);

	const usedInFormList = $derived(
		questionEdit?.question.id
			? formsUsingQuestion(questionEdit.question.id, data.forms).map((form) => ({
					id: form.id,
					name: form.name
				}))
			: []
	);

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
		const result = await archiveQuestion(apiClient, params.organization_id, id);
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
	<QuestionBankTab
		questions={data.questions}
		managingDefaults={data.managingDefaults ?? false}
		canEdit={data.canEdit}
		canEditDefaults={data.managingDefaults}
		onNew={() => newQuestion(false)}
		onEdit={editQuestion}
		onDuplicate={duplicateQuestion}
	/>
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
