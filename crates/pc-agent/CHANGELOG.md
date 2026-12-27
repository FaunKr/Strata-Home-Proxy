# PC service changelog

What each version brings, newest first. The web UI's PC service card shows
the versions an update brings; each line is written for the user. Rules:
`docs/pc-service.md`.

## 1.8.1

- *Keep conversations across restarts* now works for every model whose engine supports it, Qwen4 included: before, no model counted as one, so the Strata page listed all of them under *Not for*.

## 1.8.0

- *Keep conversations across restarts* on the Strata page: Strata keeps its conversation cache on the SSD for every model whose engine supports it, so a long conversation picks up after a restart, a reboot or standby without reading its whole prompt again.
- Saved conversations not used for the chosen time (6 hours to 7 days, or never) are deleted every hour, and turning the switch off deletes them all.
- While conversations are kept, the PC service stops Strata cleanly (also for gaming mode, standby and its own updates), so the engine writes the conversations it has not saved yet.

## 1.7.2

- When the PC service cannot stop Strata, Strata jobs and *Force restart Strata* fail with that error, and gaming mode or standby leave the running Strata alone instead of starting a second one.
- A PC service update that cannot stop a running Strata refuses with the stop error.

## 1.7.1

- Model downloads from Hugging Face and other HTTPS hosts work: the PC service could not open HTTPS connections, so every download fell back to Strata's setup.
- When Strata's Python has no pip, the PC service adds it before installing the Hugging Face packages.
- A model download gives the file list up to 3 minutes instead of 1, and writes why it leaves a download to Strata's setup to the PC service's log too, where it stays after the job's output moves on.

## 1.7.0

- Downloads Qwen4-35B-A3B's files itself too (every build, its PLE table and the files that go with it), at the speed of other models' downloads.

## 1.6.1

- Qwen4-35B-A3B's Compact, Balanced and Ultra builds show their size, their context and the sampling Strata gives them on the Strata page, and their context can be changed there. Deleting one frees its files; files another model still uses stay.
- Hy4-Flash, Ling-3.2-Air and Inkling-2 show the sampling Strata gives them instead of "greedy".

## 1.6.0

- Downloads a model's files itself before Strata's setup: from Hugging Face the way the `hf` tool does, from other hosts over parallel connections, resumed on Retry; the number of connections is set in *Strata → Connection*, section *Downloads*.

## 1.5.0

- In relay mode, tells the proxy how many bytes of each request reached Strata, so the web UI's Transport check shows where a broken request lost them.

## 1.4.1

- Stopping Strata, *Force restart Strata* and updates of the PC service work again after Strata was stopped cleanly while an expert profile learned.

## 1.4.0

- Restarts the PC when the proxy asks for a Planned restart (*Restart at next sleep* on the Overview), without installing Windows updates.

## 1.3.1

- Stopping Strata cleanly while an expert profile learns no longer ends the PC service too.

## 1.3.0

- Learned expert profiles: each model can learn expert profiles of its own from your requests, switch between them and back to Standard, all from Engine settings. Benchmarks never teach them.
- While an expert profile learns, Strata stops cleanly, so the engine saves what it learned before it ends.

## 1.2.0

- Reports the graphics card's power in watts on AMD cards, from the Adrenalin driver, so the Overview and the metrics endpoint show it.

## 1.1.0

- Tells the web UI Strata's speed switches and the documented engine environment variables that suit this PC, so the optimization prompt can suggest them.

## 1.0.1

- Models start again after a Strata update deleted an older Strata folder their settings pointed into: the PC service sets them up again by itself.

## 1.0.0

- The first stable release, together with Strata Home Proxy 1.0.0. Nothing changes on the PC.

## 0.2.2

- Installs the Python package jsonschema into Strata's Python, so Strata checks JSON answers against the schema a request asks for.

## 0.2.1

- Relay mode switches on or off in the web UI under Strata → Connection; Strata restarts with it once it has finished its requests.

## 0.2.0

- Lists the models to install from Strata's own catalog, with the memory each one needs.
- Installed models keep working when Strata's catalog cannot be read.
- Switches Pictures on or off for an installed model with one setup run.
- Shows and saves each installed model's Engine options and Engine environment in Engine settings, with one restart.
- Applies, undoes and turns off a preset; a tune shows its steps and measured speeds, and an engine download its progress.
- Runs a Strata set up from the web UI with the Strata Terminal (`strata serve`).
- Relay mode: with `relay = true` in the TOML, Strata listens on the PC only and the proxy reaches it through the PC service.
