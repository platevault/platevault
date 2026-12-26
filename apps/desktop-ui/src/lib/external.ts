/**
 * The hosts the UI itself talks to, in one place. The list is an allowlist: a
 * host is added here by a change that also updates the Privacy page and the
 * installer notice by hand, and no URL is ever built from user input beyond
 * the query string of a fixed endpoint (ADR 0010: untrusted input stops at the
 * documented boundaries).
 */

/** OpenStreetMap's standard tiles, which the site map loads once coordinates are set. */
export const OSM_TILE_URL = "https://tile.openstreetmap.org/{z}/{x}/{y}.png"

/** The copyright page OpenStreetMap's usage policy asks the map to link. */
export const OSM_COPYRIGHT_URL = "https://www.openstreetmap.org/copyright"

/** Nominatim's place search, behind the picker's Search button. */
export const NOMINATIM_SEARCH_URL = "https://nominatim.openstreetmap.org/search"

/** Nominatim's usage policy: at most one request per second per application, so the limit is shared by every field. */
export const PLACE_INTERVAL_MS = 1000
