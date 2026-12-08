// Install before page scripts; consumers receive the original verified bytes.
(() => {
  const script = new URL(document.currentScript.src);
  const root = new URL("../", script);
  const original = globalThis.fetch.bind(globalThis);
  let adapter;
  globalThis.fetch = (input, options) => {
    const url = new URL(typeof input === "string" || input instanceof URL ? input : input.url, document.baseURI);
    const path = url.pathname.startsWith(root.pathname) ? url.pathname.slice(root.pathname.length) : "";
    const method = options?.method || input?.method || "GET";
    if (url.origin !== root.origin || method.toUpperCase() !== "GET" ||
        !/^(?:data\/|release\/)[^?#]+\.json(?:\.gz)?$/.test(path) ||
        /\/pages-(?:archive-locations|public-inputs)\.v1\.json$/.test(url.pathname))
      return original(input, options);
    adapter ||= import(new URL("public-input-fetch.mjs?v=public-inputs-v1", script));
    return adapter.then(({ mappedFetch }) => mappedFetch(root, path, input, options, original));
  };
})();
