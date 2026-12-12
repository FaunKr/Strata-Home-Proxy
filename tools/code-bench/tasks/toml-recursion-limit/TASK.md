# The recursion limit is not applied to dotted keys

A document whose keys are nested past the parser's recursion limit is still
accepted when the keys are written as dotted keys (`a.b.c = 1`) or as a
table header with dots (`[a.b.c]`). The recursion limit already rejects deeply
nested values and inline tables, but dotted keys slip past it. Callers that
recurse over keys, such as serde, then recurse without a bound instead of
getting a parse error.

What we need:

- The recursion limit applies to the keys of a key/value pair and of a table
  header, dotted or not, as it does to nested values.
- At the limit, the parser reports the same recursion-depth error as for
  nested values, at the key that crosses the limit, and reports nothing for
  the keys beyond it.
- A dotted key within the limit parses exactly as before, and the next
  key/value pair or table starts its own key depth.
- The parser's snapshot tests record the old answers for the dotted-key cases
  at and over the limit; their expected output changes with the fix.

To see it: parse `a.b = 1` with a recursion limit of 0. Today it parses
without an error; it should report the recursion-depth error, as a nested
value at a limit of 0 does. The parser's own snapshot tests
(`cargo test -p toml_parser --test testsuite parse_document::`) show the
dotted-key cases at and over the limit today.
