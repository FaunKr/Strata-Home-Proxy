#!/usr/bin/env python3
"""Builds a repo task of the code benchmark from a real commit, at image build.

  prepare_repo_task.py <task folder> <clone|-> <out>

The task folder (tasks/<name>) has repo.json: the project's git URL, the
commit range of the reference change, the test command, optionally the
hidden test files, the language and how its dependencies are installed
(cargo, pip or npm). From the clone (or from the URL, when the second
argument is `-`) this writes <out>/repos/<name>/:

  checkout/   the tree before the range as a single fresh commit, crates
              vendored / a pip venv made / an npm node_modules installed,
              cargo offline, the test binaries prebuilt
  hidden/     the test files laid over the agent's work to score it: the ones
              repo.json names, else the files the range adds or changes under
              a tests folder
  task.json   the base commit, the command, the language, the install kind,
              the import paths of a pip task, the counted tests (those that
              fail on the checkout with the hidden tests laid over and pass
              with the reference), the tests that pass on the checkout and the
              warnings it already has, by the lint of the packages the command
              scores; a lint that fails or times out fails the build
  reference.diff  the range's own change, which a run's size is measured
              against

The vendored crates go to <out>/vendor/<name>. Then it checks the task with
the runner's own scoring and real toolchain: after task.json exists, a fresh
copy of the reference is scored again against the stored counted list, and the
plain checkout too; both counts are printed. The range's own change must
score all counted tests and break none, and the untouched checkout fewer.
repo.json also pins how many counted tests the task has: another number fails
the build. hidden/, task.json and reference.diff are for root only, so the
agent cannot read what scores it.

Some fixes change tests rather than add them (snapshot files, say). So the
counted set is fail-to-pass: a test counts when it does not pass on the
checkout with the hidden tests laid over and passes with the reference. A
test that passed on the plain checkout stays out when the hidden tests stop
its test binary from building there (they need code the range adds): it is an
earlier test, not one the change makes pass.
"""

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import runner  # noqa: E402
from runner import GIT_ENV  # noqa: E402

CARGO = os.environ.get("CARGO_BIN", "cargo")
PYTHON = os.environ.get("PYTHON_BIN", sys.executable)
NPM = os.environ.get("NPM_BIN", "npm")
# The pip that can read a PEP 751 lock file (`pylock.toml`) and pyproject
# dependency groups; Debian's own is older. The venv keeps it, so a pip task's
# agent can install from the relay with the same pip. The version is pinned
# once for the image and local runs in `pip-version` next to this file.
PIP_VERSION_FILE = os.environ.get("PIP_VERSION_FILE") or os.path.join(
    os.path.dirname(os.path.abspath(__file__)), "pip-version"
)


def pinned_pip_version():
    """The pip version `pip-version` pins, read where the venvs are made."""
    with open(PIP_VERSION_FILE, encoding="utf-8") as f:
        return f.readline().strip()


PIP_VERSION = pinned_pip_version()
GIT_ID = ["-c", "user.name=code-bench", "-c", "user.email=code-bench@localhost"]
# What a pip or npm install leaves beside the source: dependencies, never part
# of the checkout's tree or the agent's change.
DEPENDENCY_DIRS = (".venv/", "node_modules/", "*.egg-info/")


def git(repo, *args, stdin=None):
    return subprocess.run(
        ["git", "-C", repo, *GIT_ID, *args],
        env=dict(os.environ, **GIT_ENV),
        input=stdin,
        capture_output=True,
        check=True,
    ).stdout


def run(args, folder, env=None, check=True):
    return subprocess.run(
        args,
        cwd=folder,
        env=dict(os.environ, **(env or {})),
        capture_output=True,
        text=True,
        check=check,
    )


def project_name(folder, spec):
    """A pip project's own package name, from repo.json or pyproject.toml."""
    if spec.get("package"):
        return spec["package"]
    path = os.path.join(folder, "pyproject.toml")
    try:
        with open(path, "rb") as f:
            data = tomllib.load(f)
        return (data.get("project") or {}).get("name")
    except (OSError, tomllib.TOMLDecodeError):
        return None


def toml_structure(line):
    """`line` without its TOML comment and quoted strings: what its brackets
    say, not text that happens to look like one (a version string with `[`)."""
    kept, quote, escaped = [], None, False
    for ch in line:
        if quote:
            if escaped:
                escaped = False
            elif quote == '"' and ch == "\\":
                escaped = True
            elif ch == quote:
                quote = None
            continue
        if ch in "\"'":
            quote = ch
        elif ch == "#":
            break
        else:
            kept.append(ch)
    return "".join(kept)


def without_top_level_keys(path, names, out):
    """`path` without the top-level array keys `names`, written to `out`.
    A lock file made for another Python still pins every version, hash and
    URL; only its environment guard is dropped, so its own `requires-python`
    checks apply. A key's array may be one line or several."""
    kept, depth = [], 0
    with open(path, encoding="utf-8") as f:
        for line in f:
            if depth > 0:
                # Inside a key's array: skip until its closing bracket, which
                # may be on the same line it opened on.
                structure = toml_structure(line)
                depth = max(depth + structure.count("[") - structure.count("]"), 0)
                continue
            if any(re.match(rf"^{re.escape(name)}\s*=\s*\[", line) for name in names):
                structure = toml_structure(line)
                depth = max(structure.count("[") - structure.count("]"), 0)
                continue
            kept.append(line)
    os.makedirs(os.path.dirname(out), exist_ok=True)
    with open(out, "w", encoding="utf-8") as f:
        f.writelines(kept)
    return out


def pip_install(folder, spec):
    """A pip task's locked dependencies in a venv of the checkout's own, then
    its own package built once from the starting checkout so generated files
    (a VCS version module) are there. The venv's copy is the starting code,
    never the reference change; the tests import the agent's source through
    `pythonpath`, so a change is what they score."""
    venv = os.path.join(folder, ".venv")
    run([PYTHON, "-m", "venv", venv], folder)
    pip = os.path.join(venv, "bin", "pip")
    run(
        [pip, "install", "--quiet", "--disable-pip-version-check", "--no-cache-dir",
         "--upgrade", f"pip=={PIP_VERSION}"],
        folder,
    )
    lock = os.path.join(folder, "pylock.toml")
    if os.path.isfile(lock):
        group = spec.get("pip_group") or "test"
        with tempfile.TemporaryDirectory(prefix="code-bench-lock-") as tmp:
            # pip reads a lock under its own name, and --group selects the
            # task's group instead of the lock's default groups.
            clean = without_top_level_keys(
                lock, ("environments", "default-groups"), os.path.join(tmp, "pylock.toml")
            )
            run(
                [pip, "install", "--quiet", "--disable-pip-version-check", "--no-cache-dir",
                 "--group", f"{clean}:{group}"],
                folder,
            )
    else:
        requirements = spec.get("requirements") or "requirements.txt"
        if not os.path.isfile(os.path.join(folder, requirements)):
            sys.exit(f"{spec['name']}: no pylock.toml or {requirements}")
        run(
            [pip, "install", "--quiet", "--disable-pip-version-check", "--no-cache-dir",
             "-r", requirements],
            folder,
        )
    if project_name(folder, spec):
        # The checkout has no history or tags, so the project's VCS version
        # cannot be read from it; the clone's nearest tag stands in.
        version = spec.get("version") or "0.0.0"
        run(
            [pip, "install", "--quiet", "--disable-pip-version-check", "--no-cache-dir",
             "--no-deps", "."],
            folder,
            {
                "SETUPTOOLS_SCM_PRETEND_VERSION": version,
                "VCS_VERSIONING_PRETEND_VERSION": version,
            },
        )


def npm_install(folder, spec):
    """An npm task's dependencies in a node_modules of the checkout's own.
    Install scripts are skipped: the browser tests and the package build need
    them, and neither is part of a task; the test runner itself needs none."""
    env = {
        "PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD": "1",
        "npm_config_cache": os.path.join(tempfile.gettempdir(), "code-bench-npm-cache"),
    }
    run(
        [NPM, "install", "--no-audit", "--no-fund", "--ignore-scripts"],
        folder,
        env,
    )


def install_dependencies(folder, spec):
    """The task's locked dependencies, by the kind of project it is."""
    kind = runner.install_kind(spec)
    if kind == "pip":
        pip_install(folder, spec)
    elif kind == "npm":
        npm_install(folder, spec)


def exclude_dependencies(folder):
    """Keeps the installed dependencies out of the checkout's one commit;
    they stay in its working tree, where a run copies them with it."""
    path = os.path.join(folder, ".git", "info", "exclude")
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "a", encoding="utf-8") as f:
        for name in DEPENDENCY_DIRS:
            f.write(name + "\n")



def baseline_warnings(name, folder, language, command, spec=None):
    """What the checkout warns already, by the task's own linter rules and
    only on the packages its test command scores: a lint that fails or times
    out stops the build instead of looking like a clean checkout. `spec` is
    the task's repo.json while its task.json does not exist yet."""
    kind = runner.install_kind(spec if spec is not None else {"language": language})
    packages = runner.cargo_packages(command) if kind == "cargo" else None
    try:
        return runner.lint_warnings(
            folder,
            language,
            packages=packages,
            strict=True,
        )
    except runner.LintError as e:
        sys.exit(f"{name}: the checkout's lint fails: {e}")



def range_ends(spec):
    """The first and last commit of the reference change: repo.json's range,
    or its single commit."""
    if "range" in spec:
        first, last = spec["range"]
    else:
        first = last = spec["commit"]
    return first, last


def hidden_paths(clone, first, last, spec, name):
    """The files laid over the checkout as hidden tests: those repo.json
    names, else the files the range adds or changes under a tests folder.
    Every one must exist at the range's last commit."""
    paths = spec.get("hidden")
    if paths is None:
        names = (
            git(clone, "diff", "--name-only", "--diff-filter=AM", f"{first}^", last)
            .decode()
            .split("\n")
        )
        paths = sorted(n for n in names if n and "tests" in n.split("/")[:-1])
    paths = sorted(paths)
    for path in paths:
        try:
            git(clone, "cat-file", "-e", f"{last}:{path}")
        except subprocess.CalledProcessError:
            sys.exit(f"{name}: hidden file {path} is not at {last}")
    return paths


def lay_over(clone, commit, paths, folder):
    for path in paths:
        target = os.path.join(folder, path)
        os.makedirs(os.path.dirname(target), exist_ok=True)
        with open(target, "wb") as f:
            f.write(git(clone, "show", f"{commit}:{path}"))


def checkout(clone, base, folder, vendor, spec):
    """The tree at `base` as one fresh commit, its dependencies installed;
    returns its id."""
    os.makedirs(folder)
    tree = git(clone, "archive", "--format=tar", base)
    subprocess.run(["tar", "-x", "-C", folder], input=tree, check=True)
    kind = runner.install_kind(spec)
    if kind == "cargo":
        # The crates from the image, never the internet.
        sources = subprocess.run(
            [CARGO, "vendor", "--locked", "--versioned-dirs", vendor],
            cwd=folder,
            capture_output=True,
            text=True,
            check=True,
        ).stdout
        config = os.path.join(folder, ".cargo", "config.toml")
        os.makedirs(os.path.dirname(config), exist_ok=True)
        with open(config, "a", encoding="utf-8") as f:
            f.write("\n# The code benchmark: crates from the image, no network.\n")
            f.write(sources)
            f.write("\n[net]\noffline = true\n")
    else:
        install_dependencies(folder, spec)
    git(folder, "init", "-q", "-b", "main")
    exclude_dependencies(folder)
    git(folder, "add", "-A")
    git(folder, "commit", "-q", "-m", "The repo before the change")
    return git(folder, "rev-parse", "HEAD").decode().strip()


def counted_tests(after, before_plain, before_hidden):
    """The fail-to-pass tests: they do not pass on the checkout with the
    hidden tests laid over and pass with the reference. A test that passed on
    the plain checkout stays out when its test binary did not build under the
    hidden tests, since the overlay then hides only that they were tests of
    the checkout already."""
    before_ok = {name for name, result in before_hidden.items() if result == "ok"}
    ran = {runner.result_group(name) for name in before_hidden}
    earlier = {
        name
        for name, result in before_plain.items()
        if result == "ok" and runner.result_group(name) not in ran
    }
    return sorted(
        name
        for name, result in after.items()
        if result == "ok" and name not in before_ok and name not in earlier
    )



def clone_url(spec, name):
    """The task's repository at its pinned commits, in a folder of its own."""
    url = spec.get("url")
    if not url:
        sys.exit(f"{name}: repo.json names no url (pass a clone instead of `-`)")
    folder = tempfile.mkdtemp(prefix=f"code-bench-{name}-clone-")
    subprocess.run(
        ["git", "clone", "--quiet", "--filter=blob:none", url, folder], check=True
    )
    return folder


def main(task_dir, clone, out):
    with open(os.path.join(task_dir, "repo.json"), encoding="utf-8") as f:
        spec = json.load(f)
    name = os.path.basename(os.path.normpath(task_dir))
    spec.setdefault("name", name)
    first, last = range_ends(spec)
    base = git(clone, "rev-parse", f"{first}^").decode().strip()
    if not spec.get("version"):
        try:
            spec["version"] = git(clone, "describe", "--tags", "--abbrev=0", base).decode().strip()
        except subprocess.CalledProcessError:
            spec["version"] = "0.0.0"
    command = spec["command"]
    language = spec.get("language")
    root = os.path.join(out, "repos", name)
    folder = os.path.join(root, "checkout")
    vendor = os.path.join(out, "vendor", name)
    # The runner's own scoring reads the checkout from here, as at a run.
    runner.REPO_TASKS_DIR = os.path.join(out, "repos")
    base_id = checkout(clone, base, folder, vendor, spec)

    # Builds the test binaries, so a run only builds what the agent changed.
    before_plain, output = tests_with(folder, out, name, None, spec, command)
    if not before_plain:
        sys.exit(f"{name}: the checkout's tests do not run:\n{output[-4000:]}")
    # What the checkout warns already, by the task's own linter rules: a
    # change is charged only the warnings beyond these. A lint that fails or
    # times out stops the build.
    warnings = baseline_warnings(name, folder, language, command, spec)

    paths = hidden_paths(clone, first, last, spec, name)
    lay_over(clone, last, paths, os.path.join(root, "hidden"))

    # The checkout with the hidden tests laid over, scored the way a run is:
    # what must fail for a counted test and what the starting point passes.
    # A test binary they cannot build on the checkout leaves no result; the
    # test is then not known to fail, and counted_tests keeps the checkout's
    # earlier tests out.
    # Some projects' tests time a short budget and fail at random when every
    # core is busy: each of these runs goes once more when a test failed, and
    # a test passes when it passed in either (runner.run_again_if_failed), as
    # a run is scored. A counted test then fails in both runs.
    before_hidden, _ = runner.run_again_if_failed(
        *tests_with(folder, out, name, None, spec, command, hidden=True),
        lambda: tests_with(folder, out, name, None, spec, command, hidden=True),
    )

    # The range's own change with the hidden tests over it: what full marks
    # look like, as a run is scored.
    after, after_output = runner.run_again_if_failed(
        *tests_with(
            folder, out, name, reference(clone, base, last), spec, command, hidden=True
        ),
        lambda: tests_with(
            folder, out, name, reference(clone, base, last), spec, command, hidden=True
        ),
    )
    counted = counted_tests(after, before_plain, before_hidden)
    if not counted:
        no_counted_tests(name, after_output)
    check_count(name, spec, counted)
    # An earlier test the range removes or renames is no test the range breaks:
    # only those that still exist with the reference count as before.
    before_ok = {k for k, v in before_plain.items() if v == "ok"} | {
        k for k, v in before_hidden.items() if v == "ok"
    }
    removed = (set(before_plain) | set(before_hidden)) - set(after)
    passing_before = sorted(before_ok - set(counted) - removed)
    failing = sorted(
        k
        for k, v in after.items()
        if v != "ok" and k not in before_plain and k not in before_hidden
    )
    broken = sorted(k for k in passing_before if after.get(k) != "ok")
    if failing or broken:
        sys.exit(f"{name}: the range itself fails {failing + broken}:\n{after_output[-4000:]}")

    task_file = os.path.join(root, "task.json")
    with open(task_file, "w", encoding="utf-8") as f:
        json.dump(
            {
                "base": base_id,
                "command": command,
                "language": language,
                "install": runner.install_kind(spec),
                "pythonpath": spec.get("pythonpath") or [],
                "counted": counted,
                "passing_before": passing_before,
                "warnings": warnings,
            },
            f,
            indent=1,
        )
    # The range's own change: the reference a run's size is measured against.
    reference_file = os.path.join(root, "reference.diff")
    with open(reference_file, "w", encoding="utf-8") as f:
        f.write(change_of(clone, base, last).decode("utf-8", "replace"))
    os.chmod(reference_file, 0o600)

    # The runner's own scoring on a fresh copy, after task.json exists: the
    # gates before it read `after`, which `counted` came from, so they cannot
    # fail. This scoring reads the stored list, in a folder of its own, and
    # prints both it and what the untouched checkout scores.
    with open(task_file, encoding="utf-8") as f:
        stored = json.load(f)
    reference_results, reference_output = runner.run_again_if_failed(
        *tests_with(
            folder, out, name, reference(clone, base, last), spec, command, hidden=True
        ),
        lambda: tests_with(
            folder, out, name, reference(clone, base, last), spec, command, hidden=True
        ),
    )
    problem = check_scores(name, stored, reference_results, before_hidden)
    if problem:
        os.remove(task_file)
        sys.exit(f"{problem}:\n{reference_output[-4000:]}")

    # Only the runner (root) reads what scores the agent's work.
    os.chmod(os.path.join(root, "hidden"), 0o700)
    os.chmod(task_file, 0o600)
    print(f"{name}: {len(passing_before)} passing before, "
          f"{len(paths)} hidden files")



def reference(clone, base, last):
    """The range's own change, to apply to a fresh copy of the checkout."""
    change = change_of(clone, base, last)

    def prepare(copy):
        git(copy, "apply", "--whitespace=nowarn", "-", stdin=change)

    return prepare


def no_counted_tests(name, after_output):
    """The build stops when the range makes no test pass that the checkout
    fails, naming the reference run's output."""
    sys.exit(
        f"{name}: the range adds no test that fails before and passes after:\n"
        f"{after_output[-4000:]}"
    )


def check_count(name, spec, counted):
    """repo.json pins how many counted tests the task has: another number
    stops the build, so a test tree that changed is noticed."""
    pinned = spec.get("counted")
    if not isinstance(pinned, int) or isinstance(pinned, bool) or len(counted) != pinned:
        sys.exit(
            f"{name}: counted {len(counted)} tests, repo.json pins {pinned!r}: {counted}"
        )


def check_scores(name, task, reference_results, plain_results):
    """The gates after task.json, with the stored counted list: a fresh copy
    of the reference scores every counted test and breaks none, and the
    untouched checkout scores fewer. Both counts are printed; what went wrong,
    or None."""
    full, total, broken = runner.repo_score(task, reference_results)
    plain, _, _ = runner.repo_score(task, plain_results)
    print(f"{name}: reference {full}/{total}, plain checkout {plain}/{total}")
    if full != total or broken:
        return f"{name}: the reference scores {full}/{total}, broken {broken}"
    if plain >= total:
        return f"{name}: the untouched checkout already passes all {total} counted tests"
    return None


def change_of(clone, base, commit):
    """The reference change: `base` through `commit`, in git's apply format."""
    return git(clone, "diff", "--binary", base, commit)


def tests_with(folder, out, name, prepare, spec, command, hidden=False):
    """A fresh copy of the checkout with `prepare(copy)` applied, its tests'
    outcomes and the test tool's output; no outcomes when they do not build.
    With `hidden`, the task's own hidden test files are laid over the copy
    first, as a run does."""
    copy = tempfile.mkdtemp(dir=out)
    try:
        runner.copy_checkout(name, copy)
        # As a run hands its folder to the agent: the tests run as `agent`,
        # which needs to write in the copy.
        runner.give_to_agent(copy)
        if prepare is not None:
            prepare(copy)
        return runner.repo_results(name, copy, command, spec=spec, hidden=hidden)
    finally:
        shutil.rmtree(copy)


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    task_dir, clone_arg, out = sys.argv[1:]
    if clone_arg == "-":
        with open(os.path.join(task_dir, "repo.json"), encoding="utf-8") as f:
            clone = clone_url(json.load(f), os.path.basename(os.path.normpath(task_dir)))
        try:
            main(task_dir, clone, out)
        finally:
            shutil.rmtree(clone, ignore_errors=True)
    else:
        main(task_dir, clone_arg, out)
