<script lang="ts">
	import { onMount, onDestroy } from 'svelte';
	import { Editor } from '@tiptap/core';
	import { Placeholder } from '@tiptap/extensions';
	import EditorToolbar from './EditorToolbar.svelte';
	import TableInsertControls from './TableInsertControls.svelte';
	import ImageControls from './ImageControls.svelte';
	import ReportEmbedControls, {
		type EmbeddableStep,
		type EmbedSurface
	} from './ReportEmbedControls.svelte';
	import {
		CONTENT_TYPES,
		type ActiveStates,
		type Toolset
	} from '$lib/components/RichTextEditor/types';
	import { detectContentType } from '$lib/utils/contentDetection';
	import { getBaseExtensions, getEditorProps } from './editorConfig';
	import { SourceDocument } from './extensions/sourceDocument';
	import { MarkdownTablePaste } from './extensions/markdownTablePaste';
	import type { ComhairleDocument } from '@crownshy/api-client/api';
	import type { Snippet } from 'svelte';
	import './editor-content.css';

	type Props = {
		value?: string | null;
		placeholder?: string;
		editable?: boolean;
		class?: string;
		minHeight?: string;
		maxHeight?: string;
		width?: string;
		onChange?: (json: string) => void;
		availableDocuments?: ComhairleDocument[];
		conversationId?: string;
		/**
		 * Report-capable Steps offered by the "Embed report component" control. Passing a
		 * non-empty list is what turns the control on (used on the conversation report editor).
		 */
		reportEmbedSteps?: EmbeddableStep[];
		reportEmbedSurface?: EmbedSurface;
		/** Extra controls pinned to the right end of the toolbar, such as the translate button. */
		toolbarActions?: Snippet;
		/** `text` for short notes: text formatting, lists and links only. */
		toolset?: Toolset;
	};

	let {
		value = $bindable(),
		placeholder,
		editable = true,
		class: className = '',
		minHeight = '200px',
		maxHeight = 'clamp(200px, calc(100dvh - 420px), 1200px)',
		width,
		onChange,
		availableDocuments = [],
		conversationId,
		reportEmbedSteps = [],
		reportEmbedSurface = 'report',
		toolbarActions,
		toolset = 'full'
	}: Props = $props();

	let editorElement = $state<HTMLElement>();
	let editor = $state<Editor>();

	let isInitializing = $state(true);
	let previousValue = $state<string>();

	let activeStates = $state<ActiveStates>({
		bold: false,
		italic: false,
		strike: false,
		code: false,
		underline: false,
		link: false,
		bulletList: false,
		orderedList: false,
		blockquote: false,
		table: false,
		heading: 'p' as 'p' | '1' | '2' | '3',
		textAlign: 'left' as 'left' | 'center' | 'right' | 'justify'
	});

	function buildDocMap(docs: ComhairleDocument[]) {
		const map: Record<string, { name: string; size: number }> = {};
		for (const doc of docs) {
			map[doc.id] = { name: doc.name, size: doc.size };
		}
		return map;
	}

	let lastDocMapKey = $state('');

	const EMPTY_DOCUMENT = { type: 'doc', content: [{ type: 'paragraph' }] };

	// Empty markdown loads as a document with no paragraph, which leaves nothing for the
	// placeholder to sit in.
	function initialContent() {
		if (placeholder && !value?.trim()) {
			return { content: EMPTY_DOCUMENT, type: CONTENT_TYPES.JSON };
		}
		return detectContentType(value);
	}

	const PLACEHOLDER_CLASS =
		'[&_.is-editor-empty:first-child]:before:text-muted-foreground [&_.is-editor-empty:first-child]:before:pointer-events-none [&_.is-editor-empty:first-child]:before:float-start [&_.is-editor-empty:first-child]:before:h-0 [&_.is-editor-empty:first-child]:before:whitespace-pre-line [&_.is-editor-empty:first-child]:before:content-[attr(data-placeholder)]';

	function createEditor() {
		if (editor) {
			editor.destroy();
			editor = undefined;
		}
		if (!editorElement) return;

		isInitializing = true;
		const detected = initialContent();
		const docMap = buildDocMap(availableDocuments);
		lastDocMapKey = JSON.stringify({ docMap, conversationId });

		editor = new Editor({
			element: editorElement,
			extensions: [
				// Shared base extensions (filter out default SourceDocument, add configured one)
				...getBaseExtensions({ mode: 'editor' }).filter(
					(ext) => ext.name !== 'sourceDocument'
				),
				SourceDocument.configure({ documents: docMap, conversationId, editable: true }),
				// Editor-only: turns a pasted markdown table into a real table.
				MarkdownTablePaste,
				...(placeholder ? [Placeholder.configure({ placeholder })] : [])
			],
			content: detected.content,
			contentType: detected.type,
			editable: editable,
			editorProps: getEditorProps(),
			onTransaction: () => {
				if (editor && !isInitializing) {
					updateActiveStates();
				}
			},
			// Emit changes from onUpdate, not onTransaction: tiptap fires `transaction` on every
			// transaction (including our programmatic setContent with emitUpdate:false in the value-sync
			// effect below), but `update` respects emitUpdate:false. Emitting from onTransaction echoed
			// server content back as a fake user edit, spawning spurious debounced saves that raced with
			// approve and could blank the field.
			onUpdate: () => {
				if (editor && !isInitializing) {
					const newValue = JSON.stringify(editor.getJSON());
					previousValue = newValue;
					onChange?.(newValue);
				}
			},
			onSelectionUpdate: () => {
				if (editor && !isInitializing) {
					updateActiveStates();
				}
			},
			onCreate: () => {
				setTimeout(() => {
					isInitializing = false;
					updateActiveStates();
					if (editor) {
						previousValue = JSON.stringify(editor.getJSON());
					}
				}, 0);
			}
		});
	}

	onMount(() => {
		createEditor();
	});

	$effect(() => {
		const docMap = buildDocMap(availableDocuments);
		const newKey = JSON.stringify({ docMap, conversationId });
		if (newKey !== lastDocMapKey && editorElement) {
			createEditor();
		}
	});

	function updateActiveStates() {
		if (!editor) return;

		activeStates = {
			bold: editor.isActive('bold'),
			italic: editor.isActive('italic'),
			strike: editor.isActive('strike'),
			code: editor.isActive('code'),
			underline: editor.isActive('underline'),
			link: editor.isActive('link'),
			bulletList: editor.isActive('bulletList'),
			orderedList: editor.isActive('orderedList'),
			blockquote: editor.isActive('blockquote'),
			table: editor.isActive('table'),
			heading: editor.isActive('heading', { level: 1 })
				? '1'
				: editor.isActive('heading', { level: 2 })
					? '2'
					: editor.isActive('heading', { level: 3 })
						? '3'
						: 'p',
			textAlign: editor.isActive({ textAlign: 'center' })
				? 'center'
				: editor.isActive({ textAlign: 'right' })
					? 'right'
					: editor.isActive({ textAlign: 'justify' })
						? 'justify'
						: 'left'
		};
	}

	$effect(() => {
		if (
			editor &&
			!isInitializing &&
			value !== undefined &&
			value !== null &&
			value !== previousValue
		) {
			const detected = detectContentType(value);

			editor.commands.setContent(detected.content, {
				contentType: detected.type,
				emitUpdate: false
			});

			previousValue = value;
		}
	});

	$effect(() => {
		if (editor) {
			editor.setEditable(editable);
		}
	});

	onDestroy(() => {
		if (editor) {
			editor.destroy();
		}
	});
</script>

<div class={width ? 'overflow-hidden' : ''} style={width ? `width: ${width}` : ''}>
	{#if editor}
		<EditorToolbar
			{editor}
			{activeStates}
			documents={availableDocuments}
			disabled={!editable}
			actions={toolbarActions}
			{toolset}
		/>
		<fieldset disabled={!editable} class="contents">
			<TableInsertControls {editor} />
			<ImageControls {editor} />
			{#if reportEmbedSteps.length > 0}
				<ReportEmbedControls
					{editor}
					steps={reportEmbedSteps}
					surface={reportEmbedSurface}
				/>
			{/if}
		</fieldset>
	{/if}

	<div
		class="rich-text-frame bg-background border-border rounded-b-xl border md:rounded-b-xl md:border-t {className}"
	>
		{#if maxHeight}
			<div class="editor-scroll-container" style="max-height: {maxHeight}; overflow-y: auto;">
				<div
					bind:this={editorElement}
					class="p-4 {PLACEHOLDER_CLASS}"
					style="min-height: {minHeight}"
				></div>
			</div>
		{:else}
			<div
				bind:this={editorElement}
				class="p-4 {PLACEHOLDER_CLASS}"
				style="min-height: {minHeight}"
			></div>
		{/if}
	</div>
</div>
