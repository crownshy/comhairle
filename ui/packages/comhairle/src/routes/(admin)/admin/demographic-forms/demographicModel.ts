import type { DatePrecision, QuestionType } from '@crownshy/api-client/api';
import type { Tag } from './types';
import { kebabToSentenceCase } from '$lib/utils/casingUtils';

export const getQuestionLabel = (type: QuestionType): string => kebabToSentenceCase(type);

export const isSelectType = (type: QuestionType) =>
	type === 'single_select' || type === 'multi_select';

export const selectionHint = (kind: QuestionType, maxSelections: number | null) => {
	if (kind !== 'multi_select') return '';
	if (maxSelections === null) return 'Select all that apply';
	return maxSelections === 1 ? 'Select one' : `Select up to ${maxSelections}`;
};

export function defaultPlaceholder(type: QuestionType, datePrecision: DatePrecision): string {
	switch (type) {
		case 'single_select':
		case 'multi_select':
			return '';
		case 'number':
			return 'Enter a number';
		case 'text':
			return 'Type your answer';
		case 'date': {
			switch (datePrecision) {
				case 'day':
					return 'YYYY/MM/DD';
				case 'month':
					return 'YYYY/MM';
				case 'year':
					return 'YYYY';
			}
		}
	}
}

export type DemographicQuestion = {
	id: string | null;
	isDefault: boolean;
	text: string;
	kind: QuestionType;
	datePrecision: DatePrecision;
	tags: Tag[];
	options: string[];
	allowOther: boolean;
	preferNotToSay: boolean;
	maxSelections: number | null;
	specialCategory: boolean;
	consentText: string;
	archived: boolean;
	publishedVersion: number | null;
	draftVersion: number | null;
};

export type FormQuestion = { questionId: string; required: boolean; text: string };

export type DemographicForm = {
	id: string | null;
	name: string;
	questions: FormQuestion[];
	archived: boolean;
	publishedVersion: number | null;
	draftVersion: number | null;
};

export type SavedQuestion = DemographicQuestion & { id: string };
export type SavedForm = DemographicForm & { id: string };

/** The version number the next publish will create. */
export const nextVersionNumber = (item: {
	draftVersion: number | null;
	publishedVersion: number | null;
}) => item.draftVersion ?? (item.publishedVersion ?? 0) + 1;

export const formsUsingQuestion = (questionId: string, forms: SavedForm[]) =>
	forms.filter((form) => form.questions.some((q) => q.questionId === questionId));

export const blankQuestion = (): DemographicQuestion => ({
	id: null,
	isDefault: false,
	text: '',
	kind: 'single_select',
	datePrecision: 'day',
	tags: [],
	options: ['', '', ''],
	allowOther: false,
	preferNotToSay: true,
	maxSelections: null,
	specialCategory: false,
	consentText: '',
	archived: false,
	publishedVersion: null,
	draftVersion: null
});

export const duplicateQuestionDraft = (question: DemographicQuestion): DemographicQuestion => ({
	...question,
	id: null,
	isDefault: false,
	text: `${question.text} (copy)`,
	tags: question.tags.map((tag) => ({ ...tag })),
	options: [...question.options],
	archived: false,
	publishedVersion: null,
	draftVersion: null
});

export const blankForm = (): DemographicForm => ({
	id: null,
	name: '',
	questions: [],
	archived: false,
	publishedVersion: null,
	draftVersion: null
});

export const specialCategoryCount = (form: DemographicForm, questions: DemographicQuestion[]) =>
	form.questions.filter((fq) => questions.find((q) => q.id === fq.questionId)?.specialCategory)
		.length;
