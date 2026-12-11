<script lang="ts">
	import { Input } from '$lib/components/ui/input';
	import { Textarea } from '$lib/components/ui/textarea';
	import { Button } from '$lib/components/ui/button';
	import * as Dialog from '$lib/components/ui/dialog';
	import RichTextEditor from '$lib/components/RichTextEditor/RichTextEditor.svelte';
	import LanguageStatusBadge from './LanguageStatusBadge.svelte';
	import TranslationEditor from './TranslationEditor.svelte';
	import Languages from '@lucide/svelte/icons/languages';
	import X from '@lucide/svelte/icons/x';
	import Check from '@lucide/svelte/icons/check';
	import LoaderCircle from '@lucide/svelte/icons/loader-circle';
	import TriangleAlert from '@lucide/svelte/icons/triangle-alert';
	import { getLanguageName } from '$lib/config/languages';
	import type { ComponentProps } from 'svelte';
	import {
		isAutosaveSource,
		type TranslationSource,
		type TranslationEntry
	} from './translationUtils';
	import { registerAutosaveSource } from './autosaveRegistry.svelte';
	import type { ComhairleDocument } from '@crownshy/api-client/api';
	import type {
		EmbeddableStep,
		EmbedSurface
	} from '$lib/components/RichTextEditor/ReportEmbedControls.svelte';
	import type { Locale } from '$lib/paraglide/runtime';

	export type TranslatableFieldBaseProps = {
		/** The single persistence + read contract this field renders. See ADR-0005. */
		id?: string;
		source: TranslationSource;
		primaryLocale: Locale;
		supportedLanguages: Locale[];
		editorType?: 'plain' | 'rich';
		disabled?: boolean;
		placeholder?: string;
		minHeight?: string;
		maxHeight?: string;
		dialogMinHeight?: string;
		dialogTitle?: string;
		/**
		 * Optional guard run against the primary-locale value before saving. Return `false` to skip
		 * the save (e.g. a required field cleared to blank). Omit it and every change saves, which is
		 * correct for optional fields.
		 */
		canSave?: (value: string) => boolean;
		/** Called with the value `canSave` rejected, so the caller can show its validation error. */
		onRejected?: (value: string) => void;
		availableDocuments?: ComhairleDocument[];
		conversationId?: string;
		/** Forwarded to the inline rich editor to enable the "Embed report component" control. */
		reportEmbedSteps?: EmbeddableStep[];
		reportEmbedSurface?: EmbedSurface;
	};

	// `inputProps` is typed against whichever underlying element `inputType` selects, so callers
	// get element-correct autocomplete/checking at the call site. TS can't carry that correlation
	// through the `$props()` destructure (see the cast at the spread below).
	export type TranslatableFieldInputProps = TranslatableFieldBaseProps &
		(
			| { inputType?: 'input'; inputProps?: ComponentProps<typeof Input> }
			| { inputType?: 'textarea'; inputProps?: ComponentProps<typeof Textarea> }
		);

	let {
		id,
		source,
		primaryLocale,
		supportedLanguages,
		editorType = 'plain',
		disabled = false,
		inputType = 'input',
		placeholder = '',
		minHeight = '100px',
		maxHeight,
		dialogMinHeight = '200px',
		dialogTitle = 'Content Translation',
		inputProps = {},
		canSave,
		onRejected,
		availableDocuments = [],
		conversationId,
		reportEmbedSteps = [],
		reportEmbedSurface
	}: TranslatableFieldBaseProps & TranslatableFieldInputProps = $props();

	let dialogOpen = $state(false);
	let clickedLang = $state<Locale | undefined>(undefined);

	let value = $derived(source.contents[primaryLocale] ?? '');
	let otherLanguages = $derived(supportedLanguages.filter((l) => l !== primaryLocale));
	let hasTranslations = $derived(otherLanguages.length > 0);
	let saveState = $derived(source.saveState);
	let rejected = $state(false);

	registerAutosaveSource(() => source);

	let badges = $derived.by((): TranslationEntry[] =>
		otherLanguages.map((locale) => ({
			language: locale,
			languageName: getLanguageName(locale),
			status: source.statuses[locale] ?? 'draft',
			content: source.contents[locale] ?? ''
		}))
	);

	function saveSource(content: string) {
		if (disabled) return;
		rejected = !!canSave && !canSave(content);
		if (rejected) {
			if (isAutosaveSource(source)) source.markInvalid();
			onRejected?.(content);
			return;
		}
		source.saveSource(content);
	}

	function handlePlainInput(e: Event) {
		saveSource((e.currentTarget as HTMLInputElement | HTMLTextAreaElement).value);
	}

	function handleRichChange(content: string) {
		if (content === value) return;
		saveSource(content);
	}

	function openDialog(lang?: Locale) {
		clickedLang = lang;
		dialogOpen = true;
	}

	async function closeDialog() {
		if (!dialogOpen) return;
		// Commit any pending debounced edit before the dialog goes away.
		await source.flush();
		dialogOpen = false;
	}
</script>

<!-- Inline field -->
{#snippet translateAction()}
	<Button
		type="button"
		variant="ghost"
		size="icon"
		class="size-8"
		title="Translate"
		aria-label="Translate"
		onclick={() => openDialog()}
	>
		<Languages class="size-4" />
	</Button>
{/snippet}

<div class="flex flex-col gap-2">
	{#if editorType === 'rich'}
		<RichTextEditor
			{value}
			editable={!disabled}
			onChange={handleRichChange}
			{placeholder}
			{minHeight}
			{maxHeight}
			{availableDocuments}
			{conversationId}
			{reportEmbedSteps}
			{reportEmbedSurface}
			toolbarActions={hasTranslations ? translateAction : undefined}
		/>
	{:else}
		<div class="relative">
			{#if inputType === 'textarea'}
				<Textarea
					{id}
					class="pr-12"
					{value}
					oninput={handlePlainInput}
					{placeholder}
					{...inputProps as ComponentProps<typeof Textarea>}
					{disabled}
				/>
			{:else}
				<Input
					{id}
					class="pr-12"
					{value}
					oninput={handlePlainInput}
					{placeholder}
					{...inputProps as ComponentProps<typeof Input>}
					{disabled}
				/>
			{/if}
			{#if hasTranslations}
				<Button
					type="button"
					variant="link"
					class="absolute top-0 right-0"
					onclick={() => openDialog()}
				>
					<Languages />
				</Button>
			{/if}
		</div>
	{/if}

	{#if hasTranslations || rejected || saveState !== 'idle'}
		<div class="flex flex-wrap items-center gap-2">
			{#if rejected}
				<span class="text-destructive inline-flex items-center gap-1 text-xs">
					<TriangleAlert class="h-3 w-3" />
					Not saved
				</span>
			{:else if saveState === 'saving'}
				<span class="text-muted-foreground inline-flex items-center gap-1 text-xs">
					<LoaderCircle class="h-3 w-3 animate-spin" />
					Saving
				</span>
			{:else if saveState === 'saved'}
				<span class="inline-flex items-center gap-1 text-xs text-green-600">
					<Check class="h-3 w-3" />
					Saved
				</span>
			{:else if saveState === 'error'}
				<span class="text-destructive inline-flex items-center gap-1 text-xs">
					<TriangleAlert class="h-3 w-3" />
					Not saved
				</span>
				{#if isAutosaveSource(source)}
					<Button
						type="button"
						variant="link"
						size="sm"
						class="h-auto p-0 text-xs"
						onclick={() => isAutosaveSource(source) && source.retry()}
					>
						Retry
					</Button>
				{/if}
			{/if}
			{#each badges as badge (badge.language)}
				<LanguageStatusBadge
					{...badge}
					language={badge.language as Locale}
					onclick={(lang) => openDialog(lang)}
				/>
			{/each}
		</div>
	{/if}
</div>

<!-- Translation dialog -->
{#if hasTranslations}
	<Dialog.Root open={dialogOpen}>
		<Dialog.Content
			class="h-[90vh] min-w-[80vw] grid-rows-[auto_1fr] rounded-xl p-12 pt-5"
			showCloseButton={false}
			onInteractOutside={(e) => {
				e.preventDefault();
				closeDialog();
			}}
			onEscapeKeydown={(e) => {
				e.preventDefault();
				closeDialog();
			}}
		>
			<Dialog.Header class="flex flex-row items-center justify-between pr-0">
				<Dialog.Title
					class="text-muted-foreground justify-start text-xl leading-8 font-semibold"
				>
					{dialogTitle}
				</Dialog.Title>
				<button
					type="button"
					onclick={closeDialog}
					class="rounded-sm opacity-70 transition-opacity hover:opacity-100"
				>
					<X />
					<span class="sr-only">Close</span>
				</button>
			</Dialog.Header>
			<div class="max-h-[calc(90vh-120px)] overflow-y-auto">
				<TranslationEditor
					{source}
					{disabled}
					{primaryLocale}
					{supportedLanguages}
					{editorType}
					minHeight={dialogMinHeight}
					initialTargetLang={clickedLang}
					{availableDocuments}
					{conversationId}
				/>
			</div>
		</Dialog.Content>
	</Dialog.Root>
{/if}
