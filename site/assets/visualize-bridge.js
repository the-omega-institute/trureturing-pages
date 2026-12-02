/* Pages integration for the independently published Visualize collection. */
(function () {
  'use strict';
  const runtime = window.TRV;
  if (!runtime) return;
  const base = new URL('../', document.currentScript.src);
  const requested = new URLSearchParams(location.search).get('lang');
  runtime.setLang(requested === 'zh-CN' || requested === 'zh' ? 'zh' : 'en');
  function languageURL(url) {
    if (runtime.lang() === 'en') url.searchParams.delete('lang');
    else url.searchParams.set('lang', 'zh-CN');
    return url;
  }
  function cleanLocation() {
    const url = languageURL(new URL(location.href));
    if (url.href !== location.href) history.replaceState(history.state, '', url);
  }
  cleanLocation();
  runtime.onLang(cleanLocation);
  const home = document.querySelector('.hub .top .status');
  let atlas;
  if (home) {
    atlas = document.createElement('a');
    atlas.className = 'pill pages-atlas-link';
    home.prepend(atlas);
  }
  function updateHome() {
    if (!atlas) return;
    const url = new URL('../atlas', base);
    atlas.href = languageURL(url).href;
    atlas.textContent = runtime.L('← 理论图谱', '← Atlas');
  }
  updateHome();
  runtime.onLang(updateHome);
  // Capture dynamic registry links as well as the visualization's return link.
  for (const event of ['click', 'auxclick']) document.addEventListener(event, e => {
    const anchor = e.target.closest?.('a[href]');
    if (!anchor) return;
    const url = new URL(anchor.href);
    if (url.origin === base.origin && url.pathname.startsWith(base.pathname)) {
      anchor.href = languageURL(url).href;
    }
  }, true);
})();
