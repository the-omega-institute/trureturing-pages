import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { gzipSync } from "node:zlib";
import { mappedFetch } from "../../site/assets/public-input-fetch.mjs";
const digest = raw => "sha256:" + createHash("sha256").update(raw).digest("hex");
function fixture() {
  const raw = Buffer.from('{\n  "original": "verified graph"\n}\n'), gzip = gzipSync(raw);
  const artifact = "data/public-inputs/" + digest(gzip).slice(7) + ".json.gz";
  return { raw, gzip, artifact, item: { digest: digest(raw), bytes: raw.length, artifact } };
}
test("compressed graph transport restores exact original bytes while ordinary APIs keep their response", async t => {
  const f = fixture(), base = "https://inputs.test/first/";
  let rawReads = 0;
  const original = async (url, options) => {
    url = new URL(url, base);
    if (url.pathname.endsWith("pages-public-inputs.v1.json"))
      return Response.json({ schema_version: "pages-public-inputs.v1", objects: { "data/pages-atlas-view.v1.json": f.item } });
    if (url.pathname.endsWith("pages-archive-locations.v1.json")) return new Response("", { status: 404 });
    if (url.pathname.endsWith(f.artifact)) { rawReads++; return new Response(f.gzip); }
    return Response.json({ api: true });
  };
  t.mock.method(globalThis, "fetch", () => { throw new Error("Adapter must use the unwrapped transport"); });
  const response = await mappedFetch(base, "data/pages-atlas-view.v1.json", "original.json", {}, original);
  assert.deepEqual(Buffer.from(await response.arrayBuffer()), f.raw);
  assert.equal(rawReads, 1);
  assert.deepEqual(await (await mappedFetch(base, "api/v1/index.json", "api/v1/index.json", {}, original)).json(), { api: true });
});
test("corrupt compressed bytes, expansion and original digest mismatches fail closed", async () => {
  for (const fault of ["compressed", "expanded", "original"]) {
    const f = fixture(), base = "https://inputs.test/" + fault + "/";
    if (fault === "expanded") f.item.bytes--;
    if (fault === "original") f.item.digest = "sha256:" + "f".repeat(64);
    const original = async url => {
      url = new URL(url, base);
      if (url.pathname.endsWith("pages-public-inputs.v1.json"))
        return Response.json({ schema_version: "pages-public-inputs.v1", objects: { "data/source.json": f.item } });
      if (url.pathname.endsWith("pages-archive-locations.v1.json")) return new Response("", { status: 404 });
      return new Response(fault === "compressed" ? Buffer.from("bad") : f.gzip);
    };
    await assert.rejects(mappedFetch(base, "data/source.json", "original", {}, original), /digest mismatch|expansion exceeds/);
  }
});
test("foreign paths and unavailable map metadata cannot redirect a public graph read", async () => {
  const f = fixture();
  for (const bad of ["../../private.json", "data/../private.json", "https://foreign/data/a.json"]) {
    let reads = 0;
    const original = async () => { reads++; return Response.json({schema_version:"pages-public-inputs.v1",objects:{[bad]:f.item}}); };
    await assert.rejects(mappedFetch("https://inputs.test/" + reads + bad.length + "/", "data/source.json", "original", {cache:"reload"}, original), /Invalid public input/);
    assert.equal(reads,1);
  }
  await assert.rejects(mappedFetch("https://inputs.test/unavailable/", "data/source.json", "original", {},
    async () => new Response("", {status:503})), /HTTP 503/);
});
