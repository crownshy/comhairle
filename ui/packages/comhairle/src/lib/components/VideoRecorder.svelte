<script lang="ts">
	import { Button } from '$lib/components/ui/button';
	import { Card, CardContent } from '$lib/components/ui/card';
	import { Progress } from '$lib/components/ui/progress';
	import { m } from '$lib/paraglide/messages';

	type Props = {
		onDone: () => void;
	};

	let { onDone }: Props = $props();

	let stream: MediaStream | null = null;
	let mediaRecorder: MediaRecorder | null = null;
	let recordedChunks: Blob[] = [];

	let videoUrl: string | null = null;
	let countdown = $state(20);
	let isRecording = $state(false);
	let isRecorded = $state(false);
	let isUploading = $state(false);
	let uploadProgress = $state(0);

	let countdownInterval = $state<ReturnType<typeof setInterval> | null>(null);
	let previewVideoEl = $state<HTMLVideoElement | null>(null);

	$effect(() => {
		navigator.mediaDevices.getUserMedia({ video: true, audio: true }).then((video_stream) => {
			stream = video_stream;
			previewVideoEl!.srcObject = stream;
		});
	});

	async function startRecording() {
		if (!stream) return;
		try {
			recordedChunks = [];
			mediaRecorder = new MediaRecorder(stream);

			mediaRecorder.ondataavailable = (event: BlobEvent) => {
				if (event.data.size > 0) {
					recordedChunks.push(event.data);
				}
			};

			mediaRecorder.onstop = () => {
				const blob = new Blob(recordedChunks, { type: 'video/webm' });
				videoUrl = URL.createObjectURL(blob);
				isRecorded = true;
				stopStream();
			};

			mediaRecorder.start();
			isRecording = true;
			countdown = 20;

			countdownInterval = setInterval(() => {
				countdown--;
				if (countdown <= 0) {
					stopRecording();
				}
			}, 1000);

			setTimeout(() => {
				if (isRecording) stopRecording();
			}, 20000);
		} catch (e) {
			console.error('Error starting recording:', e);
		}
	}

	function stopRecording() {
		if (mediaRecorder && mediaRecorder.state !== 'inactive') {
			mediaRecorder.stop();
		}
		isRecording = false;
		clearCountdown();
	}

	function stopStream() {
		stream?.getTracks().forEach((track) => track.stop());
		stream = null;
	}

	function clearCountdown() {
		if (countdownInterval) {
			clearInterval(countdownInterval);
			countdownInterval = null;
		}
	}

	function reset() {
		isRecorded = false;
		videoUrl = null;
		uploadProgress = 0;
		isUploading = false;
	}

	function skip() {
		onDone();
	}

	function uploadVideo() {
		onDone();
	}
</script>

<Card class="mx-auto mt-10 max-w-xl space-y-6 rounded-lg p-6">
	<h2 class="text-2xl font-bold">🎥 {m.video_recorder_title()}</h2>

	{#if !isRecording && !isRecorded}
		<video
			bind:this={previewVideoEl}
			autoplay
			muted
			playsinline
			class="mt-4 w-full rounded-lg shadow-sm"
		/>
		<div class="flex flex-col gap-2">
			<Button onclick={startRecording}>{m.video_recorder_start()}</Button>
			<Button variant="secondary" onclick={skip}>{m.video_recorder_skip()}</Button>
		</div>
	{/if}

	<div class="space-y-2" style:display={isRecording ? null : 'none'}>
		<p class="font-semibold text-red-600">
			{m.video_recorder_recording_countdown({ seconds: countdown })}
		</p>
		<Progress value={(countdown / 20) * 100} class="h-2" />
		<video
			bind:this={previewVideoEl}
			autoplay
			muted
			playsinline
			class="mt-4 w-full rounded-lg shadow-sm"
		/>
		<Button variant="destructive" class="w-full" onclick={stopRecording}
			>{m.video_recorder_stop()}</Button
		>
	</div>

	{#if isRecorded && videoUrl}
		<CardContent class="space-y-4">
			<video controls src={videoUrl} class="w-full rounded-lg shadow-sm" />
			<div class="flex gap-4">
				<Button onclick={uploadVideo} disabled={isUploading}>{m.upload()}</Button>
				<Button variant="outline" onclick={reset} disabled={isUploading}
					>{m.video_recorder_record_again()}</Button
				>
			</div>

			{#if isUploading}
				<div class="space-y-2">
					<p class="text-sm text-gray-500">
						{m.video_recorder_uploading({ progress: uploadProgress })}
					</p>
					<Progress value={uploadProgress} class="h-2" />
				</div>
			{/if}
		</CardContent>
	{/if}
</Card>
