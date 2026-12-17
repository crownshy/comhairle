// @vitest-environment jsdom
import { afterEach, describe, expect, it } from 'vitest';
import { inertOutside } from './inertOutside';

function element(id: string, children: HTMLElement[] = []): HTMLElement {
	const node = document.createElement('div');
	node.id = id;
	node.append(...children);
	return node;
}

afterEach(() => {
	document.body.replaceChildren();
});

describe('inertOutside', () => {
	it('leaves the kept elements and their ancestors usable and hides the rest', () => {
		const card = element('card');
		const pager = element('pager');
		const header = element('header');
		const sidebar = element('sidebar');
		const main = element('main', [header, card, pager]);
		document.body.append(sidebar, main);

		inertOutside([card, pager]);

		expect(sidebar.hasAttribute('inert')).toBe(true);
		expect(header.hasAttribute('inert')).toBe(true);
		expect(main.hasAttribute('inert')).toBe(false);
		expect(card.hasAttribute('inert')).toBe(false);
		expect(pager.hasAttribute('inert')).toBe(false);
	});

	it('restores only what it made inert', () => {
		const card = element('card');
		const alreadyInert = element('already');
		alreadyInert.setAttribute('inert', '');
		const other = element('other');
		document.body.append(card, alreadyInert, other);

		const restore = inertOutside([card]);
		restore();

		expect(other.hasAttribute('inert')).toBe(false);
		expect(alreadyInert.hasAttribute('inert')).toBe(true);
	});
});
