// Type declarations for gen-token-types.mjs, consumed by
// src/styles/gen-token-types.test.ts under tsc's strict mode.

export const SRC: string;
export const FOUNDATION_SRC: string;
export const OUT: string;

/**
 * Extracts every `--pv-*` custom-property name declared across the given CSS
 * source strings, deduped and sorted.
 */
export function extractTokenNames(cssTexts: string[]): string[];

/** Renders the tokens.d.ts file contents for a sorted, deduped token-name list. */
export function renderTokenTypesDts(sortedNames: string[]): string;

export const SCALE_OUT: string;
export const SPLASH_SRC: string;

export interface ScaleTables {
  spacing: Record<string, number>;
  text: Record<string, number>;
  rowHeight: Record<string, number>;
}

/** The runtime scale tables, read from the token CSS. */
export function extractScaleTables(tokensCss: string, foundationCss: string): ScaleTables;

/** Renders src/styles/tokens.scale.ts. */
export function renderScaleTs(tables: ScaleTables): string;

/** Every `--pv-*` name the HTML uses that no CSS source defines, sorted. */
export function findUndefinedTokenRefs(html: string, definedNames: string[]): string[];
