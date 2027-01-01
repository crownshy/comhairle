<script lang="ts">
	import { Input } from '$lib/components/ui/input';
	import { Textarea } from '$lib/components/ui/textarea';
	import { OTHER_CHOICE, PREFER_NOT_TO_SAY } from './demographicAnswers';
	import {
		defaultPlaceholder,
		isSelectType,
		selectionHint,
		type DemographicQuestion
	} from './demographicModel';
	import { SelectList, type Option } from '$lib/components/EasyForm';
	import SelectItem from '$lib/components/EasyForm/Select/SelectItem.svelte';

	type Props = {
		question: Pick<
			DemographicQuestion,
			'kind' | 'options' | 'allowOther' | 'preferNotToSay' | 'maxSelections' | 'datePrecision'
		>;
	};

	let { question }: Props = $props();

	const options = $derived.by(() => {
		const options: Option[] = [];
		for (let i = 0; i < question.options.length; i++) {
			options.push([i.toString(), question.options[i]]);
		}
		if (question.allowOther) {
			options.push(['A', OTHER_CHOICE]);
		}
		if (question.preferNotToSay) {
			options.push(['B', PREFER_NOT_TO_SAY]);
		}
		return options;
	});

	const placeholder = $derived(defaultPlaceholder(question.kind, question.datePrecision));
</script>

{#if isSelectType(question.kind)}
	{#if question.kind === 'multi_select'}
		<p class="text-muted-foreground text-sm">
			{selectionHint(question.kind, question.maxSelections)}
		</p>
	{/if}
	<SelectList title="" name="test" {options} />
{:else}
	<div class="flex flex-col gap-3">
		{#if question.kind === 'text'}
			<Textarea class="min-h-32 px-4 py-3 text-base" {placeholder} aria-label="Your answer" />
		{:else}
			<Input
				class="h-12.5 px-4 text-base"
				type={question.kind === 'number' ? 'number' : 'text'}
				{placeholder}
				aria-label="Your answer"
			/>
		{/if}
		{#if question.preferNotToSay}
			<SelectItem
				multi
				value={PREFER_NOT_TO_SAY}
				label={PREFER_NOT_TO_SAY}
				name="C"
				onselect={() => {}}
			/>
		{/if}
	</div>
{/if}
