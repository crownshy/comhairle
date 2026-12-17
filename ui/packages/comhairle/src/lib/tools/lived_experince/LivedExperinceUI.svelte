<script lang="ts">
	import VideoRecorder from '$lib/components/VideoRecorder.svelte';
	import type { OnSequenceChange } from '$lib/tools/toolSequence';
	import { m } from '$lib/paraglide/messages';

	type Props = {
		onSequenceChange?: OnSequenceChange;
	};

	let { onSequenceChange }: Props = $props();

	const PHASES = ['PRE', 'FirstVideo', 'SecondVideo', 'ThirdVideo', 'Recording', 'Done'] as const;
	let phaseIndex = $state(0);
	let phase = $derived(PHASES[phaseIndex]);

	const VIDEO_PHASES: readonly string[] = ['FirstVideo', 'SecondVideo', 'ThirdVideo'];
	let videoIndex = $derived(VIDEO_PHASES.indexOf(phase));

	// Recording only moves on through the recorder, so forward there skips the step.
	let canPageForward = $derived(phase !== 'Recording' && phase !== 'Done');

	$effect(() => {
		onSequenceChange?.({
			next: canPageForward ? () => phaseIndex++ : undefined,
			previous: phaseIndex > 0 ? () => phaseIndex-- : undefined,
			progress: phaseIndex / PHASES.length,
			position:
				videoIndex >= 0
					? m.video_x_of_y({ current: videoIndex + 1, total: VIDEO_PHASES.length })
					: undefined
		});
	});
</script>

{#if phase == 'PRE'}
	<div class="flex flex-col gap-4">
		<p>{m.lived_experience_intro_videos()}</p>
		<p>{m.lived_experience_intro_record()}</p>
	</div>
{/if}

{#if phase == 'FirstVideo'}
	<div class="flex flex-col items-center justify-center gap-4">
		<video controls width="400" autoplay>
			<source
				src="https://crownshy.s3.eu-west-2.amazonaws.com/alpha_resources/pro.mp4"
				type="video/mp4"
			/>
		</video>
	</div>
{/if}

{#if phase == 'SecondVideo'}
	<div class="flex flex-col items-center justify-center gap-4">
		<video controls width="400" autoplay>
			<source
				src="https://crownshy.s3.eu-west-2.amazonaws.com/alpha_resources/anti.mp4"
				type="video/mp4"
			/>
		</video>
	</div>
{/if}

{#if phase == 'ThirdVideo'}
	<div class="flex flex-col items-center justify-center gap-4">
		<video controls width="400" autoplay>
			<source
				src="https://crownshy.s3.eu-west-2.amazonaws.com/alpha_resources/neutral.mp4"
				type="video/mp4"
			/>
		</video>
	</div>
{/if}

{#if phase == 'Recording'}
	<p class="mb-5">{m.lived_experience_record_prompt()}</p>
	<p>{m.lived_experience_privacy_notice()}</p>
	<VideoRecorder onDone={() => (phaseIndex = PHASES.indexOf('Done'))} />
{/if}
{#if phase == 'Done'}
	<div class="flex flex-col items-center justify-center gap-4">
		<p>{m.lived_experience_thanks()}</p>
	</div>
{/if}
