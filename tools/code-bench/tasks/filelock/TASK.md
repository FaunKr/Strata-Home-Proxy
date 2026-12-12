# An async lock dropped after its acquiring task finished stays held

An `AsyncFileLock` or `AsyncSoftFileLock` can stay held after nobody owns it.
When the coroutine that acquired the lock ran in a task that has since
finished (for example through `asyncio.run`) and the lock is then dropped, the
lock file remains. Another lock on the same path cannot take it: a non-blocking
probe times out even though the process that held it no longer does. Dropping
an async lock whose acquiring task is still running releases it as it should.

What we need:

- When an async lock is garbage-collected after the task that acquired it has
  finished, it releases its hold and its lock file goes away.
- A lock that a running task still holds keeps its hold when another reference
  is dropped.
- A lock dropped with no event loop running behaves as it does today, for a
  synchronous and an asynchronous backend.
- Nothing else about acquiring, releasing or sharing locks changes.

To see it: acquire an async lock with `asyncio.run`, drop the last reference,
and try to take the same path with a non-blocking synchronous lock. Today the
probe fails with a timeout; afterwards it succeeds. The project's tests run
offline from the prepared folder:

```sh
./.venv/bin/python -m pytest
```

There is no internet. Dependencies are already installed in `.venv`; if you
need another package, install it with
`./.venv/bin/python -m pip install <package>`. The project's own package is
not available from the configured index, and the score runs with the prepared
dependencies only.

All tests must pass at the end: the ones that were in the repository before
you started as well as the ones you add. Fix every earlier test you break.
