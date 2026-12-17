import { archiveFetch } from "./archive-fetch.mjs?v=public-inputs-v1";
const HASH = /^sha256:[a-f0-9]{64}$/;
const IMMUTABLE = /^data\/(?:library|architecture|atlas-startup|spaces|public-inputs)\/([a-f0-9]{64})\.json(?:\.gz)?$/;
const PACKED = /^data\/public-inputs\/([a-f0-9]{64})\.json\.gz$/;
const EVIDENCE = "data/atlas-lean-evidence.v1.json";
const TRUTH_EXPORT = "data/truth-export.v1.json";
const validPayload = (item, cap) => HASH.test(item?.digest) && PACKED.test(item.artifact) &&
  Number.isSafeInteger(item.bytes) && item.bytes > 0 && item.bytes <= cap;
const maps = new Map();
async function hash(bytes) {
  return "sha256:" + [...new Uint8Array(await crypto.subtle.digest("SHA-256", bytes))]
    .map(n => n.toString(16).padStart(2, "0")).join("");
}
function validate(value) {
  if (value?.schema_version !== "pages-public-inputs.v1" || !value.objects ||
      typeof value.objects !== "object" || Array.isArray(value.objects) ||
      Object.keys(value.objects).length > 10000) throw new Error("Invalid public input locations.");
  for (const [path, item] of Object.entries(value.objects)) {
    if (!/^(?:data\/[A-Za-z0-9_./-]+|release\/[a-f0-9]{64}\/relations\.v1)\.json$/.test(path) ||
        path.split("/").some(part => !part || part === "." || part === "..") || path.includes("\\") ||
        !validPayload(item, 512 * 1024 * 1024))
      throw new Error("Invalid public input binding.");
  }
  const objects = { ...value.objects };
  for (const [path, evidence] of [[EVIDENCE, value.atlas_evidence], [TRUTH_EXPORT, value.truth_export]]) {
    if (evidence === undefined) continue;
    if (Object.hasOwn(objects, path) || !HASH.test(evidence?.digest) ||
        !Array.isArray(evidence.parts) || evidence.parts.length < 2 || evidence.parts.length > 32 ||
        !evidence.parts.every(item => validPayload(item, 64 * 1024 * 1024)) ||
        evidence.parts.reduce((sum, item) => sum + item.bytes, 0) !== evidence.bytes)
      throw new Error("Invalid Atlas evidence parts.");
    objects[path] = evidence;
  }
  return objects;
}
async function locations(base, original, refresh) {
  const key = new URL(".", base).href, old = maps.get(key);
  if (!old || refresh || Date.now() - old.at > 60000) {
    const promise = original(new URL("data/pages-public-inputs.v1.json", base),
      { cache: "no-store", credentials: "same-origin" }).then(async response => {
      if (response.status === 404) return {};
      if (!response.ok) throw new Error("Public input locations HTTP " + response.status);
      return validate(await response.json());
    }).catch(error => { maps.delete(key); throw error; });
    maps.set(key, { at: Date.now(), promise });
  }
  return maps.get(key).promise;
}
async function originalArtifact(base, path, options, original) {
  const response = await archiveFetch(base, path, options, original);
  if (!response.ok) return response;
  const bytes = await response.arrayBuffer();
  if (await hash(bytes) !== "sha256:" + IMMUTABLE.exec(path)[1])
    throw new Error("Immutable public input digest mismatch.");
  return new Response(bytes, { headers: { "Content-Type": "application/octet-stream" } });
}
export async function mappedFetch(base, path, input, options = {}, original = globalThis.fetch) {
  // Existing Library, Architecture and startup consumers verify these exact
  // bytes. Preserve their response stream instead of buffering and hashing it twice.
  if (IMMUTABLE.test(path)) return archiveFetch(base, path, options, original);
  const objects = await locations(base, original, options.cache === "reload");
  if (!Object.hasOwn(objects, path)) return original(input, options);
  const item = objects[path];
  let bytes;
  if ((path === EVIDENCE || path === TRUTH_EXPORT) && item.parts && !item.artifact) {
    const joined = new Uint8Array(item.bytes);
    let offset = 0;
    for (const part of item.parts) {
      joined.set(new Uint8Array(await unpack(base, part, input, options, original)), offset);
      offset += part.bytes;
    }
    if (await hash(joined) !== item.digest) throw new Error("Atlas evidence digest mismatch.");
    bytes = joined;
  } else {
    bytes = await unpack(base, item, input, options, original);
  }
  return new Response(bytes, { headers: { "Content-Type": "application/json" } });
}
async function unpack(base, item, input, options, original) {
  const response = await originalArtifact(base, item.artifact, {
    signal: options.signal || input?.signal, cache: options.cache,
  }, original);
  if (!response.ok) throw new Error("Compressed public input HTTP " + response.status);
  const stream = response.body.pipeThrough(new DecompressionStream("gzip"));
  const reader = stream.getReader(), chunks = [];
  let size = 0;
  for (;;) {
    const part = await reader.read();
    if (part.done) break;
    size += part.value.byteLength;
    if (size > item.bytes) { await reader.cancel(); throw new Error("Public input expansion exceeds bound."); }
    chunks.push(part.value);
  }
  const bytes = await new Blob(chunks).arrayBuffer();
  if (size !== item.bytes || await hash(bytes) !== item.digest)
    throw new Error("Original public input digest mismatch.");
  return bytes;
}
