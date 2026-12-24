# lib

Shared, feature-free modules. Import each by its own path; there is no barrel. Look here before writing a helper.

| Concern | Module | Names |
| --- | --- | --- |
| External store | `store.ts` | `createStore` |
| Store in local storage, storage keys | `stored.ts` | `createPersisted`, `STORAGE_KEYS` |
| Display formatting | `format.ts` | `formatDecimal`, `formatDuration`, `formatBytes`, `formatCount`, `formatList`, `formatNight` |
| Capture times | `capture-time.ts` | `captureInstant`, `localCaptureTime`, `startText` |
| Messages and locales | `i18n.ts` | `m`, `msg`, `verbatim`, `nightRef`, `LOCALES` |
| View folder keywords | `keywords.ts` | `KEYWORD`, `keywordText` |
| Native path identity | `native-path.ts` | `pathKey`, `samePath`, `pathName`, `pathComponents` |
| Native path text | `path-text.ts` | `pathText`, `nameText` |
| Route search contract | `route-contract.ts` | `searchValidator`, `ROUTE_SEARCH`, `OVERLAY_SEARCH` |
| Time zones | `time-zone.ts` | `zoneIds`, `machineZone`, `offsetMinutes`, `suggestZone` |
| Calendar weeks | `week.ts` | `shiftNight`, `startOfWeek`, `dayOfWeek`, `WEEK_START` |
| Windowing | `virtual.ts` | `measureOrEstimate`, `keepMounted`, `spacing` |
| Class names | `utils.ts` | `cn` |
| Media query, element size | `use-media-query.ts`, `use-size.ts` | `useMediaQuery`, `useSize` |
