<script lang="ts">
	import { invalidate } from '$app/navigation';
	import { apiClient } from '@crownshy/api-client/client';
	import { Button } from '$lib/components/ui/button';
	import { key } from '$lib/utils/invalidationKey';
	import FormSheet from '../../FormSheet.svelte';
	import FormsTab from '../../FormsTab.svelte';
	import {
		archiveForm,
		archiveQuestion,
		createDemographicTag,
		persistForm,
		persistQuestion
	} from '../../demographicApi';
	import {
		blankForm,
		blankQuestion,
		formsUsingQuestion,
		type DemographicForm,
		type DemographicQuestion
	} from '../../demographicModel';
	import type { PageProps } from './$types';
	import type { FormEdit, QuestionEdit, QuestionSaveOptions } from '../types';
	import QuestionSheet from '../../QuestionSheet.svelte';
	import { notifications } from '$lib/notifications.svelte';
	import SectionHeader from '$lib/components/SectionHeader.svelte';
	import TabContent from '$lib/components/TabContent.svelte';
	import Tabs from '../Tabs.svelte';
	import type { Tag } from '../../types';

	let { data, params }: PageProps = $props();

	let formEdit = $state<FormEdit | null>(null);
	let questionEdit = $state<QuestionEdit | null>(null);

	function newForm() {
		const form = blankForm();
		formEdit = { form, original: $state.snapshot(form), isNew: true };
	}

	function editForm(formId: string) {
		const form = data.forms.find((f) => f.id === formId);
		if (form) {
			const snapshot = $state.snapshot(form);
			formEdit = { form: snapshot, original: $state.snapshot(snapshot), isNew: false };
		}
	}

	function copyForm(formId: string) {
		const source = data.forms.find((f) => f.id === formId);
		if (!source) return;
		const form: DemographicForm = {
			...blankForm(),
			name: `${source.name} (copy)`,
			questions: source.questions.map((entry) => ({ ...entry }))
		};
		formEdit = { form, original: $state.snapshot(form), isNew: true };
	}

	const formHasChanges = $derived(
		formEdit !== null &&
			(formEdit.isNew ||
				JSON.stringify(formEdit.original) !==
					JSON.stringify($state.snapshot(formEdit.form)))
	);

	async function commitForm(form: DemographicForm, publish: boolean) {
		if (params.organization_id === null) return;
		const result = await persistForm(apiClient, params.organization_id, form, publish);
		if (result.err !== null) {
			notifications.addFlash({
				message: 'Could not save the form, please try again',
				priority: 'ERROR'
			});
			return;
		}
		formEdit = null;
		await invalidate(key('admin/demographic-forms'));
	}

	function saveForm(publish: boolean) {
		if (!formEdit) return;
		return commitForm($state.snapshot(formEdit.form), publish);
	}

	function saveFormAsNew() {
		if (!formEdit) return;
		const draft = $state.snapshot(formEdit.form);
		const unchangedName = draft.name === formEdit.original.name;
		return commitForm(
			{
				...draft,
				id: null,
				name: unchangedName ? `${draft.name} (copy)` : draft.name,
				publishedVersion: null,
				draftVersion: null
			},
			false
		);
	}

	async function deleteForm() {
		const id = formEdit?.form.id;
		if (!id || params.organization_id === null) return;
		const result = await archiveForm(apiClient, params.organization_id, id);
		if (result.err !== null) {
			notifications.addFlash({
				message: 'Could not delete the form, please try again',
				priority: 'ERROR'
			});
			return;
		}
		formEdit = null;
		await invalidate(key('admin/demographic-forms'));
	}

	function newQuestion(addsToForm: boolean) {
		questionEdit = { question: blankQuestion(), isNew: true, addsToForm, focusConsent: false };
	}

	function editQuestion(questionId: string, focusConsent = false) {
		const question = data.questions.find((q) => q.id === questionId);
		if (question?.isDefault && !data.managingDefaults) {
			notifications.addFlash({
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
			notifications.addFlash({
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
			notifications.addFlash({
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
			notifications.addFlash({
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
	hasTabs
	content={{
		eyebrow: 'Library',
		title: 'Demographic forms',
		description: data.organizationName
	}}
>
	{#snippet actions()}
		{#if data.canEdit}
			<Button onclick={newForm}>New form</Button>
		{/if}
	{/snippet}
</SectionHeader>

<Tabs organizationId={params.organization_id} />

<TabContent>
	<FormsTab
		forms={data.forms}
		questions={data.questions}
		canEdit={data.canEdit}
		onNew={newForm}
		onEdit={editForm}
		onCopy={copyForm}
	/>
</TabContent>

{#if formEdit}
	<FormSheet
		bind:form={formEdit.form}
		isNew={formEdit.isNew}
		questions={data.questions}
		onEditQuestion={editQuestion}
		onCreateQuestion={() => newQuestion(true)}
		hasChanges={formHasChanges}
		onSaveDraft={() => saveForm(false)}
		onPublish={() => saveForm(true)}
		onSaveAsNew={saveFormAsNew}
		onDelete={deleteForm}
		onClose={() => (formEdit = null)}
	/>
{/if}

{#if questionEdit}
	<QuestionSheet
		question={questionEdit.question}
		isNew={questionEdit.isNew}
		addsToForm={questionEdit.addsToForm}
		focusConsent={questionEdit.focusConsent}
		tags={data.tags}
		usedInFormList={questionEdit?.question.id
			? formsUsingQuestion(questionEdit.question.id, data.forms).map((form) => ({
					id: form.id,
					name: form.name
				}))
			: []}
		onCreateTag={createTag}
		canDelete={!data.managingDefaults}
		onSave={saveQuestion}
		onDelete={deleteQuestion}
		onClose={() => (questionEdit = null)}
	/>
{/if}
