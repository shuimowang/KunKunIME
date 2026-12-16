"""Checks for publication mistakes that could expose an incomplete/wrong build."""

import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from unittest.mock import call, patch


SPEC = importlib.util.spec_from_file_location(
    "publisher", Path(__file__).resolve().parents[2] / "scripts/publish-release.py",
)
publisher = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(publisher)

COMMIT = "a" * 40
OTHER = "b" * 40
REPO = "owner/project"
TAG = "v0.1.10"


class ReleasePublicationTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.directory = Path(self.temp.name)
        lines = []
        for label in ("Windows-x64", "Cargo-sources"):
            name = f"KunKunIME-0.1.10-{label}.zip"
            payload = ("release contents " + label).encode()
            (self.directory / name).write_bytes(payload)
            lines.append(hashlib.sha256(payload).hexdigest() + "  " + name)
        (self.directory / "SHA256SUMS.txt").write_text("\n".join(lines) + "\n")
        self.files = publisher.windows_files(self.directory, "0.1.10")
        self.notes = self.directory / "notes.md"
        self.notes.write_text("release notes")

    def release(self, *, draft=True, names=None):
        return {
            "draft": draft, "target_commitish": COMMIT,
            "tag_name": TAG, "html_url": "https://github.com/owner/project/releases/tag/v0.1.10",
            "assets": [dict(name=name, state="uploaded", size=item["size"], digest=item["digest"])
                       for name, item in self.files.items() if names is None or name in names],
        }

    def publish(self):
        return publisher.publish(REPO, TAG, COMMIT, "release", self.notes,
                                 self.files)

    def test_corrupt_archive_fails_checksum_before_publication(self):
        (self.directory / "KunKunIME-0.1.10-Windows-x64.zip").write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "Checksum mismatch"):
            publisher.windows_files(self.directory, "0.1.10")

    def test_checksum_cannot_name_a_file_outside_release_directory(self):
        (self.directory / "SHA256SUMS.txt").write_text("0" * 64 + "  ../private-key.p12\n")
        with self.assertRaisesRegex(ValueError, "Unexpected"):
            publisher.windows_files(self.directory, "0.1.10")

    def test_another_commits_tag_cannot_be_moved_or_published(self):
        with patch.object(publisher, "tag_commit", return_value=OTHER), \
                patch.object(publisher, "api") as api, patch.object(publisher, "gh") as gh:
            with self.assertRaisesRegex(ValueError, "another commit"):
                self.publish()
            api.assert_not_called()
            gh.assert_not_called()

    def test_retry_uploads_only_missing_files_in_same_commit_draft(self):
        existing_name = next(iter(self.files))
        with patch.object(publisher, "ensure_tag"), \
                patch.object(publisher, "tag_commit", return_value=COMMIT), \
                patch.object(publisher, "find_release", side_effect=[
                    self.release(names={existing_name}), self.release(), self.release(draft=False),
                ]), patch.object(publisher, "gh") as gh:
            self.assertEqual("published", self.publish()["status"])
            upload = [c.args for c in gh.call_args_list if c.args[:2] == ("release", "upload")]
            self.assertEqual(1, len(upload))
            self.assertNotIn(str(self.files[existing_name]["path"]), upload[0])
            self.assertNotIn("--clobber", upload[0])
            for name, item in self.files.items():
                if name != existing_name:
                    self.assertIn(str(item["path"]), upload[0])

    def test_failed_remote_digest_check_leaves_release_unpublished(self):
        damaged = self.release()
        damaged["assets"][0]["digest"] = "sha256:" + "0" * 64
        with patch.object(publisher, "ensure_tag"), \
                patch.object(publisher, "find_release", side_effect=[self.release(names=set()), damaged]), \
                patch.object(publisher, "gh") as gh:
            with self.assertRaisesRegex(ValueError, "digest mismatch"):
                self.publish()
            self.assertFalse(any(c.args[:2] == ("release", "edit") for c in gh.call_args_list))

    def test_public_release_is_checked_without_replacing_assets(self):
        with patch.object(publisher, "ensure_tag"), \
                patch.object(publisher, "find_release", return_value=self.release(draft=False)), \
                patch.object(publisher, "gh") as gh:
            self.assertEqual("already_published", self.publish()["status"])
            gh.assert_not_called()

    def test_public_release_with_different_bytes_is_not_claimed_as_this_build(self):
        different = self.release(draft=False)
        different["assets"][0]["digest"] = "sha256:" + "f" * 64
        with patch.object(publisher, "ensure_tag"), \
                patch.object(publisher, "find_release", return_value=different), \
                patch.object(publisher, "gh") as gh:
            with self.assertRaisesRegex(ValueError, "digest mismatch"):
                self.publish()
            gh.assert_not_called()

    def test_invalid_tag_or_empty_build_cannot_create_a_release(self):
        for tag, files in (("other-v0.1.10", self.files), ("v0.1.10-preview.1", self.files),
                           (TAG, {})):
            with self.subTest(tag=tag), patch.object(publisher, "gh") as gh:
                with self.assertRaisesRegex(ValueError, "stable Windows"):
                    publisher.publish(REPO, tag, COMMIT, "release", self.notes, files)
                gh.assert_not_called()

    def test_prerelease_draft_cannot_be_made_latest(self):
        with patch.object(publisher, "ensure_tag"), patch.object(
            publisher, "find_release", return_value=dict(self.release(), prerelease=True)
        ), patch.object(publisher, "gh") as gh:
            with self.assertRaisesRegex(ValueError, "stable Windows release draft"):
                self.publish()
            gh.assert_not_called()

    def test_created_draft_waits_only_until_release_list_becomes_visible(self):
        for missed_reads in range(5):
            with self.subTest(missed_reads=missed_reads), \
                    patch.object(publisher, "ensure_tag") as ensure_tag, \
                    patch.object(publisher, "tag_commit", return_value=COMMIT), \
                    patch.object(publisher, "api", side_effect=[
                        [], *([[]] * missed_reads), [self.release(names=set())],
                        [self.release()], [self.release(draft=False)],
                    ]) as api, patch.object(publisher, "gh") as gh, \
                    patch.object(publisher.time, "sleep") as sleep:
                result = self.publish()
                self.assertEqual("published", result["status"])
                self.assertEqual(COMMIT, result["source_sha"])
                ensure_tag.assert_called_once_with(REPO, TAG, COMMIT)
                self.assertEqual([call(delay) for delay in (1, 2, 4, 8)[:missed_reads]],
                                 sleep.call_args_list)
                self.assertEqual([call(f"repos/{REPO}/releases?per_page=100&page=1")] *
                                 (missed_reads + 4), api.call_args_list)
                self.assertEqual(["create", "upload", "edit"], [c.args[1] for c in gh.call_args_list])
                create, _, edit = gh.call_args_list
                self.assertIn("--draft", create.args)
                self.assertIn("--latest=false", create.args)
                self.assertIn("--draft=false", edit.args)
                self.assertIn("--latest=true", edit.args)

    def test_created_draft_permanently_missing_stops_without_creating_again(self):
        with patch.object(publisher, "ensure_tag") as ensure_tag, \
                patch.object(publisher, "api", return_value=[]) as api, \
                patch.object(publisher, "gh") as gh, \
                patch.object(publisher.time, "sleep") as sleep:
            with self.assertRaisesRegex(ValueError, "Expected an unpublished draft"):
                self.publish()
            ensure_tag.assert_called_once_with(REPO, TAG, COMMIT)
            self.assertEqual(6, api.call_count)
            self.assertEqual([call(1), call(2), call(4), call(8)], sleep.call_args_list)
            gh.assert_called_once()
            self.assertEqual(("release", "create", TAG), gh.call_args.args[:3])

    def test_created_release_must_still_be_an_unpublished_same_commit_draft(self):
        for visible, message in (
            (self.release(draft=False), "Expected an unpublished draft"),
            (dict(self.release(), target_commitish=OTHER), "different commit"),
        ):
            with self.subTest(message=message), patch.object(publisher, "ensure_tag"), \
                    patch.object(publisher, "api", side_effect=[[], [], [visible]]) as api, \
                    patch.object(publisher, "gh") as gh, \
                    patch.object(publisher.time, "sleep") as sleep:
                with self.assertRaisesRegex(ValueError, message):
                    self.publish()
                self.assertEqual(3, api.call_count)
                sleep.assert_called_once_with(1)
                gh.assert_called_once()
                self.assertEqual(("release", "create", TAG), gh.call_args.args[:3])

    def test_created_draft_lookup_errors_are_not_retried(self):
        with patch.object(publisher, "ensure_tag"), \
                patch.object(publisher, "api", side_effect=[[], RuntimeError("HTTP 403")]) as api, \
                patch.object(publisher, "gh") as gh, \
                patch.object(publisher.time, "sleep") as sleep:
            with self.assertRaisesRegex(RuntimeError, "HTTP 403"):
                self.publish()
            self.assertEqual(2, api.call_count)
            sleep.assert_not_called()
            gh.assert_called_once()
            self.assertEqual(("release", "create", TAG), gh.call_args.args[:3])

    def test_windows_command_uses_the_checked_version_and_title(self):
        version = self.directory / "WindInput/docs/VERSION"
        version.parent.mkdir(parents=True)
        version.write_text("0.1.10\n")
        notes = self.directory / "releases" / f"{TAG}.md"
        notes.parent.mkdir()
        notes.write_text("Windows release notes")
        arguments = ["publish-release.py", "--platform", "windows", "--assets", str(self.directory),
                     "--source-sha", COMMIT, "--repository", REPO]
        with patch.object(publisher, "ROOT", self.directory), \
                patch("sys.argv", arguments), patch.dict(os.environ, {}, clear=True), \
                patch.object(publisher.subprocess, "check_output", return_value=COMMIT), \
                patch.object(publisher, "ensure_tag"), \
                patch.object(publisher, "tag_commit", return_value=COMMIT), \
                patch.object(publisher, "find_release", side_effect=[
                    None, self.release(names=set()), self.release(), self.release(draft=False),
                ]), patch.object(publisher, "gh") as gh, redirect_stdout(io.StringIO()) as output:
            publisher.main()
        self.assertEqual("published", json.loads(output.getvalue())["status"])
        create, upload, edit = gh.call_args_list
        for action in (create, edit):
            self.assertEqual(TAG, action.args[2])
            self.assertEqual("困困输入法 Windows v0.1.10", action.args[action.args.index("--title") + 1])
        self.assertEqual(set(self.files), {Path(p).name for p in upload.args[5:]})
        self.assertIn("--latest=true", edit.args)

    def test_rejects_other_platforms_before_contacting_github(self):
        arguments = ["publish-release.py", "--platform", "other", "--assets", str(self.directory)]
        with patch("sys.argv", arguments), redirect_stderr(io.StringIO()), \
                patch.object(publisher, "gh") as gh, self.assertRaises(SystemExit) as err:
            publisher.main()
        self.assertEqual(2, err.exception.code)
        gh.assert_not_called()


if __name__ == "__main__":
    unittest.main()
