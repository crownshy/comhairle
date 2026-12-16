<script lang="ts" module>
	export interface TranscriptEvent {
		start_time: number;
		end_time?: number;
		speaker_id: string;
		text: string;
	}
</script>

<script lang="ts">
	import Play from '@lucide/svelte/icons/play';
	import Pause from '@lucide/svelte/icons/pause';

	interface Props {
		events?: TranscriptEvent[];
		audioSrc?: string;
	}

	let { events = [], audioSrc = '' }: Props = $props();

	let audio = $state<HTMLAudioElement | undefined>();
	let track = $state<HTMLElement | undefined>();
	let listEl = $state<HTMLElement | undefined>();
	let currentTime = $state(0);
	let duration = $state(0);
	let isPlaying = $state(false);

	// Assign each distinct speaker a stable index (0,1,2…) in order of appearance,
	// so labels read "SPEAKER 1/2/3…" and colors alternate primary/success.
	const speakerOrder = $derived(
		new Map([...new Set(events.map((e) => e.speaker_id))].map((id, index) => [id, index]))
	);

	function speakerNum(id: string) {
		return (speakerOrder.get(id) ?? 0) + 1;
	}
	function speakerColor(id: string) {
		return (speakerOrder.get(id) ?? 0) % 2 === 0 ? 'text-primary' : 'text-chart-2';
	}

	const currentIndex = $derived(
		events.findIndex((event, index) => {
			const next = events[index + 1];
			return currentTime >= event.start_time && (!next || currentTime < next.start_time);
		})
	);

	const progress = $derived(duration > 0 ? currentTime / duration : 0);

	function togglePlay() {
		if (!audio) return;
		if (isPlaying) audio.pause();
		else audio.play();
		isPlaying = !isPlaying;
	}

	function fmt(seconds: number) {
		if (!seconds || isNaN(seconds)) return '00:00:00';
		const h = Math.floor(seconds / 3600);
		const m = Math.floor((seconds % 3600) / 60);
		const s = Math.floor(seconds % 60);
		return [h, m, s].map((x) => String(x).padStart(2, '0')).join(':');
	}

	function seekFromPointer(e: PointerEvent) {
		if (!track || !duration) return;
		const rect = track.getBoundingClientRect();
		const frac = Math.min(1, Math.max(0, (e.clientX - rect.left) / rect.width));
		seekTo(frac * duration);
	}

	export function seekTo(time: number) {
		if (audio) {
			audio.currentTime = time;
			currentTime = time;
		}
	}

	export function play() {
		if (audio && !isPlaying) {
			audio.play();
			isPlaying = true;
		}
	}

	// Scroll ONLY the rail's own list container (never the page/ancestors, which
	// `scrollIntoView` would do and yank the sticky player off-screen).
	function centerInList(node: HTMLElement) {
		if (!listEl) return;
		const n = node.getBoundingClientRect();
		const c = listEl.getBoundingClientRect();
		const delta = n.top - c.top - (c.height - n.height) / 2;
		listEl.scrollBy({ top: delta, behavior: 'smooth' });
	}

	function scrollToActive(node: HTMLElement, isActive: boolean) {
		if (isActive) centerInList(node);
		return {
			update(active: boolean) {
				if (active) centerInList(node);
			}
		};
	}
</script>

<div class="border-border flex w-80 shrink-0 flex-col overflow-hidden border-l">
	<audio
		bind:this={audio}
		src={audioSrc}
		ontimeupdate={() => audio && (currentTime = audio.currentTime)}
		onloadedmetadata={() => audio && (duration = audio.duration)}
		onended={() => (isPlaying = false)}
	></audio>

	<!-- Compact scrubber header -->
	<div class="border-border shrink-0 border-b px-4 pt-3 pb-2">
		<div class="flex items-center gap-3">
			<button
				type="button"
				onclick={togglePlay}
				aria-label={isPlaying ? 'Pause' : 'Play'}
				class="text-primary flex size-6 shrink-0 items-center justify-center"
			>
				{#if isPlaying}
					<Pause class="size-4 fill-current" />
				{:else}
					<Play class="size-4 fill-current" />
				{/if}
			</button>
			<span class="text-muted-foreground text-sm font-medium tabular-nums">
				{fmt(currentTime)}
			</span>
		</div>
		<button
			type="button"
			bind:this={track}
			onpointerdown={seekFromPointer}
			aria-label="Seek"
			class="relative mt-2 flex h-3 w-full cursor-pointer items-center"
		>
			<div class="bg-border h-0.5 w-full rounded-full"></div>
			<div
				class="bg-primary absolute left-0 h-0.5 rounded-full"
				style={`width:${progress * 100}%`}
			></div>
			<div
				class="bg-primary absolute size-[7px] -translate-x-1/2 rounded-full"
				style={`left:${progress * 100}%`}
			></div>
		</button>
	</div>

	<!-- Speaker turns -->
	<div bind:this={listEl} class="min-h-0 flex-1 overflow-y-auto">
		{#each events as event, index (index)}
			{@const isActive = index === currentIndex}
			<button
				type="button"
				onclick={() => seekTo(event.start_time)}
				use:scrollToActive={isActive}
				class={`hover:bg-primary/10 flex w-full cursor-pointer flex-col items-start gap-[5px] px-5 py-6 text-left transition-colors ${isActive ? 'bg-muted' : ''}`}
			>
				<span
					class={`text-sm leading-4 font-medium uppercase ${speakerColor(event.speaker_id)}`}
				>
					Speaker {speakerNum(event.speaker_id)}
				</span>
				<span
					class={`text-foreground text-sm leading-5 font-medium ${isActive ? '' : 'opacity-70'}`}
				>
					{event.text}
				</span>
			</button>
		{/each}
	</div>
</div>
