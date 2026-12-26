// Skip service worker on local Rust Studio daemon (127.0.0.1 / localhost) so updates never get stale-cached in Zen Browser.
if ('serviceWorker' in navigator) {
  if (location.hostname === '127.0.0.1' || location.hostname === 'localhost') {
    navigator.serviceWorker.getRegistrations().then((regs) => regs.forEach((r) => r.unregister())).catch(() => {});
  } else if (!window.claude && location.protocol === 'https:') {
    addEventListener('load', () => navigator.serviceWorker.register('sw.js').catch(() => {}));
  }
}
