"""Install and run a private QA publisher with its own Azure CLI context."""

import argparse
import base64
import contextlib
import fcntl
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import uuid

FILES = ("codex_enrollment.py", "codex_usage.py", "usage_runner.py")


def check_private(path, directory=False):
    info = path.lstat()
    correct_type = stat.S_ISDIR(info.st_mode) if directory else stat.S_ISREG(info.st_mode)
    if (not correct_type or info.st_uid != os.getuid() or info.st_mode & 0o077
            or (not directory and info.st_nlink != 1)):
        raise ValueError("Expected a private publisher directory and files")


def check_publisher(root):
    check_private(root, directory=True)
    for name in ("qa_usage.py", "company.json"):
        check_private(root / name)


def install(root, bundle):
    """Receive only the public helpers. Leave all operator files in place."""
    check_publisher(root)
    if set(bundle) != set(FILES):
        raise ValueError("Incomplete publisher bundle")
    with tempfile.TemporaryDirectory(dir=root) as staging:
        for name in FILES:
            data = base64.b64decode(bundle[name], validate=True)
            compile(data, name, "exec")
            staged = Path(staging) / name
            staged.write_bytes(data)
            staged.chmod(0o600)
        with (root / "collector.lock").open("a") as lock:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            replace_bundle(root, Path(staging))


def replace_bundle(root, staging):
    # Refuse unexpected destinations before replacing anything. Keep rollback
    # copies on the same filesystem, under the collector lock.
    previous = {}
    for name in FILES:
        target = root / name
        try:
            check_private(target)
        except FileNotFoundError:
            continue
        previous[name] = staging / (name + ".previous")
        shutil.copy2(target, previous[name])
    replaced = []
    try:
        for name in FILES:
            os.replace(staging / name, root / name)
            replaced.append(name)
    except OSError:
        for name in reversed(replaced):
            if name in previous:
                os.replace(previous[name], root / name)
            else:
                (root / name).unlink()
        raise


def copy_cache(source, target):
    # Bench homes may mount .azure via a symlink. Require plain cache files.
    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
    with os.fdopen(os.open(source, flags), "rb") as src:
        info = os.fstat(src.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1 or info.st_uid != os.getuid():
            raise ValueError("Unexpected Azure cache file")
        with target.open("xb") as dst:
            os.fchmod(dst.fileno(), 0o600)
            shutil.copyfileobj(src, dst)


@contextlib.contextmanager
def qa_environment(tenant, subscription):
    # Enforce canonical IDs at the subprocess boundary, even for library callers.
    if str(uuid.UUID(tenant)) != tenant or str(uuid.UUID(subscription)) != subscription:
        raise ValueError("Expected canonical Azure identifiers")
    # Only the child CLI sees this account selection. Never switch the bench.
    with tempfile.TemporaryDirectory(prefix="openprofiler-qa-", dir="/dev/shm") as private:
        source = Path.home() / ".azure"
        for name in ("azureProfile.json", "msal_token_cache.json"):
            copy_cache(source / name, Path(private) / name)
        env = dict(os.environ, AZURE_CONFIG_DIR=private, AZURE_CORE_COLLECT_TELEMETRY="no")
        subprocess.run(
            ["/usr/bin/az", "account", "set", f"--subscription={subscription}"],
            env=env, check=True, capture_output=True, timeout=20,
        )
        result = subprocess.run(
            ["/usr/bin/az", "account", "show", "-o", "json"],
            env=env, check=True, capture_output=True, timeout=20,
        )
        account = json.loads(result.stdout)
        if account["tenantId"] != tenant or account["id"] != subscription:
            raise ValueError("Wrong subscription or tenant")
        yield env


def run(root, tenant, subscription):
    check_publisher(root)
    for name in FILES:
        check_private(root / name)
    with qa_environment(tenant, subscription) as env:
        result = subprocess.run(
            ["/usr/bin/python3", "-I", "-B", "qa_usage.py"],
            cwd=root, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL, timeout=280,
        )
        return result.returncode


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--install", action="store_true")
    parser.add_argument("--tenant", type=uuid.UUID, required=True)
    parser.add_argument("--subscription", type=uuid.UUID, required=True)
    args = parser.parse_args()
    tenant, subscription = str(args.tenant), str(args.subscription)
    if args.install:
        root = Path.cwd()
        check_publisher(root)
        # Verify the selected scope. The first live read tests the sign-in.
        with qa_environment(tenant, subscription):
            install(root, json.load(sys.stdin))
        return 0
    return run(Path(__file__).resolve().parent, tenant, subscription)


if __name__ == "__main__":
    try:
        sys.exit(main())
    except (OSError, ValueError, KeyError, TypeError, SyntaxError, subprocess.SubprocessError) as error:
        sys.exit("Publisher setup or execution failed: " + type(error).__name__)
