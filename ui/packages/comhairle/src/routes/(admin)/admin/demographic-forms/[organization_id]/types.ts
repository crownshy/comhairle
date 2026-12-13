import type { DemographicForm, DemographicQuestion } from '../demographicModel';

export type FormEdit = { form: DemographicForm; original: DemographicForm; isNew: boolean };
export type QuestionEdit = {
	question: DemographicQuestion;
	isNew: boolean;
	addsToForm: boolean;
	focusConsent: boolean;
};
export type QuestionSaveOptions = { publish: boolean; asNew: boolean };
