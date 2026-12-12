import { test } from 'node:test';
import assert from 'node:assert/strict';
import { selectOs } from '../src/components/download-detect.mjs';

test('Android on armv8l keeps the releases link', () => {
	assert.equal(
		selectOs({
			platform: 'Linux armv8l',
			userAgent: 'Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 Chrome/131.0 Mobile Safari/537.36',
			maxTouchPoints: 5,
		}),
		null,
	);
});

test('iPad reporting MacIntel with touch keeps the releases link', () => {
	assert.equal(
		selectOs({
			platform: 'MacIntel',
			userAgent: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 Version/18.0 Safari/605.1.15',
			maxTouchPoints: 5,
		}),
		null,
	);
});

test('Windows x64 picks Windows', () => {
	assert.equal(
		selectOs({
			platform: 'Win32',
			userAgent: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0 Safari/537.36',
			uaData: { platform: 'Windows', mobile: false, architecture: 'x86', bitness: '64' },
		}),
		'windows',
	);
});

test('Windows on ARM keeps the releases link', () => {
	assert.equal(
		selectOs({ platform: 'Win32', uaData: { platform: 'Windows', mobile: false, architecture: 'arm', bitness: '64' } }),
		null,
	);
});

test('macOS arm64 from UA hints picks macOS', () => {
	assert.equal(
		selectOs({
			platform: 'MacIntel',
			userAgent: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 Chrome/131.0 Safari/537.36',
			maxTouchPoints: 0,
			uaData: { platform: 'macOS', mobile: false, architecture: 'arm', bitness: '64' },
		}),
		'macos',
	);
});

test('Mac without UA hints keeps the releases link (Intel or unknown)', () => {
	assert.equal(
		selectOs({
			platform: 'MacIntel',
			userAgent: 'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Version/18.0 Safari/605.1.15',
			maxTouchPoints: 0,
		}),
		null,
	);
});

test('Linux x64 picks Linux', () => {
	assert.equal(
		selectOs({
			platform: 'Linux x86_64',
			userAgent: 'Mozilla/5.0 (X11; Linux x86_64; rv:133.0) Gecko/20100101 Firefox/133.0',
			maxTouchPoints: 0,
		}),
		'linux',
	);
});

test('Linux aarch64 keeps the releases link', () => {
	assert.equal(selectOs({ platform: 'Linux aarch64', userAgent: 'Mozilla/5.0 (X11; Linux aarch64)' }), null);
});

test('no UA hints and no platform keeps the releases link', () => {
	assert.equal(selectOs({}), null);
	assert.equal(selectOs(), null);
});

test('no UA hints, Windows x64 user agent still picks Windows', () => {
	assert.equal(
		selectOs({ platform: 'Win32', userAgent: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:133.0) Firefox/133.0' }),
		'windows',
	);
});
