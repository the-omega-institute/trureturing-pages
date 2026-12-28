import copy
from io import BytesIO, StringIO
import json
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import Mock, patch

import yaml

from lib import reconcile_releases as reconcile
from lib import living_library, vertical_smoke


FIXTURES = Path(__file__).parent / "fixtures"
RELEASES = json.loads((FIXTURES / "reconciliation/releases.json").read_text())
HISTORY = json.loads((FIXTURES / "reconciliation/library-history.v1.json").read_text())
EMPTY_RECEIPTS = {"schema_version": "pages-ingestion-receipts.v1", "entries": []}
NOW = "2026-09-11T03:00:00Z"


def digest(letter):
    return "sha256:" + letter * 64


def linear_ancestry(older, newer):
    return "abc".index(older[0]) <= "abc".index(newer[0])


class ReconciliationPlanTests(unittest.TestCase):
    def plan(self, history=HISTORY, receipts=EMPTY_RECEIPTS, **kwargs):
        return reconcile.plan_releases(
            RELEASES, history, receipts, linear_ancestry, "c" * 40, **kwargs
        )

    def test_missing_set_excludes_history_drafts_and_other_tags(self):
        plan = self.plan(limit=10)
        self.assertEqual(plan["published_count"], 3)
        self.assertEqual(plan["missing_count"], 2)
        self.assertEqual([r["digest"] for r in plan["pending"]], [digest("b"), digest("c")])

    def test_ancestor_order_ignores_release_list_and_publication_dates(self):
        plan = self.plan(history=None, limit=3)
        self.assertEqual([r["source_commit"] for r in plan["selected"]], [c * 40 for c in "abc"])

    def test_default_limit_one_and_explicit_limit_bound_selection(self):
        self.assertEqual(len(self.plan()["selected"]), 1)
        self.assertEqual(len(self.plan(limit=2)["selected"]), 2)
        self.assertEqual(len(self.plan(limit=0)["selected"]), 0)
        with self.assertRaisesRegex(ValueError, "limit"):
            self.plan(limit=-1)

    def test_already_ingested_releases_need_no_ancestry_lookup(self):
        check = Mock(side_effect=AssertionError("already ingested"))
        plan = reconcile.plan_releases([RELEASES[2]], HISTORY, EMPTY_RECEIPTS, check, "c" * 40)
        self.assertEqual(plan["selected"], [])
        check.assert_not_called()

    def test_receipt_without_history_fails_before_any_heavy_work(self):
        receipts = {"schema_version": EMPTY_RECEIPTS["schema_version"], "entries": [{
            "release_digest": digest("b"), "library_entry_digest": digest("1"),
            "ingested_at": NOW, "recorded_at": NOW, "deployed": False,
        }]}
        with self.assertRaisesRegex(ValueError, "receipt.*history"):
            self.plan(receipts=receipts)

    def test_remote_plan_can_use_receipt_as_idempotency_evidence_while_history_lags(self):
        receipts = {"schema_version": EMPTY_RECEIPTS["schema_version"], "entries": [
            {"release_digest": digest("b"), "library_entry_digest": digest("1"),
             "ingested_at": NOW, "recorded_at": NOW, "deployed": True},
            {"release_digest": digest("c"), "library_entry_digest": digest("2"),
             "ingested_at": NOW, "recorded_at": NOW, "deployed": True},
        ]}
        result = self.plan(receipts=receipts, allow_orphan_receipts=True)
        self.assertEqual(result["selected"], [])
        self.assertEqual(result["ingested_count"], 3)

    def test_missing_release_before_tip_is_reported_and_never_appended(self):
        history = copy.deepcopy(HISTORY)
        history["current_truth_release_digest"] = digest("b")
        history["entries"][0].update(truth_release_digest=digest("b"), source_commit="b" * 40)
        plan = self.plan(history=history, limit=3)
        self.assertEqual(plan["missing_count"], 2)
        self.assertEqual(plan["blocked"][0]["digest"], digest("a"))
        self.assertEqual([r["digest"] for r in plan["selected"]], [digest("c")])

    def test_off_dev_and_divergent_sources_fail_closed(self):
        for ancestry in [lambda a, b: False, lambda a, b: a == b or b == "f" * 40]:
            with self.subTest(ancestry=ancestry), self.assertRaisesRegex(ValueError, "ancestor|diverg"):
                reconcile.plan_releases(RELEASES, None, EMPTY_RECEIPTS, ancestry, "f" * 40)

    def test_same_source_with_different_digests_is_ambiguous(self):
        releases = copy.deepcopy([RELEASES[0], RELEASES[3]])
        releases[1]["target_commitish"] = releases[0]["target_commitish"]
        with self.assertRaisesRegex(ValueError, "same source"):
            reconcile.plan_releases(releases, None, EMPTY_RECEIPTS, linear_ancestry, "c" * 40)

    def test_branch_target_or_conflicting_duplicate_metadata_is_rejected(self):
        for value in [dict(RELEASES[0], target_commitish="dev"), dict(RELEASES[0], target_commitish="b" * 40)]:
            with self.subTest(value=value), self.assertRaises(ValueError):
                reconcile.plan_releases(RELEASES + [value], None, EMPTY_RECEIPTS, linear_ancestry, "c" * 40)

    def test_release_provider_delegates_to_rust_and_pins_dev_without_a_token(self):
        client = reconcile.GitHub("the-omega-institute/trureturing", token="")
        with patch.object(reconcile, "release_inventory", return_value=[RELEASES[0]] * 100 + [RELEASES[3]]) as inventory, \
             patch.object(client, "get_json", return_value={"sha": "c" * 40}):
            self.assertEqual(len(client.releases()), 101)
            self.assertEqual(client.dev_head(), "c" * 40)
        inventory.assert_called_once_with("the-omega-institute/trureturing", "")

    def test_anonymous_api_read_has_no_authorization_header(self):
        client = reconcile.GitHub(token="")
        with patch.object(reconcile, "urlopen", return_value=BytesIO(b"[]")) as request:
            self.assertEqual(client.get_json("releases?per_page=100&page=1"), [])
        self.assertFalse(request.call_args.args[0].has_header("Authorization"))

    def test_metadata_observations_do_not_reuse_cached_moving_refs(self):
        from urllib.parse import urlparse, parse_qs
        first, second = reconcile.GitHub(token=""), reconcile.GitHub(token="")
        urls = []
        for client, path in [(first, "commits/dev"), (first, "actions/runs?per_page=100"), (second, "commits/dev")]:
            with patch.object(reconcile, "urlopen", return_value=BytesIO(b"{}")) as fetch:
                client.get_json(path)
                request = fetch.call_args.args[0]
                self.assertEqual(request.get_header("Cache-control"), "no-cache")
                urls.append(parse_qs(urlparse(request.full_url).query))
        self.assertEqual(urls[1]["per_page"], ["100"])
        self.assertEqual(urls[0]["pages_observation"], urls[1]["pages_observation"])
        self.assertNotEqual(urls[0]["pages_observation"], urls[2]["pages_observation"])

    def test_http_failure_is_not_an_empty_history(self):
        from urllib.error import HTTPError
        with patch.object(living_library, "urlopen", side_effect=HTTPError("https://example.test/", 503, "Unavailable", {}, None)), \
             patch.object(living_library.time, "sleep"):
            with self.assertRaises(HTTPError):
                reconcile.read_state(Path("unused"), "https://example.test/")


class GitHubAncestryTests(unittest.TestCase):
    older, newer = "a" * 40, "c" * 40

    def cached_client(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        client = reconcile.GitHub(token="", ancestry_cache=Path(temp.name) / "cache.json")
        client.ancestry_cache.record(self.older, "b" * 40, True)
        client.ancestry_cache.record("b" * 40, self.newer, True)
        return client

    def test_planner_skips_only_proven_reverse_tip_queries_without_recording_them(self):
        client = self.cached_client()
        cache = client.ancestry_cache
        before = cache.path.read_bytes()
        with patch.object(reconcile.GitHub, "dev_head", return_value=self.newer), \
             patch.object(reconcile.GitHub, "get_json", side_effect=AssertionError("unnecessary compare")), \
             patch("sys.stdout", new_callable=StringIO) as output:
            code = reconcile.main(["plan", "--ancestry-cache", str(cache.path),
                                   "--releases-file", str(FIXTURES / "reconciliation/releases.json"),
                                   "--history", str(FIXTURES / "reconciliation/library-history.v1.json"),
                                   "--output", str(cache.path.parent)])
        self.assertEqual(code, 0)
        expected = reconcile.plan_releases(RELEASES, HISTORY, EMPTY_RECEIPTS, linear_ancestry, self.newer)
        self.assertEqual(json.loads(output.getvalue()), expected)
        self.assertEqual(cache.path.read_bytes(), before)
        self.assertIsNone(cache.get(self.newer, self.older))
        with patch.object(client, "get_json", return_value={"status": "behind"}) as api:
            compare = client.ancestry_for(HISTORY)
            self.assertFalse(compare(self.newer, self.older))
            self.assertTrue(compare(self.older, self.older))
            api.assert_not_called()
            self.assertFalse(compare(self.newer, "b" * 40))
            api.assert_called_once_with(f"compare/{self.newer}...{'b' * 40}?per_page=1")

    def test_no_forward_path_still_checks_the_reverse_and_rejects_a_divergent_tip(self):
        client = self.cached_client()
        other, head = "d" * 40, "e" * 40
        for a, b in [(self.newer, head), (other, head)]:
            client.ancestry_cache.record(a, b, True)
        client.ancestry_cache.record(self.older, other, False)
        with patch.object(client, "get_json", return_value={"status": "diverged"}) as api:
            with self.assertRaisesRegex(ValueError, "diverges from the archived tip"):
                reconcile.plan_releases([dict(RELEASES[0], target_commitish=other)], HISTORY,
                                        EMPTY_RECEIPTS, client.ancestry_for(HISTORY), head)
            api.assert_called_once_with(f"compare/{other}...{self.older}?per_page=1")

    def test_same_tip_stays_blocked_and_a_rewritten_head_still_requires_fresh_evidence(self):
        client = self.cached_client()
        same = dict(RELEASES[0], target_commitish=self.older)
        compare = client.ancestry_for(HISTORY)
        plan = reconcile.plan_releases([same], HISTORY, EMPTY_RECEIPTS, compare, self.newer)
        self.assertEqual(plan["selected"], [])
        self.assertEqual(plan["blocked"][0]["reason"], "source_at_or_before_archived_tip")
        with patch.object(client, "get_json", return_value={"status": "diverged"}) as api:
            with self.assertRaisesRegex(ValueError, "not an ancestor of dev"):
                reconcile.plan_releases([RELEASES[0]], HISTORY, EMPTY_RECEIPTS, compare, "d" * 40)
            api.assert_called_once_with(f"compare/{self.newer}...{'d' * 40}?per_page=1")

    def test_conflicting_paths_fail_before_a_tip_exclusion_can_select_a_release(self):
        client = self.cached_client()
        client.ancestry_cache.record(self.older, self.newer, False)
        with self.assertRaisesRegex(ValueError, "conflicting ancestry"):
            client.ancestry_for(HISTORY)

    def diff_error(self):
        from urllib.error import HTTPError
        body = {"message": "Server Error: Sorry, this diff is taking too long to generate.",
                "errors": [{"resource": "Comparison", "field": "diff", "code": "not_available"}]}
        error = HTTPError("https://api.github.com/compare", 422, "Unprocessable Entity", {},
                          BytesIO(json.dumps(body).encode()))
        self.addCleanup(error.close)
        return error

    def test_large_diff_uses_reverse_evidence_even_with_a_cached_negative_reverse(self):
        with tempfile.TemporaryDirectory() as temp:
            cache = Path(temp) / "ancestry.json"
            client = reconcile.GitHub(token="", ancestry_cache=cache)
            client.ancestry_cache.record(self.newer, self.older, False)
            reverse = {"status": "behind", "merge_base_commit": {"sha": self.older},
                       "ahead_by": 0, "behind_by": 12}
            with patch.object(client, "get_json", side_effect=[self.diff_error(), reverse]) as get:
                self.assertTrue(client.is_ancestor(self.older, self.newer))
            self.assertEqual([call.args[0] for call in get.call_args_list], [
                f"compare/{self.older}...{self.newer}?per_page=1",
                f"compare/{self.newer}...{self.older}?per_page=1",
            ])
            restored = reconcile.GitHub(token="", ancestry_cache=cache)
            with patch.object(restored, "get_json", side_effect=AssertionError("verified fact was cached")):
                self.assertTrue(restored.is_ancestor(self.older, self.newer))

    def test_reverse_read_requires_exact_positive_ancestry_evidence(self):
        for value in [
            {"status": "behind", "merge_base_commit": {"sha": "b" * 40}, "ahead_by": 0},
            {"status": "behind", "merge_base_commit": {"sha": self.older}, "ahead_by": 1},
            {"status": "ahead", "merge_base_commit": {"sha": self.newer}, "behind_by": 0},
            {"status": "diverged", "merge_base_commit": {"sha": "b" * 40}, "ahead_by": 2},
        ]:
            with self.subTest(value=value):
                client = reconcile.GitHub(token="")
                with patch.object(client, "get_json", side_effect=[self.diff_error(), value]):
                    self.assertFalse(client.is_ancestor(self.older, self.newer))

    def test_other_http_errors_do_not_trigger_another_query(self):
        from urllib.error import HTTPError
        for code, body in [(503, b"unavailable"), (422, b"invalid JSON"),
                           (422, b'{"errors":[{"resource":"Comparison","field":"base","code":"invalid"}]}')]:
            with self.subTest(code=code, body=body):
                client = reconcile.GitHub(token="")
                error = HTTPError("https://api.github.com/compare", code, "failure", {}, BytesIO(body))
                self.addCleanup(error.close)
                with patch.object(client, "get_json", side_effect=error) as get:
                    with self.assertRaises(HTTPError) as raised:
                        client.is_ancestor(self.older, self.newer)
                self.assertIs(raised.exception, error)
                self.assertEqual(get.call_count, 1)

    def test_reverse_failure_propagates_without_a_retry_loop(self):
        from urllib.error import HTTPError
        client = reconcile.GitHub(token="")
        error = HTTPError("https://api.github.com/reverse", 503, "unavailable", {}, None)
        self.addCleanup(error.close)
        with patch.object(client, "get_json", side_effect=[self.diff_error(), error]) as get:
            with self.assertRaises(HTTPError) as raised:
                client.is_ancestor(self.older, self.newer)
        self.assertIs(raised.exception, error)
        self.assertEqual(get.call_count, 2)


class IngestionTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.output = self.root / "site"
        self.bundle = self.root / "bundle"
        shutil.copytree(FIXTURES / "truth-release", self.bundle)
        self.verified = vertical_smoke.verify_bundle(self.bundle)
        self.release = self.verified["release_digest"]
        self.graph_path, self.manifest_path = self.root / "graph.json", self.root / "manifest.json"
        graph = vertical_smoke.project_basic_dag(self.bundle, self.verified)
        graph["synthetic"] = True
        raw = json.dumps(graph).encode()
        self.graph_path.write_bytes(raw)
        self.manifest_path.write_text(json.dumps({
            "schema_version": "pages-atlas-manifest.v1",
            "atlas_graph_digest": living_library.digest(raw), "truth_release_digest": self.release,
        }))
        self.history_path = self.output / "data/library-history.v1.json"
        self.receipts_path = self.output / "data/ingestion-receipts.v1.json"

    def ingest(self, **kwargs):
        return reconcile.ingest_release(
            self.bundle, self.graph_path, self.manifest_path, self.output,
            expected_digest=self.release, now=NOW, **kwargs
        )

    def test_ingestion_reuses_library_and_receipt_is_append_only(self):
        with patch.object(living_library, "build_library", wraps=living_library.build_library) as build:
            first = self.ingest()
        build.assert_called_once()
        receipt = first["entries"][0]
        self.assertEqual(receipt["release_digest"], self.release)
        self.assertEqual(receipt["library_entry_digest"], json.loads(self.history_path.read_text())["entries"][0]["digest"])
        self.assertEqual(receipt["ingested_at"], NOW)
        self.assertIs(receipt["deployed"], False)
        original = self.receipts_path.read_bytes()
        with patch.object(living_library, "build_library", side_effect=AssertionError("duplicate build")), patch.object(vertical_smoke, "verify_bundle", side_effect=AssertionError("duplicate verify")):
            self.assertEqual(self.ingest(), first)
        self.assertEqual(self.receipts_path.read_bytes(), original)

    def test_existing_duplicate_rows_for_one_release_are_not_rebound_or_extended(self):
        first = self.ingest()
        history = json.loads(self.history_path.read_text())
        duplicate = dict(history["entries"][0])
        duplicate["digest"] = digest("f")
        duplicate["path"] = "data/library/" + duplicate["digest"][7:] + ".json.gz"
        history["entries"].append(duplicate)
        self.history_path.write_text(json.dumps(history))
        before = self.history_path.read_bytes()
        result = self.ingest()
        self.assertEqual(self.history_path.read_bytes(), before)
        self.assertEqual(result["entries"], first["entries"])

    def test_ingestion_publishes_receipt_under_site_data(self):
        result = self.ingest()
        self.assertTrue(self.receipts_path.is_file())
        self.assertEqual(json.loads(self.receipts_path.read_text()), result)

    def test_history_present_but_receipt_missing_is_recovered_without_rebuild(self):
        first = self.ingest()
        history = json.loads(self.history_path.read_text())
        self.receipts_path.unlink()
        def remote(_url, path, optional=False):
            if path.split("?")[0] == reconcile.HISTORY_PATH:
                return json.dumps(history).encode()
            return None
        with patch.object(living_library, "read_remote", side_effect=remote), \
             patch.object(living_library, "build_library", side_effect=AssertionError("duplicate build")):
            result = self.ingest(previous_url="https://example.test/")
        self.assertEqual(result["entries"][0]["release_digest"], first["entries"][0]["release_digest"])
        self.assertEqual(result["entries"][0]["library_entry_digest"], first["entries"][0]["library_entry_digest"])
        self.assertEqual(json.loads(self.receipts_path.read_text())["entries"], result["entries"])

    def test_receipt_present_but_history_stale_is_a_graceful_noop(self):
        first = self.ingest()
        receipt = first["entries"][0]
        stale_history = copy.deepcopy(HISTORY)
        def remote(_url, path, optional=False):
            if path.split("?")[0] == reconcile.HISTORY_PATH:
                return json.dumps(stale_history).encode()
            return json.dumps({"schema_version": reconcile.RECEIPTS_SCHEMA, "entries": [receipt]}).encode()
        shutil.rmtree(self.output)
        with patch.object(living_library, "read_remote", side_effect=remote), \
             patch.object(living_library, "build_library", side_effect=AssertionError("must not rebind")), \
             patch.object(vertical_smoke, "verify_bundle", side_effect=AssertionError("must not verify twice")):
            result = self.ingest(previous_url="https://example.test/")
        self.assertEqual(result["entries"], [receipt])
        self.assertEqual(json.loads(self.receipts_path.read_text())["entries"], [receipt])

    def test_receipt_append_preserves_existing_rows_and_rejects_rebinding(self):
        before = self.ingest()["entries"][0]
        result = reconcile.append_receipt(self.receipts_path, HISTORY["entries"][0], now=NOW)
        self.assertEqual(len(result["entries"]), 2)
        self.assertEqual(result["entries"][0], before)
        changed = dict(HISTORY["entries"][0], digest=digest("f"))
        raw = self.receipts_path.read_bytes()
        with self.assertRaisesRegex(ValueError, "rebind"):
            reconcile.append_receipt(self.receipts_path, changed, now=NOW)
        self.assertEqual(raw, self.receipts_path.read_bytes())

    def test_crash_after_history_write_repairs_receipt_without_bundle_or_rebuild(self):
        with patch.object(reconcile, "append_receipt", side_effect=OSError("interrupted")):
            with self.assertRaises(OSError):
                self.ingest()
        self.assertTrue(self.history_path.exists())
        shutil.rmtree(self.bundle)
        with patch.object(living_library, "build_library", side_effect=AssertionError("rebuild")):
            result = self.ingest()
        self.assertEqual(len(result["entries"]), 1)
        self.assertIsNone(result["entries"][0]["ingested_at"])
        self.assertEqual(result["entries"][0]["recorded_at"], NOW)
        self.assertEqual(len(json.loads(self.history_path.read_text())["entries"]), 1)

    def test_restart_with_previous_url_uses_the_already_written_local_history(self):
        with patch.object(living_library, "read_remote", return_value=None), patch.object(reconcile, "append_receipt", side_effect=OSError("interrupted")):
            with self.assertRaises(OSError):
                self.ingest(previous_url="https://example.test/")
        with patch.object(living_library, "read_remote", side_effect=AssertionError("stale remote")), patch.object(vertical_smoke, "verify_bundle", side_effect=AssertionError("repeat work")):
            self.assertEqual(len(self.ingest(previous_url="https://example.test/")["entries"]), 1)

    def test_remote_receipt_timestamps_survive_a_crash_after_library_commit(self):
        prior = copy.deepcopy(HISTORY)
        entry = prior["entries"][0]
        row = {"release_digest": entry["truth_release_digest"], "library_entry_digest": entry["digest"],
               "ingested_at": "2026-09-09T01:00:00Z", "recorded_at": "2026-09-09T01:00:00Z", "deployed": True}
        old_receipts = {"schema_version": reconcile.RECEIPTS_SCHEMA, "entries": [row]}
        remote = lambda url, path, optional=False: json.dumps(prior if path.split("?")[0] == reconcile.HISTORY_PATH else old_receipts).encode()
        build = living_library.build_library
        def commit_history(*args, **kwargs):
            index = build(*args[:4])
            index["entries"].insert(0, entry)
            self.history_path.write_text(json.dumps(index))
            raise OSError("stopped after index commit")
        with patch.object(living_library, "read_remote", side_effect=remote), patch.object(living_library, "build_library", side_effect=commit_history):
            with self.assertRaises(OSError):
                self.ingest(previous_url="https://example.test/")
        with patch.object(vertical_smoke, "verify_bundle", side_effect=AssertionError("repeat work")):
            result = self.ingest(previous_url="https://example.test/")
        self.assertEqual(result["entries"][0], row)
        self.assertEqual(len(result["entries"]), 2)

    def test_real_bundle_verify_failure_leaves_history_and_receipts_untouched(self):
        for path in [self.bundle / "truth-graph.v1.json", self.bundle / "SHA256SUMS"]:
            with self.subTest(path=path.name):
                raw = path.read_bytes()
                path.write_bytes(raw + b" ")
                with patch.object(living_library, "build_library") as build:
                    with self.assertRaises(vertical_smoke.ReleaseContractError):
                        self.ingest()
                build.assert_not_called()
                self.assertFalse(self.history_path.exists())
                self.assertFalse(self.receipts_path.exists())
                path.write_bytes(raw)

    def test_corrupt_bundle_does_not_import_remote_state_or_issue_receipt(self):
        (self.bundle / "truth-graph.v1.json").write_text("{}")
        with patch.object(living_library, "read_remote", return_value=None):
            with self.assertRaises(vertical_smoke.ReleaseContractError):
                self.ingest(previous_url="https://example.test/")
        self.assertFalse(self.history_path.exists())
        self.assertFalse(self.receipts_path.exists())

    def test_verified_bundle_source_must_match_the_projected_graph(self):
        graph = json.loads(self.graph_path.read_text())
        graph["source_snapshot"]["source_commit"] = "f" * 40
        raw = json.dumps(graph).encode()
        self.graph_path.write_bytes(raw)
        manifest = json.loads(self.manifest_path.read_text())
        manifest["atlas_graph_digest"] = living_library.digest(raw)
        self.manifest_path.write_text(json.dumps(manifest))
        with self.assertRaisesRegex(ValueError, "source"):
            self.ingest()
        self.assertFalse(self.history_path.exists())

    def test_acquisition_skips_history_before_downloading(self):
        self.ingest()
        download = Mock(side_effect=AssertionError("duplicate download"))
        release = {"digest": self.release, "source_commit": self.verified["source_commit"], "tag": "truth-release-" + self.release[7:]}
        result = reconcile.acquire_release(release, self.output, self.root / "acquired", download)
        self.assertIsNone(result)
        download.assert_not_called()

    def test_acquisition_verifies_download_and_checks_planned_source(self):
        import tarfile
        archive = self.root / "release.tar.gz"
        with tarfile.open(archive, "w:gz") as tar:
            for path in self.bundle.iterdir():
                tar.add(path, arcname=path.name)
        release = {"digest": self.release, "source_commit": "f" * 40, "tag": "truth-release-" + self.release[7:]}
        download = lambda selected, target: shutil.copyfile(archive, target)
        with self.assertRaisesRegex(ValueError, "source"):
            reconcile.acquire_release(release, self.output, self.root / "acquired", download)
        self.assertFalse(self.history_path.exists())
        self.assertFalse(self.receipts_path.exists())

    def test_cli_reports_duplicate_to_rust_without_claiming_success_or_writing_a_bundle(self):
        self.ingest()
        args = ["acquire", "--digest", self.release,
                "--source-commit", self.verified["source_commit"],
                "--output", str(self.output), "--bundle", str(self.root / "acquired"),
                "--verified-json", str(self.root / "verified.json")]
        with patch.object(reconcile.GitHub, "download", side_effect=AssertionError("duplicate download")):
            self.assertEqual(reconcile.main(args), 1)
            self.assertEqual(reconcile.main(args + ["--report-already-present"]), 3)
        self.assertFalse((self.root / "acquired").exists())
        self.assertFalse((self.root / "verified.json").exists())

    def test_cli_duplicate_protocol_preserves_source_verification_failures(self):
        args = ["acquire", "--digest", self.release, "--source-commit", "f" * 40,
                "--bundle", str(self.root / "acquired"), "--output", str(self.output),
                "--verified-json", str(self.root / "verified.json"), "--report-already-present"]
        with patch.object(reconcile, "acquire_release", side_effect=ValueError("source differs")):
            self.assertEqual(reconcile.main(args), 1)

    def test_checkpoint_verifies_content_and_preserves_current_remote_history(self):
        self.ingest()
        (self.output / "deployment-manifest.v1.json").write_text(json.dumps({"schema": "pages-deployment-manifest.v1", "release_digest": self.release}))
        shutil.copyfile(self.manifest_path, self.output / "data/pages-atlas-manifest.v1.json")
        shutil.copyfile(self.graph_path, self.output / "data/pages-atlas-view.v1.json")
        history = json.loads(self.history_path.read_text())
        receipts = json.loads(self.receipts_path.read_text())
        reconcile.check_checkpoint(self.output, self.release)
        with patch.object(reconcile, "read_deployed_state", side_effect=[(None, receipts), (history, receipts)]) as observe, \
             patch.object(reconcile.time, "sleep") as wait:
            reconcile.check_checkpoint(self.output, self.release, "https://example.test/")
            self.assertEqual(observe.call_count, 2)
            wait.assert_called_once_with(1)
        with patch.object(reconcile, "read_deployed_state", return_value=(None, receipts)) as observe, \
             patch.object(reconcile.time, "sleep"):
            with self.assertRaisesRegex(ValueError, "receipt has no matching history"):
                reconcile.check_checkpoint(self.output, self.release, "https://example.test/")
            self.assertEqual(observe.call_count, 3)
        with patch.object(reconcile, "read_state", side_effect=[(history, receipts), (HISTORY, EMPTY_RECEIPTS)]):
            with self.assertRaisesRegex(ValueError, "checkpoint.*history"):
                reconcile.check_checkpoint(self.output, self.release, "https://example.test/")
        archive = self.output / history["entries"][0]["path"]
        archive.write_bytes(b"corrupt")
        with self.assertRaisesRegex(ValueError, "verification"):
            reconcile.check_checkpoint(self.output, self.release)

    def test_dry_run_cli_does_not_create_output_or_download(self):
        ancestry = self.root / "ancestry.json"
        ancestry.write_text(json.dumps({"dev_head": "c" * 40, "parents": {"c" * 40: ["b" * 40], "b" * 40: ["a" * 40], "a" * 40: []}}))
        result = subprocess.run([
            __import__("sys").executable, "-m", "lib.reconcile_releases", "plan", "--dry-run",
            "--releases-file", str(FIXTURES / "reconciliation/releases.json"),
            "--history", str(FIXTURES / "reconciliation/library-history.v1.json"),
            "--ancestry-file", str(ancestry), "--output", str(self.output),
        ], capture_output=True, text=True, check=True)
        plan = json.loads(result.stdout)
        self.assertEqual(plan["missing_count"], 2)
        self.assertEqual(len(plan["selected"]), 1)
        self.assertFalse(self.output.exists())

    def test_requested_newer_digest_cannot_skip_the_oldest_pending_release(self):
        ancestry = self.root / "ancestry.json"
        ancestry.write_text(json.dumps({"dev_head": "c" * 40, "parents": {"c" * 40: ["b" * 40], "b" * 40: ["a" * 40], "a" * 40: []}}))
        output = self.root / "github-output"
        with patch("sys.stderr"):
            status = reconcile.main(["plan", "--releases-file", str(FIXTURES / "reconciliation/releases.json"),
                                     "--history", str(FIXTURES / "reconciliation/library-history.v1.json"),
                                     "--ancestry-file", str(ancestry), "--requested-digest", digest("c"),
                                     "--github-output", str(output)])
        self.assertEqual(status, 1)
        self.assertFalse(output.exists())


class ReconciliationWorkflowTests(unittest.TestCase):
    def workflow(self, name):
        path = Path(__file__).resolve().parents[1] / ".github/workflows" / name
        return yaml.load(path.read_text(), Loader=yaml.BaseLoader)

    def test_schedule_and_notification_only_request_existing_bounded_pipeline(self):
        scheduled = self.workflow("reconcile-truth-releases.yml")
        self.assertTrue(scheduled["on"]["schedule"])
        self.assertNotIn("workflow_run", scheduled["on"])
        for workflow in [scheduled, self.workflow("receive-truth-release.yml")]:
            for job in workflow["jobs"].values():
                self.assertEqual(job["runs-on"], "ubuntu-latest")
                script = "\n".join(step.get("run", "") for step in job["steps"])
                if workflow is scheduled:
                    self.assertIn("--bin pages-publication-queue -- wake", script)
                else:
                    self.assertIn("gh workflow run pages.yml", script)
                    self.assertIn("reconcile=true", script)
                self.assertNotIn("dotnet", script)
                self.assertNotIn("release download", script)

    def test_pipeline_selects_one_before_acquisition_and_resumes_cached_site(self):
        workflow = self.workflow("pages.yml")
        self.assertEqual(workflow["concurrency"]["group"], "github-pages-truth-release")
        prepare = workflow["jobs"]["prepare"]
        script = "\n".join(step.get("run", "") for step in prepare["steps"])
        self.assertIn("lib.reconcile_releases plan", script)
        self.assertIn("--limit 1", script)
        deploy = workflow["jobs"]["deploy"]
        self.assertEqual(deploy["needs"], "prepare")
        self.assertIn("should_build == 'true'", deploy["if"])
        steps = deploy["steps"]
        cache = next(i for i, step in enumerate(steps) if step.get("uses") == "actions/cache/restore@v4")
        acquisition = next(i for i, step in enumerate(steps) if step.get("id") == "acquire")
        self.assertLess(cache, acquisition)
        for step in steps[acquisition:]:
            script = step.get("run", "")
            if any(marker in script for marker in ("--bin pages-publication-queue -- acquire", "dotnet ", "lib.reconcile_releases ingest")):
                self.assertIn("cache-hit != 'true'", step["if"])
        ingest = next(i for i, step in enumerate(steps) if "lib.reconcile_releases ingest" in step.get("run", ""))
        receipt_check = next(i for i, step in enumerate(steps) if "ingestion-receipts.v1.json" in step.get("run", ""))
        save = next(i for i, step in enumerate(steps) if step.get("uses") == "actions/cache/save@v4")
        freshness = next(i for i, step in enumerate(steps) if "lib.vertical_smoke freshness" in step.get("run", ""))
        publish = next(i for i, step in enumerate(steps) if step.get("id") == "deployment")
        self.assertIn("--bin pages-deploy", steps[publish]["run"])
        self.assertEqual(steps[publish]["env"]["PAGES_ARTIFACT_ID"], "${{ steps.upload.outputs.artifact_id }}")
        self.assertLess(ingest, save)
        self.assertLess(ingest, receipt_check)
        self.assertLess(receipt_check, save)
        self.assertLess(save, freshness)
        self.assertLess(freshness, publish)
        self.assertNotIn("cache-hit", steps[freshness].get("if", ""))

    def test_verified_duplicate_skips_all_build_and_publication_effects(self):
        workflow = self.workflow("pages.yml")
        steps = workflow["jobs"]["deploy"]["steps"]
        acquire = next(i for i, step in enumerate(steps) if step.get("id") == "acquire")
        publish = next(i for i, step in enumerate(steps) if step.get("id") == "deployment")
        for step in steps[acquire + 1:publish + 1]:
            with self.subTest(step=step.get("name", step.get("uses"))):
                self.assertIn("steps.acquire.outputs.already_present != 'true'", step.get("if", ""))
        self.assertIn("needs.deploy.outputs.published == 'true'", workflow["jobs"]["request-translations"]["if"])
        self.assertEqual(workflow["jobs"]["deploy"]["outputs"]["published"],
                         "${{ steps.deployment.outcome == 'success' }}")

    def test_live_consumers_use_the_https_site_without_the_http_alias_redirect(self):
        workflow = self.workflow("pages.yml")
        scripts = "\n".join(step.get("run", "") for job in workflow["jobs"].values() for step in job["steps"])
        self.assertNotIn("github.io", scripts)
        for line in scripts.splitlines():
            if "--previous-url" in line:
                self.assertIn("https://www.trureturing.org/", line)
        from tools import build_reading_preview
        self.assertEqual(build_reading_preview.BASE, "https://www.trureturing.org/")


if __name__ == "__main__":
    unittest.main()
