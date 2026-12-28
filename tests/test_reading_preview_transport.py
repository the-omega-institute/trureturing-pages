import base64
import gzip
from hashlib import sha256
import io
import json
from pathlib import Path
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from tools import build_reading_preview as preview


class Response(io.BytesIO):
    def __init__(self, body, encoding=None):
        super().__init__(body)
        self.headers = {} if encoding is None else {'Content-Encoding': encoding}


class ReadingPreviewTransportTests(unittest.TestCase):
    def test_library_window_covers_early_playback_and_recent_comparisons_once(self):
        entries = [{'digest': f'sha256:{i:064x}'} for i in range(20)]
        for count in range(1, 12):
            self.assertEqual(preview.preview_library_entries(entries[:count]), entries[:count])
        self.assertEqual(preview.preview_library_entries(entries), entries[:3] + entries[12:])

    def test_preview_binds_live_indexes_before_fetching_large_or_archived_data(self):
        release = 'sha256:' + '1' * 64
        digest = 'sha256:' + '2' * 64
        binding = {'truth_release_digest': release, 'atlas_graph_digest': digest}
        history = {'current_truth_release_digest': release, 'entries': [
            {**binding, 'digest': digest, 'path': f'data/library/{digest[7:]}.json.gz'}]}
        library = 'data/library-history.v1.json'
        manifest = 'data/pages-atlas-manifest.v1.json'
        startup = 'data/atlas-startup.v1.json'
        architecture = 'data/architecture-history.v1.json'
        graph = 'data/pages-atlas-view.v1.json'
        indexes = {
            library: {**history, 'schema_version': 'pages-library-history.v1'},
            manifest: {**binding, 'schema_version': 'pages-atlas-manifest.v1'},
            startup: binding,
            architecture: {**history, 'schema_version': 'pages-architecture-history.v1'},
        }
        for path, replacement, error in [
            (startup, {'truth_release_digest': digest}, 'Startup binding mismatch'),
            (startup, {'atlas_graph_digest': release}, 'Startup binding mismatch'),
            (architecture, {'current_truth_release_digest': digest}, 'Architecture history binding mismatch'),
            (None, {}, 'Artifact digest mismatch'),
        ]:
            calls = []
            def download(name):
                calls.append(name)
                # The graph is deliberately corrupt. A coherent set of live
                # indexes must still reject it at the original digest check.
                value = dict(indexes.get(name, {}))
                if name == path:
                    value.update(replacement)
                raw = json.dumps(value).encode()
                return raw, len(raw)

            with self.subTest(path=path, replacement=replacement), TemporaryDirectory() as root, \
                 patch.dict(preview.os.environ, {'PAGES_PREVIEW_CACHE': ''}), \
                 patch.object(preview.shutil, 'copytree'), patch('lib.visualize.mount_visualize'), \
                 patch.object(preview, 'download', side_effect=download):
                with self.assertRaisesRegex(ValueError, error):
                    preview.build(Path(root) / 'preview')
                if path is None:
                    self.assertCountEqual(calls[:-1], indexes)
                    self.assertEqual(calls[-1], graph)
                else:
                    self.assertNotIn(graph, calls)

    def test_preview_restores_exact_architecture_bytes_and_downloads_only_misses(self):
        graph = 'sha256:' + 'a' * 64
        entries, files = [], {}
        for letter in '12345':
            binding = {'truth_release_digest': 'sha256:' + letter * 64, 'atlas_graph_digest': graph}
            raw = (json.dumps({**binding, 'schema_version': 'pages-architecture-snapshot.v1',
                               'nodes': [{'title': 'α'}]}, ensure_ascii=False, indent=2) + '\n').encode()
            key = sha256(raw).hexdigest()
            path = f'data/architecture/{key}.json'
            entries.append({**binding, 'path': path, 'digest': 'sha256:' + key})
            files[path] = raw

        with TemporaryDirectory() as root:
            cache = Path(root) / 'cache'
            (cache / 'data/architecture').mkdir(parents=True)
            for i, entry in enumerate(entries):
                if i != 1:
                    path = entry['path']
                    (cache / path).write_bytes(b'stale' if i == 3 else files[path])
            for enabled in (True, False):
                output = Path(root) / str(enabled)
                (output / 'data').mkdir(parents=True)
                downloaded = []
                def acquire(path, digest, *, use_cache):
                    self.assertFalse(use_cache)
                    self.assertEqual(digest, 'sha256:' + sha256(files[path]).hexdigest())
                    downloaded.append(path)
                    (output / path).parent.mkdir(parents=True, exist_ok=True)
                    (output / path).write_bytes(files[path])
                    return files[path]
                with patch.dict(preview.os.environ, {'PAGES_PREVIEW_CACHE': str(cache) if enabled else ''}):
                    count = preview.prepare_architecture(entries, output, acquire)
                self.assertEqual(count, 3 if enabled else 0)
                self.assertEqual(downloaded, [e['path'] for e in (entries[1::2] if enabled else entries)])
                for path, raw in files.items():
                    self.assertEqual((output / path).read_bytes(), raw)

            crossed = dict(entries[0], atlas_graph_digest='sha256:' + 'b' * 64)
            broken = Path(root) / 'bad'
            (broken / 'data').mkdir(parents=True)
            with patch.dict(preview.os.environ, {'PAGES_PREVIEW_CACHE': str(cache)}):
                with self.assertRaisesRegex(ValueError, 'Architecture snapshot binding mismatch'):
                    preview.prepare_architecture([crossed], broken, self.fail)
            with patch.dict(preview.os.environ, {'PAGES_PREVIEW_CACHE': ''}):
                with self.assertRaisesRegex(ValueError, 'Architecture snapshot binding mismatch'):
                    preview.prepare_architecture([crossed], broken, lambda path, *a, **kw: files[path])

    def test_preview_verifies_prior_library_documents_and_renders_only_the_latest(self):
        entries, files = [], {}
        for letter in '123':
            binding = {'truth_release_digest': 'sha256:' + letter * 64,
                       'atlas_graph_digest': 'sha256:' + 'a' * 64}
            snapshot = {**binding, 'schema_version': 'pages-library-snapshot.v1',
                        'graph': {'source_snapshot': {'truth_release_digest': binding['truth_release_digest']}}}
            raw = gzip.compress(json.dumps(snapshot).encode())
            key = sha256(raw).hexdigest()
            path = f'data/library/{key}.json.gz'
            entries.append({**binding, 'path': path, 'digest': 'sha256:' + key})
            files[path] = raw
        seen = []
        def acquire(path, digest):
            seen.append(path)
            return files[path]
        with patch.object(preview, 'archive_json', wraps=preview.archive_json) as materialize:
            self.assertEqual(preview.prepare_library(entries, acquire), snapshot)
            materialize.assert_called_once_with(entries[-1], files[entries[-1]['path']])
            self.assertEqual(seen, list(files))
        for i in range(len(entries)):
            crossed = entries.copy()
            crossed[i] = dict(entries[i], truth_release_digest='sha256:' + 'f' * 64)
            with self.assertRaisesRegex(ValueError, 'Archived snapshot binding mismatch'):
                preview.prepare_library(crossed, acquire)

    def test_startup_batch_restores_verified_artifacts_without_network_and_bounds_misses(self):
        with TemporaryDirectory() as root:
            cache = Path(root) / "cache"
            (cache / "data/atlas-startup").mkdir(parents=True)
            def artifact(label):
                raw = gzip.compress(label.encode())
                key = sha256(raw).hexdigest()
                path = f"data/atlas-startup/{key}.json.gz"
                (cache / path).write_bytes(raw)
                return {"path": path, "bytes": len(raw), "digest": "sha256:" + key}

            graph, layout = artifact("graph"), artifact("layout")
            entries = [graph, layout, artifact("fast graph"), artifact("fast layout")]
            entries.extend(artifact(str(i)) for i in range(64))
            startup = {"graph": graph, "layout": layout, "fast": {
                "graph": entries[2], "layout": entries[3], "details": entries[4:]}}
            site = Path(root) / "site"
            (site / "data").mkdir(parents=True)
            with patch.dict(preview.os.environ, {"PAGES_PREVIEW_CACHE": str(cache)}):
                self.assertEqual(preview.prepare_startup(startup, site, 0), (0, 68))
                for entry in entries:
                    path = entry["path"]
                    self.assertEqual((cache / path).read_bytes(), (site / path).read_bytes())
                with self.assertRaises(ValueError):
                    preview.prepare_startup(startup, site, 0)
                for case, stale in (("absent", None), ("changed", b"wrong")):
                    broken = Path(root) / case
                    (broken / "data").mkdir(parents=True)
                    path = graph["path"]
                    if stale is None:
                        (cache / path).unlink()
                    else:
                        (cache / path).write_bytes(stale)
                    with self.assertRaisesRegex(ValueError, "budget exhausted"):
                        preview.prepare_startup(startup, broken, 0)
                    self.assertFalse((broken / path).exists())

    def test_startup_batch_rejects_crossed_coordinates_wrong_lengths_and_links(self):
        raw = gzip.compress(b'{"graph":[]}')
        digest = sha256(raw).hexdigest()
        path = f"data/atlas-startup/{digest}.json.gz"
        entry = {"path": path, "digest": "sha256:" + digest, "bytes": len(raw)}
        with TemporaryDirectory() as root:
            cache = Path(root) / "cache"
            (cache / "data/atlas-startup").mkdir(parents=True)
            (cache / path).write_bytes(raw)
            with patch.dict(preview.os.environ, {"PAGES_PREVIEW_CACHE": str(cache)}):
                for i, change in enumerate([
                    {"digest": "sha256:" + "0" * 64}, {"path": path[:-3]},
                    {"path": path.replace("atlas-startup", "library")},
                    {"path": path.replace("data/", "data/../data/")},
                    {"bytes": len(raw) + 1}, {"bytes": 100_000_001}, {"bytes": 0},
                ]):
                    site = Path(root) / str(i)
                    (site / "data").mkdir(parents=True)
                    item = dict(entry, **change)
                    with self.subTest(change=change), self.assertRaises(ValueError):
                        preview.prepare_startup({"graph": item, "layout": item}, site, 0)
                    self.assertFalse((site / path).exists())
                site = Path(root) / "linked"
                site.mkdir()
                (site / "data").symlink_to(cache / "data", target_is_directory=True)
                with self.assertRaisesRegex(ValueError, "symlinks"):
                    preview.prepare_startup({"graph": entry, "layout": entry}, site, 0)
                self.assertEqual((cache / path).read_bytes(), raw)

    def test_native_graph_transport_counts_compressed_network_bytes_before_expansion(self):
        artifact = b'{"original":"' + b'x' * 10000 + b'"}\n'
        transferred = len(gzip.compress(artifact)) + 321
        report = SimpleNamespace(stdout=json.dumps({
            'payload_base64': base64.b64encode(artifact).decode(),
            'network_bytes': transferred,
        }).encode())
        with patch.object(preview, 'native_archive_binary', return_value='/tmp/pages-archive-cache'), \
             patch.object(preview.subprocess, 'run', return_value=report):
            self.assertEqual(preview.download('data/pages-atlas-view.v1.json'), (artifact, transferred))
        self.assertLess(transferred, len(artifact))

    def test_native_archive_transport_preserves_gzip_and_counts_all_network_bytes(self):
        artifact = gzip.compress(b'{"immutable":"snapshot"}')
        path = 'data/library/' + sha256(artifact).hexdigest() + '.json.gz'
        transferred = len(artifact) + 1234
        def response(count):
            return SimpleNamespace(stdout=json.dumps({
                'payload_base64': base64.b64encode(artifact).decode(),
                'network_bytes': count,
            }).encode())
        with patch.object(preview, 'native_archive_binary', return_value='/tmp/pages-archive-cache'), \
             patch.object(preview.subprocess, 'run', return_value=response(transferred)) as request:
            self.assertEqual(preview.download(path), (artifact, transferred))
            self.assertEqual(request.call_args.args[0], [
                '/tmp/pages-archive-store', 'fetch-report', preview.BASE, path])
        for invalid in (0, -1, preview.MAX_TRANSFER_BYTES + 1, True):
            with self.subTest(network_bytes=invalid), \
                 patch.object(preview, 'native_archive_binary', return_value='/tmp/pages-archive-cache'), \
                 patch.object(preview.subprocess, 'run', return_value=response(invalid)):
                with self.assertRaisesRegex(ValueError, 'Preview input budget exceeded'):
                    preview.download(path)

    def test_requests_compression_and_restores_exact_artifact_bytes(self):
        artifact = b'{"graph":"' + b'x' * 10000 + b'"}\n'
        transport = gzip.compress(artifact)
        with patch.object(preview, 'urlopen', return_value=Response(transport, 'gzip')) as request, \
             patch.object(preview, 'MAX_TRANSFER_BYTES', 1024):
            raw, transferred = preview.download('data/pages-atlas-manifest.v1.json')
        self.assertEqual(raw, artifact)
        self.assertEqual(sha256(raw).hexdigest(), sha256(artifact).hexdigest())
        self.assertEqual(transferred, len(transport))
        self.assertEqual(request.call_args.args[0].get_header('Accept-encoding'), 'gzip')
        self.assertEqual(request.call_args.args[0].get_header('User-agent'), 'trureturing-pages-preview/1.0')

    def test_http_decoding_preserves_a_gzip_artifacts_own_compression(self):
        artifact = gzip.compress(b'{"immutable":"snapshot"}')
        with patch.object(preview, 'urlopen', return_value=Response(gzip.compress(artifact), 'gzip')):
            raw, transferred = preview.download('data/library/immutable.json.gz')
        self.assertEqual(raw, artifact)
        self.assertEqual(gzip.decompress(raw), b'{"immutable":"snapshot"}')

    def test_uncompressed_http_response_preserves_bytes(self):
        artifact = b'{"manifest":"identity"}'
        with patch.object(preview, 'urlopen', return_value=Response(artifact)):
            self.assertEqual(preview.download('data/manifest.json'), (artifact, len(artifact)))

    def test_transfer_and_expansion_budgets_fail_closed(self):
        with patch.object(preview, 'urlopen', return_value=Response(b'x' * 101)), \
             patch.object(preview, 'MAX_TRANSFER_BYTES', 100):
            with self.assertRaisesRegex(ValueError, 'Preview input budget exceeded: data/too-large.json'):
                preview.download('data/too-large.json')
        with patch.object(preview, 'urlopen', return_value=Response(gzip.compress(b'x' * 101), 'gzip')), \
             patch.object(preview, 'MAX_FILE_BYTES', 100):
            with self.assertRaisesRegex(ValueError, 'expanded artifact budget exceeded'):
                preview.download('data/compression-bomb.json')

    def test_invalid_and_unrequested_encodings_fail_closed(self):
        with patch.object(preview, 'urlopen', return_value=Response(b'not gzip', 'gzip')):
            with self.assertRaises(OSError):
                preview.download('data/corrupt.json')
        with patch.object(preview, 'urlopen', return_value=Response(b'encoded', 'br')):
            with self.assertRaisesRegex(ValueError, 'Unsupported preview HTTP content encoding'):
                preview.download('data/unrequested.json')


if __name__ == '__main__':
    unittest.main()
