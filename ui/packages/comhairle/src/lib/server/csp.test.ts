import { describe, it, expect } from 'vitest';
import { appendToCsp } from './csp';

describe('appendToCsp', () => {
	it('appends directives to an existing CSP, preserving all other directives', () => {
		const response = new Response(null, {
			headers: {
				'Content-Security-Policy':
					"default-src 'self'; script-src 'self'; img-src 'self' data:"
			}
		});

		appendToCsp(response, "frame-ancestors 'self'");

		expect(response.headers.get('Content-Security-Policy')).toBe(
			"default-src 'self'; script-src 'self'; img-src 'self' data:; frame-ancestors 'self'"
		);
	});

	it('sets the header when the response has no CSP yet', () => {
		const response = new Response();

		appendToCsp(response, 'frame-ancestors *');

		expect(response.headers.get('Content-Security-Policy')).toBe('frame-ancestors *');
	});

	it('keeps the nonce in Kit-generated CSPs so script-src still works', () => {
		const response = new Response(null, {
			headers: {
				'Content-Security-Policy':
					"default-src 'self'; script-src 'nonce-abc123'; style-src 'self' 'unsafe-inline'"
			}
		});

		appendToCsp(response, "frame-ancestors 'self' analytics.example.com");

		const csp = response.headers.get('Content-Security-Policy');
		expect(csp).toContain("script-src 'nonce-abc123'");
		expect(csp).toContain("frame-ancestors 'self' analytics.example.com");
	});
});
