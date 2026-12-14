const boot = new URL(import.meta.url);
const glue = new URL('./df_battlefield.js', boot);
const wasm = new URL('./df_battlefield_bg.wasm', boot);
// Keep the package tag for old bookmarks. A latest load must never reuse
// an hour-cached renderer, even after replacing a build under the same tag.
const rev = new URL(location.href).searchParams.get('rev');
if (rev === 'latest' || /^\d{1,12}$/.test(rev)) {
    const key = rev === 'latest' ? `latest-${performance.timeOrigin}-${performance.now()}` : rev;
    boot.searchParams.set('rev', key);
    for (const link of document.querySelectorAll('link[rel="stylesheet"]')) {
        const css = new URL(link.href);
        if (css.origin !== boot.origin || !css.pathname.startsWith(new URL('.', boot).pathname)) continue;
        css.searchParams.set('rev', key);
        link.href = css.href;
    }
}
glue.search = wasm.search = boot.search;

const { default: init } = await import(glue.href);
await init({ module_or_path: wasm });
