import { SvelteMap } from 'svelte/reactivity';
import type { Translation, Translation2 } from '@crownshy/api-client/api';
import { getLanguageName } from '$lib/config/languages';
import { tryCatchAsync } from '$lib/utils/errorHandling';
import { notifications } from '$lib/notifications.svelte';
import {
	type AutosaveSource,
	type TranslationStatus,
	type TranslationEntry,
	type SaveState,
	getTextInLocale,
	deriveStatus,
	saveTranslation,
	aiTranslate as aiTranslateApi,
	markOtherTranslationsAsDraft,
	MissingTextContentError
} from './translationUtils';
import { Second } from '$lib/utils/units';
import type { Locale } from '$lib/paraglide/runtime';

/** How long after the last keystroke we wait before persisting, so typing doesn't hit the API per key. */
const SAVE_DEBOUNCE_MS = 1 * Second;

type TextContentSourceOptions = {
	/** Getter (not a value) so the source tracks the live prop across a reload. */
	getTranslation: () => Translation | Translation2 | undefined;
	getPrimaryLocale: () => Locale;
	getSupportedLanguages: () => Locale[];
	/** Plain field value used for the primary locale before any translation row exists (e.g. `step.name`). */
	getPrimaryFallback?: () => string;
	/**
	 * Called on the first save when the field has no `TextContent` yet (e.g. optional configure
	 * fields). Must create and link it, and return the new id.
	 */
	ensureTextContentId?: (content: string) => Promise<string | undefined>;
	/** Fires on every primary-locale edit, so `superForm` consumers can mirror it into `$form`. */
	onEdit?: (content: string) => void;
	/**
	 * Re-fetches the data `getTranslation()` reads. Saves don't call it, since the overlay already
	 * shows what was typed. `sync()` does, once, when the user leaves the page or closes a dialog.
	 * Usually `invalidate(key(...))` for the load that supplies the data, or a store's own reload.
	 */
	refresh: () => Promise<void>;
};

/**
 * A {@link TranslationSource} backed by a `TextContent` entity. Edits live in an overlay on top of
 * the loaded data until `sync()` reloads it, so saving never reloads the page under the editor
 * (ADR-0005). The overlay is pessimistic: an edit only counts as saved once the API acknowledged
 * that exact edit, and saves run one at a time so an older one can't land last.
 * Call it during component init, since it uses runes.
 */
export function createTextContentSource(options: TextContentSourceOptions): AutosaveSource {
	const {
		getTranslation,
		getPrimaryLocale,
		getSupportedLanguages,
		getPrimaryFallback,
		ensureTextContentId,
		onEdit,
		refresh
	} = options;

	let createdTextContentId = $state<string | undefined>();
	const textContentId = () => getTranslation()?.textContent?.id ?? createdTextContentId;
	const otherLanguages = () => getSupportedLanguages().filter((l) => l !== getPrimaryLocale());

	// What was typed, per locale, shown on top of the loaded data until a reload catches up.
	let overlay = $state<Record<string, string>>({});
	// Per locale, the content the API last acknowledged since the data was loaded.
	let confirmed = $state<Record<string, string>>({});
	let statusOverlay = $state<Record<string, TranslationStatus>>({});
	// True once something saved since the data was loaded, so `sync()` knows to reload.
	let stale = $state(false);
	// Per locale, how to redo the save that last failed there.
	let failedSaves = $state<Record<string, () => Promise<void>>>({});
	// A failed action that can't be retried (e.g. an AI translation). Cleared by the next success.
	let actionFailed = $state(false);
	// The field holds an edit that failed validation, so it can't be saved as typed.
	let invalid = $state(false);

	// Edits waiting for the debounce, per locale, with how to save each.
	const scheduledSaves = new SvelteMap<string, PersistOptions>();
	let debounceTimer: ReturnType<typeof setTimeout> | undefined;
	// Saves run one after another, so the last edit is always the last write.
	let queue: Promise<void> = Promise.resolve();
	let queuedCount = $state(0);
	let showSaved = $state(false);
	let savedResetTimer: ReturnType<typeof setTimeout> | undefined;
	// Notify once per run of failures, not on every retry.
	let failureNotified = false;

	const saveState = $derived.by((): SaveState => {
		if (scheduledSaves.size > 0 || queuedCount > 0) return 'saving';
		if (Object.keys(failedSaves).length > 0 || actionFailed) return 'error';
		return showSaved ? 'saved' : 'idle';
	});

	function hideSaved() {
		clearTimeout(savedResetTimer);
		showSaved = false;
	}

	function settle(lastError: unknown) {
		const failed = Object.keys(failedSaves).length > 0 || actionFailed;
		if (failed && !failureNotified) {
			notifications.send({
				message:
					lastError instanceof MissingTextContentError
						? "Your changes couldn't be saved because this field didn't load fully. Reload the page and try again."
						: "Your changes couldn't be saved. Check your connection and retry.",
				priority: 'ERROR'
			});
		}
		failureNotified = failed;
		if (failed) return;
		showSaved = true;
		savedResetTimer = setTimeout(() => (showSaved = false), 2_000);
	}

	function enqueue(save: () => Promise<void>): Promise<void> {
		queuedCount++;
		hideSaved();
		const run = queue.then(async () => {
			const result = await tryCatchAsync(save);
			if (result.err !== null) console.error('Translation save failed:', result.err);
			queuedCount--;
			if (queuedCount === 0 && scheduledSaves.size === 0) settle(result.err);
			// Re-throw so callers (e.g. aiTranslate) still see the failure.
			if (result.err !== null) throw result.err;
		});
		queue = run.catch(() => {});
		return run;
	}

	async function queueSettled() {
		let current: Promise<void>;
		do {
			current = queue;
			await current;
		} while (current !== queue);
	}

	const contents = $derived.by((): Record<string, string> => {
		const translation = getTranslation();
		const primaryLocale = getPrimaryLocale();
		const server: Record<string, string> = {
			[primaryLocale]: getTextInLocale(
				translation,
				primaryLocale,
				getPrimaryFallback?.() ?? ''
			)
		};
		for (const locale of otherLanguages()) {
			server[locale] = getTextInLocale(translation, locale, '');
		}
		return { ...server, ...overlay };
	});

	const statuses = $derived.by((): Record<string, TranslationStatus> => {
		const translation = getTranslation();
		const primaryLocale = getPrimaryLocale();
		const result: Record<string, TranslationStatus> = { [primaryLocale]: 'primary' };
		for (const locale of otherLanguages()) {
			const row = translation?.textTranslations?.find((t) => t.locale === locale);
			result[locale] = deriveStatus(false, row?.requiresValidation);
		}
		return { ...result, ...statusOverlay };
	});

	function withoutKey<T>(record: Record<string, T>, key: string): Record<string, T> {
		const next = { ...record };
		delete next[key];
		return next;
	}

	/** Saves one locale's latest content, remembering how to retry it if the save fails. */
	function saveLocale(locale: string, opts: PersistOptions): Promise<void> {
		const attempt = () =>
			enqueue(async () => {
				const content = contents[locale] ?? '';
				const result = await tryCatchAsync(() => persist(locale, content, opts));
				if (result.err !== null) {
					failedSaves = { ...failedSaves, [locale]: attempt };
					throw result.err;
				}
				confirmed = { ...confirmed, [locale]: content };
				failedSaves = withoutKey(failedSaves, locale);
				actionFailed = false;
			});
		return attempt();
	}

	async function persist(locale: string, content: string, opts: PersistOptions) {
		const id = textContentId();
		if (!id) {
			if (!opts.canCreate || !ensureTextContentId) throw new MissingTextContentError();
			createdTextContentId = await ensureTextContentId(content);
			if (!createdTextContentId) throw new Error('Could not create the text content');
			stale = true;
			return;
		}
		await saveTranslation(id, locale, content, { requiresValidation: opts.requiresValidation });
		if (locale !== getPrimaryLocale()) {
			statusOverlay = {
				...statusOverlay,
				[locale]: opts.requiresValidation ? 'draft' : 'approved'
			};
		}
		if (opts.markOthersDraft) {
			const primaryLocale = getPrimaryLocale();
			const approved: TranslationEntry[] = otherLanguages()
				.filter((l) => statuses[l] === 'approved' && contents[l])
				.map((l) => ({
					language: l,
					languageName: getLanguageName(l),
					status: 'approved',
					content: contents[l]
				}));
			if (approved.length > 0) {
				await markOtherTranslationsAsDraft(id, primaryLocale, approved);
				for (const entry of approved) {
					statusOverlay = { ...statusOverlay, [entry.language]: 'draft' };
				}
			}
		}
		stale = true;
	}

	function scheduleSave(locale: string, content: string, opts: PersistOptions) {
		overlay = { ...overlay, [locale]: content };
		scheduledSaves.set(locale, opts);
		hideSaved();
		clearTimeout(debounceTimer);
		debounceTimer = setTimeout(() => void runScheduledSaves(), SAVE_DEBOUNCE_MS);
	}

	// Nothing awaits a typed save, and a failure is already shown on the field, so failures are
	// swallowed here rather than surfacing as unhandled rejections.
	async function runScheduledSaves() {
		clearTimeout(debounceTimer);
		debounceTimer = undefined;
		const saves = [...scheduledSaves];
		scheduledSaves.clear();
		await Promise.allSettled(saves.map(([locale, opts]) => saveLocale(locale, opts)));
	}

	async function flush() {
		await runScheduledSaves();
		await queueSettled();
	}

	return {
		get contents() {
			return contents;
		},
		get statuses() {
			return statuses;
		},
		get saveState() {
			return saveState;
		},
		get stale() {
			return stale;
		},
		get invalid() {
			return invalid;
		},

		saveSource(content: string) {
			invalid = false;
			onEdit?.(content);
			scheduleSave(getPrimaryLocale(), content, {
				requiresValidation: false,
				markOthersDraft: true,
				canCreate: true
			});
		},

		saveTarget(locale: string, content: string) {
			scheduleSave(locale, content, { requiresValidation: true });
		},

		markInvalid() {
			invalid = true;
		},

		async aiTranslate(locale: string, sourceContent: string) {
			const id = textContentId();
			if (!id) throw new MissingTextContentError();
			let result: { content: string; requiresValidation: boolean } | undefined;
			try {
				await enqueue(async () => {
					// aiTranslateApi persists the generated translation against this text content id.
					result = await aiTranslateApi(id, locale, sourceContent, getPrimaryLocale());
					overlay = { ...overlay, [locale]: result.content };
					confirmed = { ...confirmed, [locale]: result.content };
					statusOverlay = {
						...statusOverlay,
						[locale]: result.requiresValidation ? 'draft' : 'approved'
					};
					actionFailed = false;
					stale = true;
				});
			} catch (error) {
				actionFailed = true;
				throw error;
			}
			return result!;
		},

		approve(locale: string) {
			return saveLocale(locale, { requiresValidation: false });
		},

		markAsDraft(locale: string) {
			return saveLocale(locale, { requiresValidation: true });
		},

		flush,

		async retry() {
			await Promise.allSettled(Object.values(failedSaves).map((attempt) => attempt()));
		},

		async sync() {
			await flush();
			if (!stale || saveState === 'error' || invalid) return;
			const savedStatusOverlay = statusOverlay;
			stale = false;
			const result = await tryCatchAsync(refresh);
			if (result.err !== null) {
				stale = true;
				return;
			}
			// Only edits the API acknowledged are in the reloaded data; keep anything newer.
			overlay = Object.fromEntries(
				Object.entries(overlay).filter(([locale, value]) => confirmed[locale] !== value)
			);
			confirmed = {};
			statusOverlay = keepChangedSince(statusOverlay, savedStatusOverlay);
		}
	};
}

type PersistOptions = {
	requiresValidation: boolean;
	markOthersDraft?: boolean;
	canCreate?: boolean;
};

/** The entries of `current` that were added or changed after `snapshot` was taken. */
function keepChangedSince<T>(current: Record<string, T>, snapshot: Record<string, T>) {
	return Object.fromEntries(
		Object.entries(current).filter(([key, value]) => snapshot[key] !== value)
	);
}
