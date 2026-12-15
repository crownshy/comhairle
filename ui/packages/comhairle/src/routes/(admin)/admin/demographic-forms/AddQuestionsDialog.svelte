<script lang="ts">
	import Plus from '@lucide/svelte/icons/plus';
	import TagBadge, { SPECIAL_CATEGORY_NAME } from './TagBadge.svelte';
	import { Button } from '$lib/components/ui/button';
	import { QUESTION_KIND_LABELS, type SavedQuestion } from './demographicModel';
	import Dialog from '$lib/components/Dialog.svelte';
	import SearchBar from '$lib/components/SearchBar.svelte';
	import * as Table from '$lib/components/ui/table';
	import Form from '$lib/components/EasyForm/Form.svelte';
	import Submit from '$lib/components/EasyForm/Submit.svelte';
	import IDialog from '$lib/interfaces/Dialog.svelte';

	type Props = {
		questions: SavedQuestion[];
		inFormIds: string[];
		onAdd: (ids: string[]) => void;
		onCreateQuestion: () => void;
	};

	let { questions, inFormIds, onAdd, onCreateQuestion }: Props = $props();

	let search = $state('');

	const visible = $derived(
		questions.filter((q) => q.text.toLowerCase().includes(search.trim().toLowerCase()))
	);
</script>

<Dialog
	id="add-questions"
	title="Add questions"
	description="Choose from your published questions. Questions already in this form are greyed out."
	--min-height="75vh"
	--max-height="90vh"
>
	{#snippet HeaderActions()}
		<Button
			variant="link"
			class="px-0"
			icon={Plus}
			command="close-dialog:add-questions"
			onclick={onCreateQuestion}
		>
			Create a new question
		</Button>
		<Submit text="Add question(s)" form="add-questions-form" />
	{/snippet}

	<Form
		id="add-questions-form"
		onsubmit={async (formData) => {
			const selected = formData.getAll('selected');
			console.log(selected);
			if (!selected) {
				return;
			}
			onAdd(selected);
			IDialog.close('add-questions');
		}}
	>
		<SearchBar
			bind:value={search}
			placeholder="Search questions"
			aria-label="Search questions"
			class="mb-4 ml-auto w-100"
		/>

		{#if visible.length === 0}
			<div class="text-muted-foreground m-auto mt-8 w-fit font-medium">
				No questions found
			</div>
		{:else}
			<Table.Root class="pt-5">
				<Table.Header>
					<Table.Row>
						<Table.Head><span class="sr-only">Selected</span></Table.Head>
						<Table.Head>Question</Table.Head>
						<Table.Head>Type</Table.Head>
						<Table.Head>Categories</Table.Head>
						<Table.Head><span class="sr-only">Additional information</span></Table.Head>
					</Table.Row>
				</Table.Header>
				<Table.Body>
					{#each visible as question (question.id)}
						{@const inForm = inFormIds.includes(question.id)}
						{@const unpublished = question.publishedVersion === null}
						<Table.Row
							as="button"
							aria-label="toggle row selection"
							class={inForm ? 'text-muted-foreground' : ''}
							onclick={(e) => {
								if (inForm) {
									return;
								}
								const input = e.currentTarget.querySelector(
									'input[type="checkbox"]'
								) as HTMLInputElement | null;
								if (!input) {
									return;
								}
								input.checked = !input.checked;
							}}
						>
							<Table.Cell>
								<input
									id={question.id}
									type="checkbox"
									name="selected"
									class="pointer-events-none"
									value={question.id}
									defaultChecked={inForm}
									disabled={inForm || unpublished}
								/>
							</Table.Cell>
							<Table.Cell>
								<label
									for={question.id}
									class="pointer-events-none cursor-pointer font-medium"
								>
									{question.text}
								</label>
							</Table.Cell>
							<Table.Cell class="text-muted-foreground text-sm">
								{QUESTION_KIND_LABELS[question.kind]}
							</Table.Cell>
							<Table.Cell>
								<span class="flex items-center gap-x-1">
									{#each question.tags as tag (tag.id)}
										<TagBadge tag={tag.name} />
									{/each}
									{#if question.specialCategory}
										<TagBadge tag={SPECIAL_CATEGORY_NAME} />
									{/if}
								</span>
							</Table.Cell>
							<Table.Cell>
								{#if inForm}
									<span class="text-foreground text-sm font-semibold">
										Already in this form
									</span>
								{:else if unpublished}
									<span class="text-sm">Publish first</span>
								{/if}
							</Table.Cell>
						</Table.Row>
					{/each}
				</Table.Body>
			</Table.Root>
		{/if}
	</Form>
</Dialog>
