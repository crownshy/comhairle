import { resolve } from '$app/paths';
import type { LocalizedConversationDto } from '@crownshy/api-client/api';

type LinkedConversation = Pick<LocalizedConversationDto, 'id' | 'slug'>;

function conversationParam(conversation: LinkedConversation) {
	return { conversation_id: conversation.slug || conversation.id };
}

export function publicConversationUrl(conversation: LinkedConversation): string {
	return resolve('/(public)/conversations/[conversation_id]', conversationParam(conversation));
}

export function publicReportUrl(conversation: LinkedConversation): string {
	return resolve(
		'/(public)/conversations/[conversation_id]/[[preview]]/report',
		conversationParam(conversation)
	);
}
