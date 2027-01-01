"""Offline coverage for setup, private publisher boundaries and failure paths."""
import base64
import fcntl
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import usage_runner as runner


TENANT = "00000000-0000-0000-0000-000000000001"
SUBSCRIPTION = "00000000-0000-0000-0000-000000000002"


class PublisherTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.profile = self.root / ".azure"
        self.profile.mkdir()
        for name in ("azureProfile.json", "msal_token_cache.json"):
            (self.profile / name).write_text("synthetic")
        self.private = ("qa_usage.py", "company.json", "claude-allow.json")
        for name in self.private:
            path = self.root / name
            path.write_text("retained")
            path.chmod(0o600)
        self.bundle = {name: base64.b64encode(b"# fixture") for name in runner.FILES}
        for mock in (patch.object(Path, "home", return_value=self.root),
                     patch.dict(os.environ, {"AZURE_CONFIG_DIR": "shared"})):
            mock.start()
            self.addCleanup(mock.stop)

    def test_reinstall_preserves_private_state(self):
        runner.install(self.root, self.bundle)
        self.bundle["usage_runner.py"] = base64.b64encode(b"# upgraded")
        runner.install(self.root, self.bundle)
        for name in self.private:
            self.assertEqual((self.root / name).read_text(), "retained")
        for name in runner.FILES:
            path = self.root / name
            self.assertEqual(path.read_bytes(), base64.b64decode(self.bundle[name]))
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)

    def test_busy_or_invalid_bundle_does_not_replace_helpers(self):
        with (self.root / "collector.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX)
            with self.assertRaises(BlockingIOError):
                runner.install(self.root, self.bundle)
        with self.assertRaises(ValueError):
            runner.install(self.root, self.bundle | {"../file": b""})
        malformed = self.bundle | {"usage_runner.py": base64.b64encode(b"(")}
        with self.assertRaises(SyntaxError):
            runner.install(self.root, malformed)
        self.assertFalse(any((self.root / name).exists() for name in runner.FILES))

    def test_replace_failure_restores_the_old_bundle(self):
        runner.install(self.root, self.bundle)
        replace = os.replace

        def break_second(src, dst):
            if src.name == runner.FILES[1]:
                raise OSError("simulated write failure")
            replace(src, dst)

        update = {name: base64.b64encode(b"# newer") for name in runner.FILES}
        with patch("usage_runner.os.replace", side_effect=break_second):
            with self.assertRaises(OSError):
                runner.install(self.root, update)
        for name in runner.FILES:
            self.assertEqual((self.root / name).read_bytes(), b"# fixture")

    @patch("usage_runner.subprocess.run")
    def test_rejects_symlinked_token_cache(self, cli):
        cache = self.profile / "msal_token_cache.json"
        cache.unlink()
        cache.symlink_to(self.root / "company.json")
        with self.assertRaises(OSError), runner.qa_environment(TENANT, SUBSCRIPTION):
            self.fail("linked sign-in was accepted")
        cli.assert_not_called()

    def test_rejects_insecure_root_and_linked_input(self):
        self.root.chmod(0o755)
        with self.assertRaises(ValueError):
            runner.install(self.root, self.bundle)
        self.root.chmod(0o700)
        path = self.root / "company.json"
        path.unlink()
        path.symlink_to(self.root / "qa_usage.py")
        with self.assertRaises(ValueError):
            runner.install(self.root, self.bundle)

    @patch("usage_runner.subprocess.run")
    def test_rejects_non_uuid_before_running_azure(self, cli):
        runner.install(self.root, self.bundle)
        with self.assertRaises(ValueError):
            runner.run(self.root, TENANT, "--help")
        cli.assert_not_called()

    @patch("usage_runner.subprocess.run")
    def test_wrong_scope_stops_before_publisher(self, cli):
        runner.install(self.root, self.bundle)
        for key in ("id", "tenantId"):
            cli.reset_mock()
            cli.return_value.stdout = json.dumps({"id": SUBSCRIPTION, "tenantId": TENANT, key: "other"})
            with self.assertRaises(ValueError):
                runner.run(self.root, TENANT, SUBSCRIPTION)
            self.assertEqual(cli.call_count, 2)
            self.assertFalse(Path(cli.call_args.kwargs["env"]["AZURE_CONFIG_DIR"]).exists())

    @patch("usage_runner.subprocess.run")
    def test_correct_scope_exit_propagation_and_cleanup(self, cli):
        runner.install(self.root, self.bundle)
        for status in (0, 19):
            calls = []

            def simulate(argv, *, env, **options):
                private = Path(env["AZURE_CONFIG_DIR"])
                self.assertEqual(private.parent, Path("/dev/shm"))
                self.assertEqual(private.stat().st_mode & 0o777, 0o700)
                self.assertEqual((private / "msal_token_cache.json").read_text(), "synthetic")
                self.assertEqual(os.environ["AZURE_CONFIG_DIR"], "shared")
                calls.append((argv, private))
                if argv[1:3] == ["account", "set"]:
                    (private / "azureProfile.json").write_text("selected")
                return subprocess.CompletedProcess(argv, status if len(calls) == 3 else 0,
                                                   json.dumps({"tenantId": TENANT, "id": SUBSCRIPTION}))

            cli.side_effect = simulate
            self.assertEqual(runner.run(self.root, TENANT, SUBSCRIPTION), status)
            self.assertEqual(calls[0][0], ["/usr/bin/az", "account", "set", f"--subscription={SUBSCRIPTION}"])
            self.assertEqual(calls[1][0], ["/usr/bin/az", "account", "show", "-o", "json"])
            self.assertEqual(calls[2][0], ["/usr/bin/python3", "-I", "-B", "qa_usage.py"])
            self.assertEqual(len({directory for _, directory in calls}), 1)
            self.assertFalse(calls[0][1].exists())
            self.assertEqual((self.profile / "azureProfile.json").read_text(), "synthetic")

    @patch("usage_runner.subprocess.run", side_effect=subprocess.TimeoutExpired("az", 20))
    def test_cli_timeout_leaves_no_copy(self, cli):
        runner.install(self.root, self.bundle)
        with self.assertRaises(subprocess.TimeoutExpired):
            runner.run(self.root, TENANT, SUBSCRIPTION)
        self.assertFalse(Path(cli.call_args.kwargs["env"]["AZURE_CONFIG_DIR"]).exists())


if __name__ == "__main__":
    unittest.main()
