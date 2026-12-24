<script lang="ts">
	import { m } from '$lib/paraglide/messages';
	import { tick } from 'svelte';
	import SendHorizontal from '@lucide/svelte/icons/send-horizontal';
	import Sparkles from '@lucide/svelte/icons/sparkles';
	import MessageCircle from '@lucide/svelte/icons/message-circle';
	import { Button } from '$lib/components/ui/button';
	import * as ScrollArea from '$lib/components/ui/scroll-area';
	import ExtractedClaims from './ExtractedClaims.svelte';
	import type { ElicitationMessage, ElicitationBotProps } from './types';
	import { m } from '$lib/paraglide/messages';

	let {
		botName = m.elicitation_bot_name(),
		botSubtitle = m.elicitation_bot_default_subtitle(),
		messages = [],
		claims: initialClaims = [
			{ id: '1', content: 'What decisions will this influence', status: 'pending' as const },
			{ id: '2', content: 'What decisions will this influence', status: 'editing' as const },
			{ id: '3', content: 'What decisions will this influence', status: 'editing' as const }
		],
		topic,
		placeholder = m.elicitation_bot_input_placeholder(),
		onSendMessage = (message: string) => console.log('Message sent:', message),
		onClaimApprove = (claimId: string) => console.log('Claim approved:', claimId),
		onClaimEdit = (claimId: string, newContent: string) =>
			console.log('Claim edited:', claimId, newContent),
		onClaimRemove = (claimId: string) => console.log('Claim removed:', claimId),
		onAddClaim = () => console.log('Add claim clicked'),
		onDone
	}: ElicitationBotProps = $props();

	const defaultOpeningMessage = {
		id: '1',
		content: m.elicitation_bot_opening_message({ topic }),
		isBot: true,
		timestamp: new Date()
	};

	let inputValue = $state('');
	let scrollAreaRef: HTMLElement | null = $state(null);
	let textareaRef: HTMLTextAreaElement | null = $state(null);
	let chatMessages = $derived<ElicitationMessage[]>([
		defaultOpeningMessage,
		...messages.slice(1)
	]);
	let isMobile = $state(false);
	let activeTab = $state('chat');
	let hasUnseenClaims = $state(false);
	let previousClaimsCount = $state(initialClaims.length);
	let hasApprovedClaims = $derived(initialClaims.some((claim) => claim.status === 'approved'));

	function formatTime(date: Date): string {
		return date.toLocaleTimeString('en-US', {
			hour: 'numeric',
			minute: '2-digit',
			hour12: true
		});
	}

	let currentTime = $state(formatTime(new Date()));

	$effect(() => {
		void chatMessages;
		tick().then(() => scrollToBottom());
	});

	$effect(() => {
		if (initialClaims.length > previousClaimsCount && activeTab === 'chat' && isMobile) {
			hasUnseenClaims = true;
		}
		previousClaimsCount = initialClaims.length;
	});

	const initialQuestions = [
		{ id: '1', text: m.elicitation_bot_what_does_this_bot_do(), variant: 'default' as const }
	];

	let selectedQuestionId = $state<string | null>(null);

	$effect(() => {
		const mediaQuery = window.matchMedia('(max-width: 1024px)');
		isMobile = mediaQuery.matches;

		const handler = (e: MediaQueryListEvent) => {
			isMobile = e.matches;
		};

		mediaQuery.addEventListener('change', handler);
		return () => mediaQuery.removeEventListener('change', handler);
	});

	function scrollToBottom() {
		if (scrollAreaRef) {
			const viewport = scrollAreaRef.querySelector('[data-slot="scroll-area-viewport"]');
			if (viewport) {
				viewport.scrollTop = viewport.scrollHeight;
			}
		}
	}

	function resizeTextarea() {
		if (!textareaRef) return;
		textareaRef.style.height = '24px';
		const lineHeight = 20;
		const maxHeight = lineHeight * 10;
		const newHeight = Math.min(textareaRef.scrollHeight, maxHeight);
		textareaRef.style.height = `${newHeight}px`;
	}

	$effect(() => {
		void inputValue;
		resizeTextarea();
	});

	function handleQuestionClick(question: { id: string; text: string }) {
		selectedQuestionId = question.id;
		// Delegate to external handler - parent manages message state
		onSendMessage(question.text);
		scrollToBottom();
	}

	async function sendMessage() {
		if (!inputValue.trim()) return;

		const message = inputValue.trim();
		inputValue = '';

		// Call the external handler - parent will manage message state
		onSendMessage(message);

		await tick();
		scrollToBottom();
	}

	function handleClaimApprove(claimId: string) {
		onClaimApprove(claimId);
	}

	function handleClaimSave(claimId: string, content: string) {
		onClaimEdit(claimId, content);
	}

	function handleClaimRemove(claimId: string) {
		onClaimRemove(claimId);
	}

	function handleAddClaim() {
		onAddClaim();
	}
</script>

<div class="mx-auto flex w-full max-w-5xl flex-col items-center gap-4 p-4">
	<!-- Main Container -->
	<div
		class="border-chat-primary-light bg-chat-bubble w-full overflow-hidden rounded-2xl border shadow-lg"
	>
		<!-- Bot Header -->
		<div class="border-chat-primary-light bg-chat-bubble flex items-center gap-4 border-b p-4">
			<div class="relative">
				<div
					class="bg-chat-primary ring-chat-primary-lighter flex h-12 w-12 items-center justify-center rounded-full ring-4"
				>
					<MessageCircle class="h-6 w-6 text-white" />
				</div>
				<div
					class="border-chat-bubble absolute right-0 bottom-0 h-3 w-3 rounded-full border-2 bg-green-400"
				></div>
			</div>
			<div class="flex flex-1 flex-col">
				<span class="text-chat-text text-lg leading-6 font-semibold">{botName}</span>
				<span class="text-chat-primary text-sm leading-5 font-normal">{botSubtitle}</span>
			</div>
		</div>

		{#if isMobile}
			<!-- Mobile: Tabbed View -->
			<div class="w-full">
				<div class="bg-chat-bg border-chat-border grid w-full grid-cols-2 border-b">
					<button
						class="py-3 text-sm font-medium transition-colors {activeTab === 'chat'
							? 'text-chat-primary bg-chat-bubble'
							: 'text-chat-text-muted hover:text-chat-text'}"
						onclick={() => (activeTab = 'chat')}
					>
						{m.elicitation_bot_chat_tab()}
					</button>
					<button
						class="relative py-3 text-sm font-medium transition-colors {activeTab ===
						'claims'
							? 'text-chat-primary bg-chat-bubble'
							: 'text-chat-text-muted hover:text-chat-text'}"
						onclick={() => {
							activeTab = 'claims';
							hasUnseenClaims = false;
						}}
					>
						<span class="inline-flex items-center gap-1.5">
							{m.elicitation_bot_claims_tab({ count: initialClaims.length })}
							{#if hasUnseenClaims}
								<span class="relative flex h-2.5 w-2.5">
									<span
										class="bg-chat-primary absolute inline-flex h-full w-full animate-ping rounded-full opacity-75"
									></span>
									<span
										class="bg-chat-primary relative inline-flex h-2.5 w-2.5 rounded-full"
									></span>
								</span>
							{/if}
						</span>
					</button>
				</div>

				{#if activeTab === 'chat'}
					<div class="flex h-[60vh] flex-col">
						<!-- Chat Messages -->
						<ScrollArea.Root bind:ref={scrollAreaRef} class="min-h-0 flex-1">
							<div class="bg-chat-primary-lighter/40 min-h-full p-6">
								<div class="mb-4 text-center">
									<p class="text-chat-text-muted text-xs">
										{new Date().toISOString().slice(0, 10).replace(/-/g, '.')}
									</p>
								</div>

								<div class="space-y-4">
									{#each chatMessages as message, index (message.id)}
										<div class={message.isBot ? '' : 'flex justify-end'}>
											<div
												class="{message.isBot
													? 'bg-chat-bubble rounded-br-2xl'
													: 'bg-chat-primary-dark rounded-bl-2xl'} w-fit max-w-[85%] rounded-tl-2xl rounded-tr-2xl px-3 py-2.5 shadow-[0px_1px_2px_0px_rgba(0,0,0,0.15)]"
											>
												{#if message.isBot}
													<div>
														<div class="flex items-start gap-2">
															{#if index < 1}
																<Sparkles
																	class="text-chat-primary mt-0.5 h-4 w-4 shrink-0"
																/>
															{/if}
															{#if message.content === '...'}
																<span
																	class="flex items-center gap-1"
																>
																	<span
																		class="bg-chat-primary h-2 w-2 animate-bounce rounded-full"
																	></span>
																	<span
																		class="bg-chat-primary h-2 w-2 animate-bounce rounded-full"
																		style="animation-delay: 0.1s"
																	></span>
																	<span
																		class="bg-chat-primary h-2 w-2 animate-bounce rounded-full"
																		style="animation-delay: 0.2s"
																	></span>
																</span>
															{:else}
																<span
																	class="text-chat-text text-sm whitespace-pre-line"
																	>{message.content}</span
																>
															{/if}
														</div>

														{#if index === 0}
															<div class="mt-3 flex flex-col gap-3">
																{#each initialQuestions as question (question.id)}
																	<button
																		onclick={() =>
																			handleQuestionClick(
																				question
																			)}
																		class="{selectedQuestionId ===
																		question.id
																			? 'bg-chat-primary border-chat-primary'
																			: question.variant ===
																				  'primary'
																				? 'bg-chat-primary border-chat-primary'
																				: 'border-chat-primary-light bg-chat-bubble'} flex w-fit items-start gap-2.5 rounded-2xl border px-2.5 py-1.5"
																	>
																		<span
																			class="{selectedQuestionId ===
																				question.id ||
																			question.variant ===
																				'primary'
																				? 'text-white'
																				: 'text-chat-primary'} text-xs leading-4 font-normal"
																		>
																			{question.text}
																		</span>
																	</button>
																{/each}
															</div>
														{/if}
													</div>
												{:else}
													<p class="text-sm text-white">
														{message.content}
													</p>
												{/if}
											</div>
										</div>
									{/each}
								</div>

								<div class="mt-2">
									<p class="text-chat-text-muted text-xs">{currentTime}</p>
								</div>
							</div>
						</ScrollArea.Root>

						<!-- Input Area -->
						<div
							class="bg-chat-primary-lighter/40 border-chat-primary-light border-t p-4"
						>
							<div class="flex items-end gap-2">
								<div
									class="border-chat-primary-light bg-chat-bubble flex flex-1 items-end gap-2 rounded-xl border shadow-md"
								>
									<textarea
										bind:this={textareaRef}
										bind:value={inputValue}
										onkeydown={(e) => {
											if (e.key === 'Enter' && !e.shiftKey) {
												e.preventDefault();
												sendMessage();
											}
										}}
										{placeholder}
										aria-label={m.elicitation_bot_share_views()}
										rows={1}
										class="text-chat-text placeholder:text-chat-text-muted min-h-6 flex-1 resize-none self-center overflow-y-auto bg-transparent px-4 py-3 text-sm leading-5 outline-none"
										style="max-height: 200px;"
									></textarea>
									<!-- <button
										class="text-chat-primary hover:text-chat-primary-dark p-2.5 transition-colors"
										aria-label={m.elicitation_bot_voice_input()}
									>
										<Mic class="h-5 w-5" />
									</button> -->
								</div>
								<button
									onclick={sendMessage}
									class="bg-chat-primary-dark hover:bg-chat-primary rounded-full p-3 text-white transition-colors disabled:opacity-50"
									disabled={!inputValue.trim()}
									aria-label={m.elicitation_bot_send_message()}
								>
									<SendHorizontal class="h-5 w-5" />
								</button>
							</div>
						</div>
					</div>
				{:else}
					<div class="h-[60vh] overflow-auto">
						<ExtractedClaims
							claims={initialClaims}
							onApprove={handleClaimApprove}
							onSave={handleClaimSave}
							onRemove={handleClaimRemove}
							onAdd={handleAddClaim}
						/>
					</div>
				{/if}
			</div>
		{:else}
			<!-- Desktop: Side by Side -->
			<div class="flex h-[700px]">
				<!-- Chat Panel -->
				<div class="border-chat-primary-light flex min-h-0 flex-1 flex-col border-r">
					<ScrollArea.Root bind:ref={scrollAreaRef} class="min-h-0 flex-1">
						<div class="bg-chat-primary-lighter/40 min-h-full p-6">
							<div class="mb-4 text-center">
								<p class="text-chat-text-muted text-xs">
									{new Date().toISOString().slice(0, 10).replace(/-/g, '.')}
								</p>
							</div>

							<div class="space-y-4">
								{#each chatMessages as message, index (message.id)}
									<div class={message.isBot ? '' : 'flex justify-end'}>
										<div
											class="{message.isBot
												? 'bg-chat-bubble rounded-br-2xl'
												: 'bg-chat-primary-dark rounded-bl-2xl'} w-fit max-w-md rounded-tl-2xl rounded-tr-2xl px-3 py-2.5 shadow-[0px_1px_2px_0px_rgba(0,0,0,0.15)]"
										>
											{#if message.isBot}
												<div>
													<div class="flex items-start gap-2">
														{#if index < 1}
															<Sparkles
																class="text-chat-primary mt-0.5 h-4 w-4 shrink-0"
															/>
														{/if}
														{#if message.content === '...'}
															<span class="flex items-center gap-1">
																<span
																	class="bg-chat-primary h-2 w-2 animate-bounce rounded-full"
																></span>
																<span
																	class="bg-chat-primary h-2 w-2 animate-bounce rounded-full"
																	style="animation-delay: 0.1s"
																></span>
																<span
																	class="bg-chat-primary h-2 w-2 animate-bounce rounded-full"
																	style="animation-delay: 0.2s"
																></span>
															</span>
														{:else}
															<span
																class="text-chat-text text-sm whitespace-pre-line"
																>{message.content}</span
															>
														{/if}
													</div>

													{#if index === 0}
														<div class="mt-3 flex flex-col gap-3">
															{#each initialQuestions as question (question.id)}
																<button
																	onclick={() =>
																		handleQuestionClick(
																			question
																		)}
																	class="{selectedQuestionId ===
																	question.id
																		? 'bg-chat-primary border-chat-primary'
																		: question.variant ===
																			  'primary'
																			? 'bg-chat-primary border-chat-primary'
																			: 'border-chat-primary-light bg-chat-bubble'} flex w-fit items-start gap-2.5 rounded-2xl border px-2.5 py-1.5"
																>
																	<span
																		class="{selectedQuestionId ===
																			question.id ||
																		question.variant ===
																			'primary'
																			? 'text-white'
																			: 'text-chat-primary'} text-xs leading-4 font-normal"
																	>
																		{question.text}
																	</span>
																</button>
															{/each}
														</div>
													{/if}
												</div>
											{:else}
												<p class="text-sm text-white">{message.content}</p>
											{/if}
										</div>
									</div>
								{/each}
							</div>

							<div class="mt-2">
								<p class="text-chat-text-muted text-xs">{currentTime}</p>
							</div>
						</div>
					</ScrollArea.Root>

					<!-- Input Area -->
					<div class="bg-chat-primary-lighter/40 border-chat-primary-light border-t p-4">
						<div class="flex items-end gap-2">
							<div
								class="border-chat-primary-light bg-chat-bubble flex flex-1 items-end gap-2 rounded-xl border shadow-md"
							>
								<textarea
									bind:this={textareaRef}
									bind:value={inputValue}
									aria-label={m.elicitation_bot_share_views()}
									onkeydown={(e) => {
										if (e.key === 'Enter' && !e.shiftKey) {
											e.preventDefault();
											sendMessage();
										}
									}}
									{placeholder}
									rows={1}
									class="text-chat-text placeholder:text-chat-text-muted min-h-6 flex-1 resize-none self-center overflow-y-auto bg-transparent px-4 py-3 text-sm leading-5 outline-none"
									style="max-height: 200px;"
								></textarea>
								<!-- <button
									class="text-chat-primary hover:text-chat-primary-dark p-2.5 transition-colors"
									aria-label={m.elicitation_bot_voice_input()}
								>
									<Mic class="h-5 w-5" />
								</button> -->
							</div>
							<button
								onclick={sendMessage}
								class="bg-chat-primary-dark hover:bg-chat-primary rounded-full p-3 text-white transition-colors disabled:opacity-50"
								disabled={!inputValue.trim()}
								aria-label={m.elicitation_bot_send_message()}
							>
								<SendHorizontal class="h-5 w-5" />
							</button>
						</div>
					</div>
				</div>

				<!-- Claims Panel -->
				<ExtractedClaims
					claims={initialClaims}
					onApprove={handleClaimApprove}
					onSave={handleClaimSave}
					onRemove={handleClaimRemove}
					onAdd={handleAddClaim}
				/>
			</div>
		{/if}
	</div>

	{#if onDone}
		<Button onclick={onDone} disabled={!hasApprovedClaims} class="mt-10">{m.continue_()}</Button
		>
		{#if !hasApprovedClaims}
			<span>{m.elicitation_bot_approve_to_continue()}</span>
		{/if}
	{/if}
</div>
