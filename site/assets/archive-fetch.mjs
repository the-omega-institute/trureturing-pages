// Transport adapter. Existing consumers still verify each original SHA-256,
// snapshot schema and release binding after reading these exact bytes.
const REPOSITORY = "the-omega-institute/trureturing-pages";
const maps = new Map();
const coordinate = /^data\/(?:architecture|library|atlas-startup|spaces|public-inputs)\/([a-f0-9]{64})\.json(?:\.gz)?$/;

function validate(value) {
  if (value?.schema_version !== "pages-archive-locations.v1" ||
      value.repository !== REPOSITORY || !value.objects ||
      Array.isArray(value.objects) || typeof value.objects !== "object")
    throw new Error("Invalid Pages archive locations.");
  for (const [path, item] of Object.entries(value.objects)) {
    const match = coordinate.exec(path);
    if (!match || item?.digest !== "sha256:" + match[1] ||
        !/^[a-f0-9]{40}$/.test(item.commit) || !/^[a-f0-9]{40}$/.test(item.blob) ||
        !Number.isSafeInteger(item.bytes) || item.bytes < 1 || item.bytes > 100000000)
      throw new Error("Invalid archive object binding.");
  }
  return value.objects;
}
async function locations(base, transport) {
  const key = new URL(".", base).href;
  if (!maps.has(key)) {
    const request = (async () => {
      const response = await transport(new URL("data/pages-archive-locations.v1.json", base),
        { cache: "no-store", credentials: "same-origin" });
      if (response.status === 404) return null;
      if (!response.ok) throw new Error("Archive locations HTTP " + response.status);
      return validate(await response.json());
    })().catch((error) => { maps.delete(key); throw error; });
    maps.set(key, request);
  }
  return maps.get(key);
}
export async function archiveURL(base, path, transport = globalThis.fetch) {
  if (!coordinate.test(path)) throw new Error("Invalid immutable archive path.");
  let index = await locations(base, transport);
  if (index && Object.keys(index).length && !Object.hasOwn(index, path)) {
    maps.delete(new URL(".", base).href);
    index = await locations(base, transport);
  }
  if (!index || !Object.keys(index).length) return new URL(path, base);
  const item = index[path];
  if (!item) throw new Error("Published archive location missing.");
  return new URL("https://raw.githubusercontent.com/" + REPOSITORY + "/" + item.commit + "/" + path);
}
export async function archiveFetch(base, path, options = {}, transport = globalThis.fetch) {
  const target = await archiveURL(base, path, transport);
  if (target.hostname === "raw.githubusercontent.com")
    return transport(target, { signal: options.signal, cache: options.cache,
      credentials: "omit", mode: "cors", redirect: "error" });
  return transport(target, options);
}
