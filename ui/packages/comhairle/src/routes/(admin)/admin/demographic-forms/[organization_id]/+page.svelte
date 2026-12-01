<script lang="ts">
	import { invalidate } from '$app/navigation';
	import { apiClient } from '@crownshy/api-client/client';
	import { Button } from '$lib/components/ui/button';
	import * as Tabs from '$lib/components/ui/tabs';
	import { notifications } from '$lib/notifications.svelte.js';
	import { key } from '$lib/utils/invalidationKey';
	import FormSheet from '../FormSheet.svelte';
	import FormsTab from '../FormsTab.svelte';
	import QuestionBankTab from '../QuestionBankTab.svelte';
	import QuestionSheet from '../QuestionSheet.svelte';
	import {
		archiveForm,
		archiveQuestion,
		createDemographicTag,
		persistForm,
		persistQuestion
	} from '../demographicApi';
	import {
		blankForm,
		blankQuestion,
		duplicateQuestionDraft,
		formsUsingQuestion,
		type DemographicForm,
		type DemographicQuestion,
		type Tag
	} from '../demographicModel';
	import type { PageProps } from './$types';

	let { data, params }: PageProps = $props();

	type FormEdit = { form: DemographicForm; original: DemographicForm; isNew: boolean };
	type QuestionEdit = {
		question: DemographicQuestion;
		isNew: boolean;
		addsToForm: boolean;
		focusConsent: boolean;
	};
	type QuestionSaveOptions = { publish: boolean; asNew: boolean };

	let tab = $derived(data.managingDefaults ? 'questions' : 'forms');
	let formEdit = $state<FormEdit | null>(null);
	let questionEdit = $state<QuestionEdit | null>(null);
	// Id of the row saved most recently. Shown highlighted until the next thing the user does.
	let highlightId = $state<string | null>(null);

	const reload = () => invalidate(key('admin/demographic-forms'));

	const usedInFormList = $derived(
		questionEdit?.question.id
			? formsUsingQuestion(questionEdit.question.id, data.forms).map((form) => ({
					id: form.id,
					name: form.name
				}))
			: []
	);

	function notifyError(message: string) {
		notifications.send({ priority: 'ERROR', message });
	}

	function clearHighlight() {
		highlightId = null;
	}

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
			notifyError('Could not save the form. Try again.');
			return;
		}
		if (form.id === null) highlightId = result.ok;
		formEdit = null;
		await reload();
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
			notifyError('Could not delete the form. Try again.');
			return;
		}
		formEdit = null;
		await reload();
	}

	function newQuestion(addsToForm: boolean) {
		questionEdit = { question: blankQuestion(), isNew: true, addsToForm, focusConsent: false };
	}

	function editQuestion(questionId: string, focusConsent = false) {
		const question = data.questions.find((q) => q.id === questionId);
		if (question?.isDefault && !data.managingDefaults) {
			notifyError('Duplicate the default question in the question bank before editing it.');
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
			notifyError('Could not save the question. Try again.');
			return;
		}
		if (addsToForm && options.publish && formEdit) {
			formEdit.form.questions.push({
				questionId: result.ok,
				required: false,
				text: question.text.trim()
			});
		}
		if (toPersist.id === null) highlightId = result.ok;
		questionEdit = null;
		await reload();
	}

	async function deleteQuestion() {
		const id = questionEdit?.question.id;
		if (!id || params.organization_id === null) return;
		const result = await archiveQuestion(apiClient, params.organization_id, id);
		if (result.err !== null) {
			notifyError('Could not delete the question. Try again.');
			return;
		}
		if (formEdit) {
			formEdit.form.questions = formEdit.form.questions.filter((q) => q.questionId !== id);
		}
		questionEdit = null;
		await reload();
	}

	async function createTag(name: string): Promise<Tag | null> {
		if (params.organization_id === null && !data.managingDefaults) return null;
		const result = await createDemographicTag(apiClient, params.organization_id, name);
		if (result.err !== null) {
			notifyError('Could not create the category. Try again.');
			return null;
		}
		await reload();
		return result.ok;
	}
</script>

<svelte:window onpointerdown={clearHighlight} onkeydown={clearHighlight} />

<div class="bg-nav-background min-h-full">
	<div class="mx-auto w-11/12 max-w-6xl p-10">
		<header class="flex flex-wrap items-start justify-between gap-4">
			<div class="flex flex-col gap-2">
				<h1 class="text-4xl font-bold">Demographic forms</h1>
				<p class="text-muted-foreground max-w-2xl text-base">
					Build questions, put them together into forms, then add a form to any
					conversation as a demographic step.
				</p>
			</div>
			{#if data.canEdit}
				{#if tab === 'forms'}
					<Button onclick={newForm}>New form</Button>
				{:else}
					<Button onclick={() => newQuestion(false)}>New question</Button>
				{/if}
			{/if}
		</header>

		<Tabs.Root bind:value={tab} class="mt-6">
			<Tabs.List>
				{#if !data.managingDefaults}
					<Tabs.Trigger value="forms">Forms ({data.forms.length})</Tabs.Trigger>
					<Tabs.Trigger value="questions">
						Question bank ({data.questions.length})
					</Tabs.Trigger>
				{:else}
					<Tabs.Trigger value="questions">
						Default question bank ({data.questions.length})
					</Tabs.Trigger>
				{/if}
			</Tabs.List>
			<Tabs.Content value="forms" class="mt-6">
				<FormsTab
					forms={data.forms}
					questions={data.questions}
					canEdit={data.canEdit}
					{highlightId}
					onNew={newForm}
					onEdit={editForm}
					onCopy={copyForm}
				/>
			</Tabs.Content>
			<Tabs.Content value="questions" class="mt-6">
				<QuestionBankTab
					questions={data.questions}
					canEdit={data.canEdit}
					canEditDefaults={data.managingDefaults}
					{highlightId}
					onEdit={editQuestion}
					onDuplicate={duplicateQuestion}
				/>
			</Tabs.Content>
		</Tabs.Root>
	</div>
</div>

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
		{usedInFormList}
		onCreateTag={createTag}
		canDelete={!data.managingDefaults}
		onSave={saveQuestion}
		onDelete={deleteQuestion}
		onClose={() => (questionEdit = null)}
	/>
{/if}
