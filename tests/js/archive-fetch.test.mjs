import test from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { gzipSync } from "node:zlib";
import { archiveFetch, archiveURL } from "../../site/assets/archive-fetch.mjs?v=archive-storage-v1";
import { verifiedJSON } from "../../site/assets/library-core.mjs?v=archive-storage-v1";

const repository = "the-omega-institute/trureturing-pages";
function entry(raw) {
  const key = createHash("sha256").update(raw).digest("hex");
  const blob = createHash("sha1").update("blob " + raw.length + "\0").update(raw).digest("hex");
  return { path: "data/library/" + key + ".json.gz", digest: "sha256:" + key,
    location: { commit: "a".repeat(40), blob, digest: "sha256:" + key, bytes: raw.length } };
}
test("published Git locations preserve original compressed bytes and the existing digest gate", async t => {
  const raw = gzipSync(Buffer.from('{"source":"original"}\n')), item = entry(raw);
  const base = "https://archive.test/verified/";
  let corrupt = false, metadata = 0;
  t.mock.method(globalThis, "fetch", async (url, options) => {
    if (url.pathname.endsWith("pages-archive-locations.v1.json")) {
      metadata++;
      return Response.json({ schema_version: "pages-archive-locations.v1", repository,
        objects: { [item.path]: item.location } });
    }
    assert.equal(url.origin, "https://raw.githubusercontent.com");
    assert.equal(url.pathname, "/" + repository + "/" + item.location.commit + "/" + item.path);
    assert.equal(options.credentials, "omit");
    assert.equal(options.redirect, "error");
    return new Response(corrupt ? Buffer.from("changed") : raw);
  });
  assert.deepEqual(await verifiedJSON(base, item), { source: "original" });
  corrupt = true;
  await assert.rejects(verifiedJSON(base, item), /digest mismatch/);
  assert.equal(metadata, 1);
});
test("an old or standalone site uses the original verified relative paths", async t => {
  const raw = gzipSync(Buffer.from('{"legacy":true}')), item = entry(raw);
  const base = "https://archive.test/legacy/";
  t.mock.method(globalThis, "fetch", async url => {
    if (url.pathname.endsWith("pages-archive-locations.v1.json")) return new Response("Missing", { status: 404 });
    assert.equal(url.href, new URL(item.path, base).href);
    return new Response(raw);
  });
  assert.deepEqual(await verifiedJSON(base, item), { legacy: true });
});
test("foreign storage identities and unavailable routing metadata never admit a replacement object", async t => {
  const raw = gzipSync(Buffer.from("{}")), item = entry(raw);
  let objects = 0;
  t.mock.method(globalThis, "fetch", async url => {
    if (!url.pathname.endsWith("pages-archive-locations.v1.json")) { objects++; throw new Error("No object request allowed"); }
    return Response.json({ schema_version: "pages-archive-locations.v1", repository: "foreign/repo",
      objects: { [item.path]: item.location } });
  });
  await assert.rejects(archiveFetch("https://archive.test/foreign/", item.path), /Invalid Pages archive/);
  t.mock.method(globalThis, "fetch", async () => new Response("Unavailable", { status: 503 }));
  await assert.rejects(archiveFetch("https://archive.test/unavailable/", item.path), /HTTP 503/);
  assert.equal(objects, 0);
});
test("a newly indexed observation refreshes routing without changing older object addresses", async t => {
  const old = entry(gzipSync(Buffer.from('{"old":1}'))), next = entry(gzipSync(Buffer.from('{"new":2}')));
  next.location.commit = "b".repeat(40);
  let count = 0;
  t.mock.method(globalThis, "fetch", async () => Response.json({
    schema_version: "pages-archive-locations.v1", repository,
    objects: ++count === 1 ? { [old.path]: old.location } : { [old.path]: old.location, [next.path]: next.location },
  }));
  const base = "https://archive.test/advance/";
  const previous = await archiveURL(base, old.path);
  assert.equal((await archiveURL(base, next.path)).pathname.includes("b".repeat(40)), true);
  assert.equal((await archiveURL(base, old.path)).href, previous.href);
  assert.equal(count, 2);
});
