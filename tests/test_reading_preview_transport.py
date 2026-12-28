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
