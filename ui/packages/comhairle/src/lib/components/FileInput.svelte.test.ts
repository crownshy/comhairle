// @vitest-environment jsdom
import { afterEach, expect, it, vi } from 'vitest';
import { flushSync, mount, unmount } from 'svelte';
import FileInput from './FileInput.svelte';

let component: ReturnType<typeof mount> | undefined;

afterEach(async () => {
	if (component) await unmount(component);
	component = undefined;
	document.body.replaceChildren();
});

it('notifies the caller when a new selection is invalid', () => {
	const onfile = vi.fn();
	const oninvalidfile = vi.fn();
	component = mount(FileInput, {
		target: document.body,
		props: { name: 'file', accept: '.json', onfile, oninvalidfile }
	});
	flushSync();

	const input = document.querySelector('input[type=file]')!;
	const file = new File(['{}'], 'step.json');
	Object.defineProperty(input, 'files', { configurable: true, value: [file] });
	input.dispatchEvent(new Event('change', { bubbles: true }));
	expect(onfile).toHaveBeenCalledWith(file);

	Object.defineProperty(input, 'files', {
		configurable: true,
		value: [new File([''], 'bad.txt')]
	});
	input.dispatchEvent(new Event('change', { bubbles: true }));
	expect(oninvalidfile).toHaveBeenCalledOnce();
	expect(onfile).toHaveBeenCalledOnce();
});
