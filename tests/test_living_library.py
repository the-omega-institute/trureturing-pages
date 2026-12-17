import copy
from http.client import IncompleteRead
from io import BytesIO
import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import MagicMock, patch
from urllib.error import HTTPError, URLError

from lib import living_library
from lib.living_library import SECTIONS, MARKDOWN, archive_json, build_library, content_timeline, create_snapshot, digest, parse_problem
from lib.knowledge_pages import stable_file_name


def problem_source():
    return "---\nslug: test-question\nbibkey: source\narxiv_id: 2405.02727\ntriage: theorem\nmotivation_gids:\n  - A\n---\n# Test question\n\n" + "\n\n".join(f"## {name}\n\nA proposed step, not a completed proof." for name in SECTIONS)


def graph(letter="a"):
    return {"source_snapshot": {"truth_release_digest": "sha256:" + letter * 64, "source_commit": letter * 40}, "nodes": [{"id": "A", "title": "Foundation", "kind": "truth", "domain": "Digit", "repo_path": "A.lean", "status": "Closed", "state": "closed"}], "edges": []}


class RemoteHistoryReadTests(unittest.TestCase):
    def test_transient_server_failure_and_timeout_recover_the_same_history(self):
        unavailable = HTTPError('https://example.test/', 503, 'Unavailable', {}, None)
        history = b'{"entries":[{"digest":"preserved"}]}'
        with patch.object(living_library, 'urlopen', side_effect=[unavailable, TimeoutError(), BytesIO(history)]) as read, \
             patch.object(living_library.time, 'sleep') as sleep:
            self.assertEqual(living_library.read_remote('https://example.test/pages/', 'data/history.json?reconcile=abc', True), history)
        self.assertEqual(read.call_count, 3)
        requests = [call.args[0] for call in read.call_args_list]
        self.assertTrue(all(request.full_url == requests[0].full_url for request in requests))
        self.assertTrue(all(request.get_header('User-agent') == requests[0].get_header('User-agent') for request in requests))
        self.assertEqual(requests[0].full_url, 'https://example.test/pages/data/history.json?reconcile=abc')
        self.assertEqual(requests[0].get_header('User-agent'), living_library.REMOTE_USER_AGENT)
        self.assertEqual([call.args[0] for call in sleep.call_args_list], [1, 2])

    def test_interrupted_body_is_discarded_before_retry(self):
        partial = MagicMock()
        partial.__enter__.return_value.read.side_effect = IncompleteRead(b'partial', 10)
        with patch.object(living_library, 'urlopen', side_effect=[partial, BytesIO(b'complete')]), \
             patch.object(living_library.time, 'sleep'):
            self.assertEqual(living_library.read_remote('https://example.test/', 'snapshot.json.gz'), b'complete')
        partial.__exit__.assert_called_once()

    def test_persistent_transport_failure_is_never_empty_history(self):
        for error in (HTTPError('https://example.test/', 503, 'Unavailable', {}, None),
                      URLError(TimeoutError()), ConnectionResetError()):
            with self.subTest(error=type(error).__name__), \
                 patch.object(living_library, 'urlopen', side_effect=error) as read, \
                 patch.object(living_library.time, 'sleep') as sleep:
                with self.assertRaises(type(error)):
                    living_library.read_remote('https://example.test/', 'history.json', True)
                self.assertEqual(read.call_count, 3)
                self.assertEqual(sleep.call_count, 2)

    def test_missing_optional_history_and_permanent_errors_are_not_retried(self):
        for code, optional in ((401, True), (403, True), (404, True), (404, False), (422, True)):
            error = HTTPError('https://example.test/', code, 'Permanent', {}, None)
            with self.subTest(code=code, optional=optional), patch.object(living_library, 'urlopen', side_effect=error) as read, \
                 patch.object(living_library.time, 'sleep') as sleep:
                if code == 404 and optional:
                    self.assertIsNone(living_library.read_remote('https://example.test/', 'history.json', optional))
                else:
                    with self.assertRaises(HTTPError):
                        living_library.read_remote('https://example.test/', 'history.json', optional)
                self.assertEqual(read.call_count, 1)
                sleep.assert_not_called()


class LivingLibraryTests(unittest.TestCase):
    def test_parallel_verification_respects_local_files_misses_and_rechecks_staged_bytes(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            cache, site = root / "cache", root / "site"
            entries, files = [], {}
            for letter in "abcdef":
                value = create_snapshot(graph(letter), "sha256:" + letter * 64, [], {})
                raw = living_library.compress(json.dumps(value).encode())
                path = "data/library/" + digest(raw)[7:] + ".json.gz"
                entries.append({"path": path, "digest": digest(raw),
                                "truth_release_digest": value["truth_release_digest"],
                                "atlas_graph_digest": value["atlas_graph_digest"]})
                files[path] = raw
                if letter == "a":
                    living_library.write_bytes(site / path, raw)
                    living_library.write_bytes(cache / path, b"stale")
                elif letter != "c":
                    living_library.write_bytes(cache / path, raw)

            def verify(target, rows=entries):
                return list(living_library.iter_archives(rows, target, "https://www.trureturing.org/",
                                                         restore=True, latest_only=True))

            with patch.dict(os.environ, {"PAGES_ARCHIVE_CACHE": str(cache)}), \
                 patch.object(living_library, "read_remote", side_effect=lambda base, path: files[path]):
                living_library.native_archive_binary()
                with patch.object(subprocess, "run", wraps=subprocess.run) as run:
                    self.assertEqual(verify(site)[0][0], entries[-1])
                    calls = [call.args[0][1:3] for call in run.call_args_list]
                    self.assertEqual(calls, [["verify-cached-snapshots", str(cache)],
                                             ["verify-snapshot", entries[0]["path"]],
                                             ["verify-snapshot", entries[2]["path"]]])
                for path, raw in files.items():
                    self.assertEqual((site / path).read_bytes(), raw)
                wrong = dict(entries[1], atlas_graph_digest=entries[0]["atlas_graph_digest"])
                with self.assertRaisesRegex(ValueError, "identity"):
                    verify(root / "foreign", [wrong, entries[-1]])
                path = entries[1]["path"]
                files[path] = b"replaced after batch verification"
                with self.assertRaisesRegex(ValueError, "failed verification"):
                    verify(root / "replaced", entries[1:])
                self.assertFalse((root / "replaced" / path).exists())
                (cache / path).write_bytes(b"corrupt")
                with self.assertRaisesRegex(ValueError, "cached immutable archive"):
                    verify(root / "corrupt", entries[1:])

    def test_incremental_archive_restores_all_bytes_and_materializes_only_the_tip(self):
        def entry_for(snapshot, raw, suffix):
            return {"path": "data/library/" + digest(raw)[7:] + suffix, "digest": digest(raw),
                    "truth_release_digest": snapshot["truth_release_digest"],
                    "atlas_graph_digest": snapshot["atlas_graph_digest"]}

        entries, files = [], {}
        for letter in "abc":
            snapshot = create_snapshot(graph(letter), "sha256:" + letter * 64, [], {})
            raw = json.dumps(snapshot).encode()
            if letter != "a":
                raw = living_library.compress(raw)
            entry = entry_for(snapshot, raw, ".json" if letter == "a" else ".json.gz")
            entries.append(entry)
            files[entry["path"]] = raw

        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            with patch.object(living_library, "read_remote", side_effect=lambda base, path: files[path]), \
                 patch.object(living_library, "archive_json", wraps=archive_json) as parse:
                tip = list(living_library.iter_archives(entries, root, "https://example.test/",
                                                       restore=True, latest_only=True))
                parse.assert_called_once_with(entries[-1], files[entries[-1]["path"]])
            for path, raw in files.items():
                self.assertEqual((root / path).read_bytes(), raw)
            replay = list(living_library.iter_archives(entries, root))
            self.assertEqual(len(replay), 3)
            self.assertEqual(tip, replay[-1:])

            for invalid in (files[entries[1]["path"]][:-1], files[entries[2]["path"]]):
                # Even a matching file hash cannot authorize a broken gzip or a different release.
                wrong = entry_for(entries[1], invalid, ".json.gz")
                with tempfile.TemporaryDirectory() as other, \
                     patch.object(living_library, "read_remote", return_value=invalid):
                    with self.assertRaisesRegex(ValueError, "failed verification"):
                        list(living_library.iter_archives([wrong, entries[-1]], Path(other),
                             "https://example.test/", restore=True, latest_only=True))
                    self.assertFalse((Path(other) / wrong["path"]).exists())

    def test_native_timeline_append_matches_full_replay_across_content_transitions(self):
        base_problem = parse_problem(problem_source(), 'test-question.md')
        snapshots = []
        for i in range(7):
            value = graph('abcdefa'[i])
            if i >= 1:
                value['nodes'][0]['human_title'] = 'Revised foundation'
            if i >= 2:
                value['nodes'].append({'id': 'B', 'title': 'New node', 'repo_path': 'B.lean'})
            if i == 5:
                value['nodes'] = []
            problem = copy.deepcopy(base_problem)
            if i >= 3:
                problem['source_digest'] = 'sha256:' + 'f' * 64
            if i >= 4:
                problem['resolution'] = {'kind': 'proved', 'declaration_gid': 'A.result'}
            snapshots.append(create_snapshot(value, 'sha256:' + str(i) * 64,
                [] if i == 6 else [problem], {'A.lean': ('1' if i < 2 else '2') * 40}))
        timeline = content_timeline([(None, snapshots[0], None)])
        for i in range(1, len(snapshots)):
            request = {'timeline': timeline, 'before': snapshots[i-1], 'after': snapshots[i], 'observation': i}
            result = subprocess.run([*living_library.NATIVE_ARCHIVE, 'append-timeline'],
                                    input=json.dumps(request).encode(), capture_output=True, check=True)
            timeline = json.loads(result.stdout)
            self.assertEqual(timeline, content_timeline([(None, s, None) for s in snapshots[:i+1]]))

    def test_cross_release_archive_cache_avoids_network_but_rejects_tampered_bytes(self):
        with tempfile.TemporaryDirectory() as folder:
            root = Path(folder)
            site, cache = root / 'site', root / 'cache'
            raw = living_library.compress(b'{"immutable":"original"}')
            path = 'data/library/' + digest(raw)[7:] + '.json.gz'
            living_library.write_bytes(site / path, raw)
            living_library.write_bytes(site / 'data/library-history.v1.json', b'{"old":"index"}')
            subprocess.run([*living_library.NATIVE_ARCHIVE, 'retain', str(site), str(cache)], check=True,
                           capture_output=True)
            self.assertFalse((site / path).exists())
            self.assertTrue((site / 'data/library-history.v1.json').exists())
            with patch.dict(os.environ, {'PAGES_ARCHIVE_CACHE': str(cache)}), \
                 patch.object(living_library, 'urlopen', side_effect=AssertionError('unchanged archive downloaded')):
                self.assertEqual(living_library.read_remote('https://www.trureturing.org/', path), raw)
                (cache / path).write_bytes(b'corrupt')
                with self.assertRaisesRegex(ValueError, 'verification'):
                    living_library.read_remote('https://www.trureturing.org/', path)

    def test_problem_parser_preserves_numeric_looking_source_and_proposed_status(self):
        result = parse_problem(problem_source(), "test-question.md")
        self.assertEqual(result["arxiv_id"], "2405.02727")
        self.assertEqual(result["route_status"], "proposed")
        self.assertEqual(result["literature_status"], "not-rechecked")
        self.assertIsNone(result["last_literature_check"])

    def test_invalid_catalog_content_fails_and_html_is_inert(self):
        for source in [problem_source().replace("## Gap", "## Motivation"), problem_source().replace("slug: test-question", "slug: ../../escape"), problem_source().replace("  - A", "  - A\n  - A")]:
            with self.assertRaises(ValueError):
                parse_problem(source, "test-question.md")
        rendered = MARKDOWN.render('<script>alert(1)</script>\n\n[x](javascript:alert(1))')
        self.assertNotIn("<script>", rendered)
        self.assertNotIn('href="javascript:', rendered)
        math = MARKDOWN.render(r"Test \(a_b = x^2\)")
        self.assertIn('class="math-inline"', math)
        self.assertIn("a_b = x^2", math)
        self.assertNotIn("<script>", MARKDOWN.render(r"\(<script>alert(1)</script>\)"))
        with self.assertRaisesRegex(ValueError, "Duplicate"):
            parse_problem(problem_source().replace("slug: test-question", "slug: test-question\nslug: test-question"), "test-question.md")

    def test_missing_display_title_uses_slug_but_still_requires_complete_sections(self):
        source = problem_source().replace("# Test question\n", "")
        problem = parse_problem(source, "test-question.md")
        self.assertEqual(problem["title"], "test question")
        self.assertNotIn("resolution", problem)
        self.assertEqual(problem["source_digest"], digest(source.encode()))
        with self.assertRaisesRegex(ValueError, "sections"):
            parse_problem(source.replace("## Gap", "## Missing"), "test-question.md")

    def test_anchor_updates_trigger_reassessment_without_promoting_route(self):
        problem = parse_problem(problem_source(), "test-question.md")
        a = create_snapshot(graph(), "sha256:" + "1" * 64, [problem], {"A.lean": "1" * 40})
        b = create_snapshot(graph("b"), "sha256:" + "2" * 64, [problem], {"A.lean": "2" * 40})
        timeline = content_timeline([(None, a, None), (None, b, None)])
        self.assertEqual(timeline["nodes"]["A"][1]["event"], "Content changed")
        event = timeline["problems"]["test-question"][1]
        self.assertEqual(event["changed_anchors"], ["A"])
        self.assertEqual(event["review"], "Reassessment needed")
        self.assertEqual(b["problems"][0]["route_status"], "proposed")

    def test_domain_or_analysis_changes_do_not_rewrite_content_history(self):
        a = create_snapshot(graph(), "sha256:" + "1" * 64, [], {"A.lean": "1" * 40})
        changed = graph("b")
        changed["nodes"][0]["domain"] = "Fourier"
        changed["nodes"][0]["true_depth"] = 3
        b = create_snapshot(changed, "sha256:" + "2" * 64, [], {"A.lean": "1" * 40})
        self.assertEqual(len(content_timeline([(None, a, None), (None, b, None)])["nodes"]["A"]), 1)

    def test_archive_preserves_versions_and_rejects_corruption_and_rollback(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            graph_path, manifest_path, output = root / "graph.json", root / "manifest.json", root / "site"
            def build(value):
                raw = json.dumps(value).encode()
                graph_path.write_bytes(raw)
                (graph_path.parent / "truth-export.v1.json").write_text(
                    json.dumps({"schema_version": 2, "dialect": "stratalint.truth-export.v2", "nodes": []}))
                manifest_path.write_text(json.dumps({"schema_version": "pages-atlas-manifest.v1", "atlas_graph_digest": digest(raw), "truth_release_digest": value["source_snapshot"]["truth_release_digest"]}))
                with patch("lib.living_library.source_material", return_value=([parse_problem(problem_source(), "test-question.md")], {"A.lean": "1" * 40}, [])):
                    return build_library(graph_path, manifest_path, output, root)
            first = build(graph())
            self.assertEqual(build(graph()), first)
            first_snapshot = (output / first["entries"][0]["path"]).read_bytes()
            newer = graph("b")
            newer["nodes"][0]["human_abstract"] = "A revised explanation."
            second = build(newer)
            self.assertEqual(len(second["entries"]), 2)
            slug = stable_file_name("A")
            old_page = output / "release" / ("a" * 64) / "node" / slug / "index.html"
            self.assertFalse(old_page.exists())
            self.assertEqual(len(list((output / "release").glob("*/node/*/index.html"))), 1)
            self.assertEqual((output / first["entries"][0]["path"]).read_bytes(), first_snapshot)
            archived = archive_json(first["entries"][0], first_snapshot)
            self.assertNotIn("human_abstract", archived["graph"]["nodes"][0])
            self.assertIn("A revised explanation.", (output / "knowledge/node" / slug / "index.html").read_text())
            index_bytes = (output / "data/library-history.v1.json").read_bytes()
            with self.assertRaisesRegex(ValueError, "older"):
                build(graph())
            self.assertEqual(index_bytes, (output / "data/library-history.v1.json").read_bytes())
            (output / first["entries"][0]["path"]).write_text("{}")
            with self.assertRaisesRegex(ValueError, "verification"):
                build(newer)
            self.assertEqual(index_bytes, (output / "data/library-history.v1.json").read_bytes())

    def test_legacy_export_can_render_dossiers_but_cannot_certify_a_resolution(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            graph_path, manifest_path = root / "graph.json", root / "manifest.json"
            raw = json.dumps(graph()).encode()
            graph_path.write_bytes(raw)
            manifest_path.write_text(json.dumps({"schema_version": "pages-atlas-manifest.v1", "atlas_graph_digest": digest(raw), "truth_release_digest": graph()["source_snapshot"]["truth_release_digest"]}))
            (root / "truth-export.v1.json").write_text(json.dumps({"schema_version": 1, "dialect": "stratalint.truth-export.v1", "nodes": []}))
            problem = parse_problem(problem_source(), "test-question.md")
            with patch("lib.living_library.source_material", return_value=([problem], {}, [])):
                build_library(graph_path, manifest_path, root / "legacy-site", root)
            problem["resolution"] = {"kind": "proved", "declaration_gid": "A.result", "source_path": "Blueprint/A.md"}
            with patch("lib.living_library.source_material", return_value=([problem], {}, [])):
                with self.assertRaisesRegex(ValueError, "Unexpected truth-export wire contract"):
                    build_library(graph_path, manifest_path, root / "unsafe-site", root)
            self.assertFalse((root / "unsafe-site/research.html").exists())

    def test_mismatched_graph_is_rejected_before_export(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            (root / "g.json").write_text(json.dumps(graph()))
            (root / "m.json").write_text(json.dumps({"schema_version": "pages-atlas-manifest.v1", "atlas_graph_digest": "sha256:" + "f" * 64}))
            with self.assertRaisesRegex(ValueError, "verified Atlas"):
                build_library(root / "g.json", root / "m.json", root / "out")

    def test_reconciliation_can_pin_previous_index_while_reusing_archive_verification(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            output = root / "site"
            def inputs(letter):
                value = dict(graph(letter), synthetic=True)
                raw = json.dumps(value).encode()
                (root / "g.json").write_bytes(raw)
                (root / "m.json").write_text(json.dumps({"schema_version": "pages-atlas-manifest.v1", "atlas_graph_digest": digest(raw), "truth_release_digest": value["source_snapshot"]["truth_release_digest"]}))
            inputs("a")
            first = build_library(root / "g.json", root / "m.json", output)
            inputs("b")
            def remote(url, path):
                self.assertNotEqual(path, "data/library-history.v1.json")
                return (output / path).read_bytes()
            with patch("lib.living_library.read_remote", side_effect=remote):
                result = build_library(root / "g.json", root / "m.json", output,
                                       previous_url="https://example.test/", previous_index=first)
            self.assertEqual(len(result["entries"]), 2)
            self.assertEqual(result["entries"][0], first["entries"][0])

    def test_same_truth_release_is_idempotent_even_if_snapshot_input_differs(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            output = root / "site"
            first_graph = dict(graph(), synthetic=True)
            first_raw = json.dumps(first_graph).encode()
            (root / "g.json").write_bytes(first_raw)
            (root / "m.json").write_text(json.dumps({
                "schema_version": "pages-atlas-manifest.v1",
                "atlas_graph_digest": digest(first_raw),
                "truth_release_digest": first_graph["source_snapshot"]["truth_release_digest"],
            }))
            first = build_library(root / "g.json", root / "m.json", output)
            changed_graph = copy.deepcopy(first_graph)
            changed_graph["nodes"][0]["human_abstract"] = "A later render of the same release."
            changed_raw = json.dumps(changed_graph).encode()
            (root / "g.json").write_bytes(changed_raw)
            (root / "m.json").write_text(json.dumps({
                "schema_version": "pages-atlas-manifest.v1",
                "atlas_graph_digest": digest(changed_raw),
                "truth_release_digest": changed_graph["source_snapshot"]["truth_release_digest"],
            }))
            result = build_library(root / "g.json", root / "m.json", output)
            self.assertEqual(result, first)
            self.assertEqual(len(result["entries"]), 1)

    def test_rebuild_rejects_a_preexisting_duplicate_release_coordinate(self):
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            output = root / "site"
            value = dict(graph(), synthetic=True)
            raw = json.dumps(value).encode()
            (root / "g.json").write_bytes(raw)
            (root / "m.json").write_text(json.dumps({
                "schema_version": "pages-atlas-manifest.v1",
                "atlas_graph_digest": digest(raw),
                "truth_release_digest": value["source_snapshot"]["truth_release_digest"],
            }))
            build_library(root / "g.json", root / "m.json", output)
            index_path = output / "data/library-history.v1.json"
            index = json.loads(index_path.read_text())
            duplicate = dict(index["entries"][0])
            duplicate["digest"] = "sha256:" + "f" * 64
            duplicate["path"] = "data/library/" + duplicate["digest"][7:] + ".json.gz"
            index["entries"].append(duplicate)
            index_path.write_text(json.dumps(index))
            newer = dict(value)
            newer["source_snapshot"] = dict(value["source_snapshot"], truth_release_digest="sha256:" + "b" * 64)
            newer_raw = json.dumps(newer).encode()
            (root / "g.json").write_bytes(newer_raw)
            (root / "m.json").write_text(json.dumps({
                "schema_version": "pages-atlas-manifest.v1",
                "atlas_graph_digest": digest(newer_raw),
                "truth_release_digest": "sha256:" + "b" * 64,
            }))
            with self.assertRaisesRegex(ValueError, "duplicate truth release"):
                build_library(root / "g.json", root / "m.json", output)


if __name__ == "__main__":
    unittest.main()
