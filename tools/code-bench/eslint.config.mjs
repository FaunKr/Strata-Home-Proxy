// The code benchmark's ESLint rules for a task's JavaScript files: the
// recommended set (its version is pinned in tools/code-bench/lint-versions),
// with nothing of the task's own config. The runner passes this file with
// --no-config-lookup, so a project's own config changes no warning.
import js from "@eslint/js";

export default [js.configs.recommended];
