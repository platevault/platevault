// Picks which desktop installer suits the visitor, or null to keep the
// generic releases link. Pure, so scripts/download-detect.test.mjs can run
// it under node --test.
//
// Shipped assets: Windows x64 (.exe), macOS Apple Silicon (.dmg) and Linux
// x64 (.AppImage). Anything else (mobile, ARM Windows or Linux, Intel Macs,
// or an architecture we cannot tell) returns null.
//
// `env` fields, all optional:
//   platform, userAgent, maxTouchPoints  -- from navigator
//   uaData: { platform, mobile, architecture, bitness }
//     -- navigator.userAgentData plus getHighEntropyValues() results

export const OS_ASSET = {
	windows: { label: 'Windows', suffix: '_x64-setup.exe' },
	macos: { label: 'macOS', suffix: '_aarch64.dmg' },
	linux: { label: 'Linux', suffix: '_amd64.AppImage' },
};

function isMobile({ platform = '', userAgent = '', maxTouchPoints = 0, uaData }) {
	if (uaData?.mobile) return true;
	const text = `${platform} ${userAgent} ${uaData?.platform ?? ''}`.toLowerCase();
	if (/android|iphone|ipad|ipod|\bios\b|mobile/.test(text)) return true;
	// iPadOS Safari reports a desktop Mac; only touch support gives it away.
	return platform === 'MacIntel' && maxTouchPoints > 1;
}

// 'x64', 'arm64', 'other' or null (unknown).
function architecture({ platform = '', userAgent = '', uaData }) {
	if (uaData?.architecture) {
		const bits64 = uaData.bitness === '64';
		if (uaData.architecture === 'x86') return bits64 ? 'x64' : 'other';
		if (uaData.architecture === 'arm') return bits64 ? 'arm64' : 'other';
		return 'other';
	}
	const text = `${platform} ${userAgent}`.toLowerCase();
	if (/aarch64|arm64|armv8|armv7|\barm/.test(text)) return 'other';
	if (/x86_64|x64|win64|wow64|amd64/.test(text)) return 'x64';
	return null;
}

export function selectOs(env = {}) {
	if (isMobile(env)) return null;
	const name = (env.uaData?.platform || env.platform || env.userAgent || '').toLowerCase();
	const arch = architecture(env);
	if (name.includes('win')) return arch === 'x64' ? 'windows' : null;
	// Mac browsers report "Intel" even on Apple Silicon, so only UA hints count.
	if (name.includes('mac')) {
		return env.uaData?.architecture === 'arm' && env.uaData?.bitness === '64' ? 'macos' : null;
	}
	if (name.includes('linux')) return arch === 'x64' ? 'linux' : null;
	return null;
}
