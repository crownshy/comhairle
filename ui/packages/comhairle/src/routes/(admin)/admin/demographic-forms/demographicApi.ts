import type {
	DemographicFormDraftInput,
	DemographicFormDto,
	QuestionDraftInput,
	QuestionDto,
	QuestionVersionDto,
	DemographicTag
} from '@crownshy/api-client/api';
import type { createApiClient } from '@crownshy/api-client/client';
import { tryCatchAsync, type ErrorType } from '$lib/utils/errorHandling';
import {
	isSelectType,
	type SavedForm,
	type SavedQuestion,
	type DemographicForm,
	type DemographicQuestion
} from './demographicModel';
import type { Tag } from './types';

export type ApiClient = ReturnType<typeof createApiClient>;

function sortedLabels(options: QuestionVersionDto['options']): string[] {
	return [...options].sort((a, b) => a.position - b.position).map((option) => option.label);
}

export function questionFromDto(dto: QuestionDto): SavedQuestion {
	const content = dto.draft ?? dto.latest_published ?? null;
	const type = content ? content.question_type : 'single_select';
	const isSelect = isSelectType(type);
	return {
		id: dto.id,
		isDefault: dto.organization_id == null,
		text: content?.text ?? '',
		kind: type,
		datePrecision: content?.date_precision ?? 'day',
		tags: dto.tags.map(({ id, name }) => ({ id, name })),
		options: content && isSelect ? sortedLabels(content.options) : [],
		allowOther: isSelect && (content?.allow_other ?? false),
		preferNotToSay: isSelect && (content?.prefer_not_to_say ?? false),
		maxSelections: content?.max_selections ?? null,
		specialCategory: content?.special_category ?? false,
		consentText: content?.consent_text ?? '',
		archived: Boolean(dto.archived_at),
		publishedVersion: dto.latest_published?.version_number ?? null,
		draftVersion: dto.draft?.version_number ?? null
	};
}

export function formFromDto(dto: DemographicFormDto): SavedForm {
	const content = dto.draft ?? dto.latest_published ?? null;
	const entries = content ? [...content.entries].sort((a, b) => a.position - b.position) : [];
	return {
		id: dto.id,
		name: content?.name ?? '',
		questions: entries.map((entry) => ({
			questionId: entry.question_id,
			required: entry.required,
			text: entry.question_text
		})),
		archived: Boolean(dto.archived_at),
		publishedVersion: dto.latest_published?.version_number ?? null,
		draftVersion: dto.draft?.version_number ?? null
	};
}

export function questionDraftInput(question: DemographicQuestion): QuestionDraftInput {
	const choice = isSelectType(question.kind);
	return {
		text: question.text.trim(),
		question_type: question.kind,
		date_precision: question.kind === 'date' ? question.datePrecision : null,
		options: choice ? question.options.map((o) => o.trim()).filter((o) => o !== '') : [],
		allow_other: choice && question.allowOther,
		prefer_not_to_say: choice && question.preferNotToSay,
		max_selections: question.kind === 'multi_select' ? question.maxSelections : null,
		special_category: question.specialCategory,
		consent_text: question.specialCategory ? question.consentText.trim() : null,
		tag_ids: question.tags.map((tag) => tag.id)
	};
}

export function formDraftInput(form: DemographicForm): DemographicFormDraftInput {
	return {
		name: form.name.trim(),
		entries: form.questions.map((entry, position) => ({
			position,
			question_id: entry.questionId,
			required: entry.required
		}))
	};
}

export async function loadDemographics(api: ApiClient, organizationId: string | null) {
	const queries = { organization_id: organizationId ?? undefined };
	const [questions, forms, tags] = await Promise.all([
		organizationId === null
			? api.ListDemographicDefaults()
			: api.ListDemographicQuestions({ queries }),
		organizationId === null ? Promise.resolve([]) : api.ListDemographicForms({ queries }),
		api.ListDemographicTags({ queries })
	]);
	return {
		questions: questions.map(questionFromDto).filter((q) => !q.archived),
		forms: forms.map(formFromDto).filter((f) => !f.archived),
		tags: tags.map((tag) => ({ id: tag.id, name: tag.name }))
	};
}

/** Saves the question's draft, starting a new draft from the latest published version when needed. Resolves to the question id. */
export function persistQuestion(
	api: ApiClient,
	organizationId: string | null,
	question: DemographicQuestion,
	publish: boolean
) {
	return tryCatchAsync<string, ErrorType>(async () => {
		if (question.isDefault && organizationId !== null) {
			throw new Error('Duplicate the default question before editing it.');
		}
		const body = questionDraftInput(question);
		const queries = { organization_id: organizationId ?? undefined };
		let questionId = question.id;
		if (questionId === null) {
			questionId = (
				organizationId === null
					? await api.CreateDemographicDefault(body)
					: await api.CreateDemographicQuestion(body, { queries })
			).id;
		} else {
			if (question.draftVersion === null) {
				await api.StartDemographicQuestionDraft(undefined, {
					params: { question_id: questionId },
					queries
				});
			}
			if (organizationId === null) {
				await api.UpdateDemographicDefaultDraft(body, {
					params: { question_id: questionId }
				});
			} else {
				await api.UpdateDemographicQuestionDraft(body, {
					params: { question_id: questionId },
					queries
				});
			}
		}
		if (publish) {
			if (organizationId === null) {
				await api.PublishDemographicDefault(undefined, {
					params: { question_id: questionId }
				});
			} else {
				await api.PublishDemographicQuestion(undefined, {
					params: { question_id: questionId },
					queries
				});
			}
		}
		return questionId;
	});
}

export function persistForm(
	api: ApiClient,
	organizationId: string,
	form: DemographicForm,
	publish: boolean
) {
	return tryCatchAsync<string, ErrorType>(async () => {
		const body = formDraftInput(form);
		const queries = { organization_id: organizationId };
		let formId = form.id;
		if (formId === null) {
			formId = (await api.CreateDemographicForm(body, { queries })).id;
		} else {
			if (form.draftVersion === null) {
				await api.StartDemographicFormDraft(undefined, {
					params: { form_id: formId },
					queries
				});
			}
			await api.UpdateDemographicFormDraft(body, { params: { form_id: formId }, queries });
		}
		if (publish) {
			await api.PublishDemographicForm(undefined, { params: { form_id: formId }, queries });
		}
		return formId;
	});
}

/** Without an organisation the tag is a system category, which only super admins can create. */
export function createDemographicTag(api: ApiClient, organizationId: string | null, name: string) {
	return tryCatchAsync<Tag, ErrorType>(async () => {
		const tag: DemographicTag =
			organizationId === null
				? await api.CreateDemographicDefaultTag({ name })
				: await api.CreateDemographicTag(
						{ name },
						{ queries: { organization_id: organizationId } }
					);
		return { id: tag.id, name: tag.name };
	});
}
