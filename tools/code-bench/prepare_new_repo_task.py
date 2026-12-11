#!/usr/bin/env python3
"""Checks a new-repo task of the code benchmark, at image build.

  prepare_new_repo_task.py <task folder> <out>

The task folder (tasks/<name>) has TASK.md, `hidden/` (pytest tests that drive
the build and start commands TASK.md names) and `reference/` (a working
project). This copies the hidden tests to <out>/new-repos/<name>/hidden and
checks with the runner's own scoring that the reference passes every hidden
test and that an empty folder passes fewer. Otherwise it fails, and so does
the image build. hidden/ is for root only, so the agent cannot read what
scores it; the caller deletes the task folder's build copies afterwards
(the Dockerfile's `rm -rf /build`), so the reference stays out of the image.
"""

import os
import shutil
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import runner  # noqa: E402


def copy_reference(source, folder):
    """The reference project's files into a fresh folder."""
    for dirpath, dirs, names in os.walk(source):
        dirs[:] = [d for d in dirs if d != "__pycache__"]
        for name in names:
            if name.endswith(".pyc"):
                continue
            full = os.path.join(dirpath, name)
            target = os.path.join(folder, os.path.relpath(full, source))
            os.makedirs(os.path.dirname(target), exist_ok=True)
            shutil.copyfile(full, target)


def main(task_dir, out):
    name = os.path.basename(os.path.normpath(task_dir))
    hidden = os.path.join(task_dir, "hidden")
    reference = os.path.join(task_dir, "reference")
    for needed in (hidden, reference):
        if not os.path.isdir(needed):
            sys.exit(f"{name}: {needed} is missing")
    root = os.path.join(out, "new-repos", name)
    target = os.path.join(root, "hidden")
    os.makedirs(root, exist_ok=True)
    shutil.rmtree(target, ignore_errors=True)
    shutil.copytree(
        hidden, target, ignore=shutil.ignore_patterns("__pycache__", "*.pyc")
    )
    runner.NEW_REPO_TASKS_DIR = os.path.join(out, "new-repos")

    # The reference implementation: what full marks look like.
    folder = tempfile.mkdtemp(dir=out)
    try:
        copy_reference(reference, folder)
        passed, total, output = runner.score_new_repo(name, folder)
    finally:
        shutil.rmtree(folder, ignore_errors=True)
    if not total:
        shutil.rmtree(root, ignore_errors=True)
        sys.exit(f"{name}: the hidden tests name no test:\n{output}")
    if passed != total:
        shutil.rmtree(root, ignore_errors=True)
        sys.exit(f"{name}: the reference passes {passed}/{total} hidden tests:\n{output}")

    # The starting point: an empty folder, which must pass fewer.
    folder = tempfile.mkdtemp(dir=out)
    try:
        empty_passed, _, empty_output = runner.score_new_repo(name, folder)
    finally:
        shutil.rmtree(folder, ignore_errors=True)
    if empty_passed >= total:
        shutil.rmtree(root, ignore_errors=True)
        sys.exit(
            f"{name}: an empty folder passes {empty_passed}/{total} hidden tests:\n"
            + empty_output
        )

    # Only the runner (root) reads what scores the agent's work.
    os.chmod(target, 0o700)
    print(
        f"{name}: {total} hidden tests pass with the reference, "
        f"{empty_passed} with an empty folder"
    )


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    main(*sys.argv[1:])
