/// Appends extra directives to the CSP Kit generated for the response.
/// Setting a new CSP header here would silently drop every other directive
/// (script-src, img-src, and friends), so we merge instead of replace.
export function appendToCsp(response: Response, directives: string) {
	const existing = response.headers.get('Content-Security-Policy');
	response.headers.set(
		'Content-Security-Policy',
		existing ? `${existing}; ${directives}` : directives
	);
}
