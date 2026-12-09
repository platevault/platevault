// Release builds only (see lib.rs). Cancels the native WebKit/WebView2 menu
// (Reload / Inspect) in the capture phase, so it still happens when an app
// element stops propagation (data-table.tsx header). It only calls
// preventDefault: it never stops propagation, so app-owned menus still open.
window.addEventListener("contextmenu", (event) => event.preventDefault(), true);
