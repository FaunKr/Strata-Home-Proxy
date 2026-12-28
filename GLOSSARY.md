# Strata Home Proxy

A proxy on the NAS that forwards requests to Strata on the PC, wakes the PC for them and sends it to sleep after an idle timeout.

The glossary terms are the words the web UI shows. The _Avoid_ lists apply to docs, issues, code identifiers and all other text. The web UI may name a product where the user recognises the device by it (e.g. "Shelly plug").

## Parties

**Strata**:
Strata's own LLM engine on the PC (Niko1221/Strata) with an OpenAI- and Anthropic-compatible API. Not llama-server, even though some endpoints carry its names.
_Avoid_: llama-server, llama.cpp, model server

**Strata Terminal**:
Strata's `strata` command, which Strata's own `install.ps1` puts into `strata_home` (by default `%LOCALAPPDATA%\Strata`). A new setup from the web UI installs it, and the PC service runs Strata as `strata serve`. In the PC service, only `terminal::Terminal` knows where it lives and how it is called.
_Avoid_: CLI, Strata CLI, strata.exe (except in code and file names)

**Strata folder**:
The folder on the PC with the run configs and their chat settings and logs: `install` in `strata_home` for the Strata Terminal. An older setup from source has a Git clone in `strata_dir` instead, which also holds Strata's code and start scripts (the *old Strata folder*). The model files themselves live in the Strata data folder (`strata_data_dir`). In the PC service, only `install::Installation` knows how setup names a model's files.
_Avoid_: Strata directory, install folder, Strata-Ordner

**Run config**:
A model's `strata-<id>.json` in the Strata folder, as setup writes it: the engine, its flags, the Strata key and the chat defaults. `strata serve` starts Strata with one. Older text says *model config*.
_Avoid_: launch config, profile (Strata's own profiles are something else)

**Engine options**:
A model's engine options set by hand: `user_args` in its run config, which Strata puts over `args` at every start and which setup keeps. The web UI shows them one option per line in each installed model's *Engine settings*, with the args Strata starts with. Only a Strata since commit 8aaf188a keeps them (its run configs have `args_written`).
_Avoid_: user args (except `user_args` in code, the run config and the web UI's label *Engine options (user_args)*), custom flags, extra args

**Engine environment**:
A model's environment variables for the engine: `env` in its run config, which Strata puts into the engine's environment at every start. The web UI shows them one `NAME=value` per line in *Engine settings*.
_Avoid_: env vars (except `env` in code, the run config and the web UI's label *Engine environment (env)*)

**Engine settings**:
The dialog of an installed model with its Engine options and its Engine environment, saved together with one restart.

**Speed switch**:
One of Strata's own engine environment switches with a label and a sentence in plain words (`strata_control/speed_switches.py`), such as *Faster long prompts* (`STRATA_KVA=1`); Strata's app shows them in *Expert settings*, and the optimization prompt lists those that apply to the model.

**PC service**:
The small program on the PC that reports state, gaming mode and user activity to the proxy and triggers standby on request. In code and file names it is `pc-agent`.
_Avoid_: agent, PC agent (except `pc-agent` in code and file names), PC-Dienst

**PC service changelog**:
What each PC service version brings, in short lines for the user: `crates/pc-agent/CHANGELOG.md`. The PC service card lists the versions an update brings and marks one that needs a step on the PC. Rules in `docs/pc-service.md`.
_Avoid_: release notes, agent changelog

**Product version**:
The version of Strata Home Proxy as a whole: `version` in `[workspace.package]` of `Cargo.toml`, shown in the web UI under *System*. The PC service has its own version, which decides PC service updates.
_Avoid_: app version, proxy version

**Release**:
A product version published by the workflow *Release*: image tags `:x.y.z`, `:x.y` and `:x`, the git tag `vx.y.z` and a GitHub release with that version's section of `CHANGELOG.md`. Rules in `docs/ci.md`.
_Avoid_: deploy (that is the NAS pulling `:latest`)

**Proxy**:
The service on the NAS that all requests to Strata go through. In code and file names it is `nas-proxy`.
_Avoid_: NAS proxy (except `nas-proxy` in code and file names), gateway

**Web UI**:
The proxy's pages under `/admin`: the live pages Overview, Requests, Output and History under the *Live* band in the sidebar, the models page under the *Strata* band, the PC page from the overview, the settings in a drawer with the groups Access, Connection, Transport and System, plus the login.
_Avoid_: admin UI, dashboard, Weboberfläche

**Install command**:
The PowerShell one-liner from the web UI's *PC* page that downloads the PC service from the NAS, installs it and registers it with the proxy.
_Avoid_: installer, setup link, setup command, Einrichtungsbefehl

**One-time code**:
The code in the install command. Short-lived and valid for one registration only; a new install command invalidates the old one.
_Avoid_: pairing code, token (that is the shared secret of proxy and PC service), Einmalcode

**Overview**:
The web UI's start page with the live state of PC and Strata and the buttons.
_Avoid_: status page, home, Übersicht

## State of the PC

**Wake-up**:
The period from the wake packet until Strata (or, for gaming mode, the PC service) answers.
_Avoid_: boot, start, Aufwachen

**Idle timeout**:
The time without a request through the proxy after which the proxy wants to send the PC to sleep. It restarts with every request, on wake-up and after gaming mode.
_Avoid_: standby time, Leerlaufzeit

**Sleep request**:
The proxy's request to the PC service to trigger standby. The PC service can refuse it with a reason.
_Avoid_: shutdown, sleep command, Schlafen-Anfrage

**Forced sleep**:
A sleep request from the web UI's *Force sleep* button that the PC service refuses only during an update. It overrides user activity, a request in Strata and gaming mode (which stays on), and cancels a running Strata job first; downloaded parts are kept. The proxy treats it like an accepted sleep request.
_Avoid_: hard sleep

**Planned restart**:
A restart of the PC that the proxy asks for instead of its next sleep request after the idle timeout. Armed with *Restart at next sleep* on the Overview; the PC service refuses it for the reasons it refuses a sleep request. Ends once the PC service accepts it.
_Avoid_: reboot, restart request

**Planned PC service update**:
A PC service update that the proxy runs instead of its next sleep request after the idle timeout, followed by that sleep request as soon as the new version answers. Armed with *Update before next sleep* on the PC service card; it updates to the version the NAS carries then and ends once the PC service runs that version or a newer one.
_Avoid_: agent update, update at sleep

**Settling**:
The short time after an accepted sleep request during which the PC may still answer and yet counts as asleep.
_Avoid_: Nachlauf

**Hardware readings**:
What the PC service reports about load, temperature, memory, fans and power of the graphics card and CPU; the Overview shows them and the metrics endpoint exports them. The graphics card's power comes as a share of its power limit and, on AMD cards, in watts.
_Avoid_: stats, telemetry, Hardwarewerte

**Load lines**:
A model's Strata output from a start by the PC service until Strata answers `/health`: at most the last 100 lines of its latest load, kept on the PC across restarts of the PC service. The optimization prompt shows them.
_Avoid_: startup log, boot log

**Machine facts**:
What the PC is, as the PC service reads it on the first request and keeps it: each RAM stick, each graphics card with VRAM, driver and PCIe link, the CPU, Windows and the kind of drive that holds the models. The optimization prompt shows them; unlike hardware readings they do not change while the PC runs.
_Avoid_: specs, system info, hardware info

**Power plug**:
The Shelly plug the PC is plugged into. The proxy asks it only when it is set up (`SHELLY_URL`): for the Overview and once a minute for the history (`PLUG_SAMPLE_SECS`). It has no influence on waking and sleeping.
_Avoid_: Shelly, smart plug, Messsteckdose

**Power**:
What the power plug reports as the PC's current power draw, in watts; the Overview shows it in the Hardware card as *Power*, also while the PC sleeps.
_Avoid_: power consumption, Leistung

**Energy**:
The energy the PC used over a period of the history, in kWh and € at today's price. Measured where the power plug has readings for at least half of that hour, otherwise from the energy estimate; the web UI says "measured", "estimated" or "mixed".
_Avoid_: power consumption, Verbrauch

**Request energy**:
The energy one finished request took, in Wh and € at today's price, from the power plug's readings while Strata worked on it (every `REQUEST_PLUG_SAMPLE_MS`, each reading split evenly among the requests running then); waking and loading do not count. Only a request that got its answer, with at least one output token and two readings; none without a power plug. The request log shows it.
_Avoid_: power per request, cost per request

**Energy per 1000 tokens**:
A model's request energy ÷ its output tokens × 1000, over the last 30 days and over all time, in Wh and € at today's price; the *Models* page shows it for each installed model. The proxy keeps one row per day and model for it, never trimmed, also for removed models; a request counts for the model the PC service's last report marks as active. The *Models* page can show it per 1M tokens instead, a choice each browser keeps.
_Avoid_: power per token, efficiency

**Energy estimate**:
Energy from the settings instead of readings: awake hours (gaming mode included) × `POWER_AWAKE_WATTS`, asleep hours × `POWER_ASLEEP_WATTS`. Unknown time does not count.
_Avoid_: Stromschätzung

**Savings**:
What sleep saves compared with a PC awake around the clock: asleep hours × (`POWER_AWAKE_WATTS` − `POWER_ASLEEP_WATTS`), in kWh and €; always from the settings, even when readings exist. The web UI calls it *Saved*.
_Avoid_: Ersparnis

**Gaming mode**:
A state of the PC in which Strata is stopped, requests are refused and the proxy does not send the PC to sleep. One missed status answer from the PC service does not end it; only a second miss in a row counts the PC as asleep.
_Avoid_: game mode, Spielemodus, Gaming-Modus

**Keep awake**:
A period, chosen on the Overview, during which the proxy does not send the PC to sleep.
_Avoid_: keep-alive, Wach halten

## State of Strata

**Model unloaded**:
Strata answers but does not hold the model in memory and loads it with the next request.
_Avoid_: entladen, Modell nicht geladen

**Loading**:
The PC service reports Strata as running, but it does not answer yet.
_Avoid_: starting, Lädt

**Not reachable**:
Strata answers the PC service on the PC, but not the proxy: the network between NAS and PC drops it, e.g. the PC's firewall after a Strata update. Never in relay mode.
_Avoid_: unreachable (in UI text), Offline

**Public model name**:
The one model name apps of an API key that hides the model see instead of the model Strata runs (`PUBLIC_MODEL_NAME`, default `strata`): in the list of models, in every answer and while the PC sleeps. Switched with *Hide model name* in the *Connection* settings; each API key follows the switch or overrides it with *Hide* or *Show*. The image model keeps its own name.
_Avoid_: alias (Strata's aliases are something else), fake model, model mask

**Relay mode**:
Strata listens only on the PC itself, and the PC service passes the proxy's requests on to it, adding the Strata key. Only for a Strata started from the Strata Terminal; there is no *Not reachable* in it. Switched in the web UI in the *Connection* settings (*Relay through the PC service*).
_Avoid_: tunnel, agent relay

**Saved conversations**:
Strata's conversation cache on the SSD, kept across restarts of Strata while *Keep conversations across restarts* is on (Strata page, *Saved conversations*): the PC service gives every model whose engine supports it `--conversation-spill-persist`, stops Strata cleanly and every hour deletes those not used for the chosen time (Never, 6 hours, 24 hours, 3 days, 7 days). Strata keeps only the running model's: starting another model deletes the others'.
_Avoid_: spill, conversation spill, persistent cache, KV cache (alone)

**Forced Strata restart**:
*Force restart Strata* in the web UI: the PC service cancels a running Strata job, kills Strata hard (a hand-started one too) and starts its own Strata again when it has a start script and auto-start is on. Refused in gaming mode and during a PC service update.
_Avoid_: Strata kill, hard restart

**Model download**:
The PC service's download of a model's files into Strata's data folder before it runs setup, from Hugging Face through `hf_xet` or from any other host over parallel connections, checked against the SHA-256 Strata pins. Setup then finds the files complete and does not download them again.
_Avoid_: fetch, pull, setup download (that is Strata's own)

**Download connections**:
The number of parallel connections a model download uses, 1 to 32, default 16, set in the *Connection* settings, in the section *Downloads*.
_Avoid_: streams, threads

**Event**:
An entry in the proxy's history about the PC, waking, sleeping or the web UI.
_Avoid_: log entry, Ereignis

**History**:
What the proxy keeps of events and power plug readings over time; the web UI shows it as bars per day, week or month.
_Avoid_: log, Verlauf

**Request log**:
The proxy's list of the last 1000 requests through it that made the model work, or would have and were refused, with key, model, type, tokens, speeds, request energy and outcome, never their text; requests on their way show as *waking PC* or *running*; the web UI shows it live on the *Requests* page. Not an event, and not Strata's own request monitor.
_Avoid_: access log, request history

**Transport check**:
The web UI's *Transport* settings that list the last 100 JSON request bodies that broke on their way to Strata, each with the side it broke on: on arrival at the proxy (which refuses it itself), on the network to the PC service's relay, or refused by Strata as invalid JSON. *Save broken bodies* (`SAVE_BROKEN_BODIES`, off by default) keeps the last 10 such bodies, prompts included; turning it off deletes them.
_Avoid_: debug page, body check

**Request totals**:
Requests and their prompt, cached and output tokens per day, API key, model and outcome, kept forever in the history's database for the metrics endpoint; every finished row of the request log adds to them. They start with the release that brought them.
_Avoid_: request stats, usage table

**Expert tiers**:
Where the routed experts of a request's decode ran: from the GPU's expert cache in VRAM (`vram`), copied over PCIe (`pcie`), or computed by the CPU from RAM (`cpu`). The metrics endpoint counts each Strata request's output tokens per tier, per model, read from Strata's finished requests after each finished request; they start with the release that brought them.
_Avoid_: expert placement, offload rate

**Metrics endpoint**:
What the proxy answers on `/metrics` and `/metrics/prometheus` for Prometheus, with any API key: the PC's state, power, request totals, expert tiers, request energy, the PC's energy and wake packets, plus Strata's own lines while it is up and Strata's tool-call counters at the last value read. A scrape never wakes the PC and is no activity. Rules in `docs/metrics.md`.
_Avoid_: telemetry, stats, exporter

**Strata key**:
The key Strata asks of every request (`api_key` in the model configs). The PC service makes a new one before every start of Strata it makes, and the proxy fetches it from the PC service whenever its generation changes. Only the proxy and the PC service know it (in relay mode only the PC service); clients use their own API keys.
_Avoid_: Strata API key, STRATA_API_KEY (an older setting of the proxy), token (that is the shared secret of proxy and PC service)

**Strata output**:
What a Strata started by the PC service writes to its console; the PC service keeps the last 500 lines, the web UI shows them live on the *Output* page. Not an event.
_Avoid_: Strata log, log entry (except `strata-log` and `strata.log` in code and file names), Strata-Ausgabe

**Optimization prompt**:
The English text per installed model that the web UI's *Optimization prompt* button shows for pasting into an AI chat: the PC, Strata's version, the model with its preset and last tune, and its last 5 runs of each benchmark with their run settings, with the request for faster settings. An active preset is named with its settings, since it wins over the run config. The proxy builds it from the PC service's last report; it never holds a path, the MAC address, a key or the Git remote.
_Avoid_: tuning prompt, export, Optimierungsprompt

**Tune**:
A Strata job that runs Strata's own tuner on one model to find faster settings, in a quick (about 20 minutes) or thorough (up to two hours) run, for coding or chat. Strata is off while it runs and the proxy answers requests at once. The result is kept per model and shown; it does not change the settings the model runs with.
_Avoid_: optimize, auto-tune, Optimierung

**Preset**:
Strata's saved settings from a tune, for one model file and its choices (context among them). Strata starts the model with the active one; *Apply* makes a preset active, *Undo* brings back the one before, *Turn off* goes back to the standard settings and keeps the preset saved. Strata says whether the active one still fits: a re-check is offered after a new driver or engine, it is not applied after a new graphics card or model file. After a context switch the model has none until it is tuned again.
_Avoid_: profile, tuning (for the saved result), Voreinstellung

**Expert profile**:
The ranking that tells Strata which experts of a model sit in graphics memory. Every model whose run config names one has *Standard*, the one Strata ships, and may have learned expert profiles; one of them is active, and Strata starts the model with it. The web UI shows them in *Engine settings* under *Expert profiles*.
_Avoid_: profile (alone), expert cache, Expertenprofil

**Learned expert profile**:
An expert profile with a name of the user's, which the engine learned from the requests it answered. It lives on the PC (`expert-profiles` in the Strata Terminal's folder), starts from *Standard* and stays when Strata updates or setup runs again. *Use* makes it active, *Learn more* continues it, *Delete* removes it.
_Avoid_: custom profile, trained profile

**Learning**:
A learned expert profile is learning while the engine saves what it learned into it (`expert_profile_save`): every 5 minutes between requests and when Strata stops cleanly. At most one profile per model learns. The proxy counts the tokens Strata read and wrote meanwhile (cached prompt tokens not) and the minutes the PC service counts; learning ends at the first limit reached or by *Stop learning*, and the profile stays active. Benchmarks hold learning: Strata runs without saving while they run.
_Avoid_: training, recording

**Pictures**:
Picture reading for a model: setup's *Pictures* tick in the web UI's install and add-model form, on by default, which makes setup write a picture reader into the run config. An installed model shows *Pictures: on (CPU)*, *on (GPU)* or *off* and switches it with one setup run; a model without a picture reader reads no pictures.
_Avoid_: vision (except `--vision` and the `vision` section in configs and code), image support, multimodal

**Run settings**:
What a model ran with when one of its benchmarks ran: context, speed projection, Strata version, the active preset, engine environment, engine options and sampling, taken by the proxy from the PC service's report. The proxy keeps every speed benchmark run it sees with them, also after the PC service reports a newer one, and each code benchmark run it keeps; runs from before the proxy kept them say "settings not recorded".
_Avoid_: run config (that is the model's config file), snapshot

## Code benchmark

**Code benchmark**:
The model solving fixed programming tasks with opencode in the code-bench container on the NAS, scored by hidden tests (on the models page). The proxy keeps each model's last 20 runs, failed ones too, with their run settings. Not the benchmark, which measures speed.
_Avoid_: coding test, eval

**Extended code benchmark**:
The model solving heavier real-world tasks with opencode in the code-bench container, scored by hidden tests, on its own card next to the code benchmark (on the models page). Each extended task gets the same time limit, 45 minutes by default. The proxy keeps each model's last 20 runs of it in its own results, apart from the code benchmark's.
_Avoid_: extended benchmark, second benchmark, hard benchmark

**Repo task**:
A task that changes an existing repository, this repo or an open source
project: the agent works in a checkout from before the change, and the
counted tests are those that fail on the checkout with the hidden test files
laid over and pass with the reference change.
_Avoid_: Rust task (except as a title), real task, bug task

**New-repo task**:
A task that builds a project from a written spec: TASK.md names the build and start commands, and hidden tests check the result black-box through them, whatever structure the model chose.
_Avoid_: greenfield task, from-scratch task

**Registry relay**:
The plain HTTP mirror in the code-bench container that an extended task's pip, npm and cargo install from: it fetches PyPI's simple index and files, npm's metadata and tarballs and crates.io's sparse index and downloads over HTTPS and rewrites their file and tarball URLs to itself. A task may name packages it refuses; a request for one answers 403 with a body naming the package as not available in this benchmark. Only extended tasks may use it, so the code benchmark's tasks stay offline.
_Avoid_: package proxy, registry cache, mirror (alone)

**Judge**:
The OpenAI-compatible model set in the *Connection* settings (`CODE_BENCH_JUDGE_URL`, `CODE_BENCH_JUDGE_KEY`, `CODE_BENCH_JUDGE_MODEL`; the "OpenCode Go" preset fills its base URL) that grades each task's change on a fixed rubric. After a task ends, the proxy asks it once, at temperature 0, with the brief, the reference (one possible solution, for orientation) and the change; the judge's key never reaches the runner. None set, a network or HTTP error or an unreadable answer leaves the task without a score and the run goes on.
_Avoid_: grader, critic

**Quality score**:
The number from 0 to 10 next to a task's test score, never mixed into it: the judge's grade (the mean of its criteria, one decimal) minus half a point per warning the change adds, at most 3, and 1 point for a change over twice the reference's size or 2 over three times; never below 0. A run's quality is the mean over its graded tasks. Both code benchmark tables rank by tests, then quality, then time, and mark runs another judge graded as not comparable.
_Avoid_: grade (that is the judge's own number), score (alone)

**Run over all models**:
What *Benchmark all models* starts: each installed model in turn solves the tasks, the one active at the start first, so it needs no load; other keys' requests wait meanwhile, and the model active before comes back at the end.
_Avoid_: batch run, all-models run
