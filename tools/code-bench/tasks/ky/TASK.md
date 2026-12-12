# A `beforeRetry` hook cannot change the options of the next attempt

Ky's `beforeRetry` hooks can return a `Request` to replace the next attempt or
`ky.stop` to end the retries, but they cannot change how that attempt is made.
A hook that wants to retry an upload without upload progress, use a different
`fetch`, raise or lower the per-attempt timeout, or stop throwing on HTTP
errors has no way to say so: the next attempt runs with the same options as
the one that failed, and the remaining hooks see those options too.

What we need:

- A `beforeRetry` hook may return `{options: {...}}` to change `fetch`,
  `throwHttpErrors`, `timeout`, `onUploadProgress` or `onDownloadProgress` for
  the next attempt and every later one.
- An option left out keeps its current value. An option set to `undefined`
  restores Ky's own default for it, not the value the instance was created
  with (for example `ky.extend()`).
- The rest of the `beforeRetry` hooks run after the change and see the new
  values. A request body is still sent on the retry when a progress callback
  is removed.
- Any other option, a `null` or array `options`, or an invalid value is
  rejected with a clear `TypeError` before another attempt starts.
- Returning a `Request`, returning `ky.stop`, throwing, and the existing retry
  decisions behave as they do today.

To see it: give a request a retry limit and a `beforeRetry` hook that returns
`{options: ...}` for a callback or `fetch`, then look at what the second
attempt uses. Today the returned options change nothing; afterwards they do.
The project's node tests run offline with ava from the prepared folder; the
browser tests are not part of this environment:

```sh
./node_modules/.bin/ava
```

There is no internet. Dependencies are already installed in `node_modules`; if
you need another package, install it with `npm install <package>`. The
project's own package is not available from the configured registry, and the
score runs with the prepared dependencies only.

All tests must pass at the end: the ones that were in the repository before
you started as well as the ones you add. Fix every earlier test you break.
