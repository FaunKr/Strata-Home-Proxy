# PC service and gaming switch

`strata-pc-agent.exe` runs invisibly in the background as soon as you
log in. It

- puts the PC into standby when the NAS asks for it and nothing
  against it: gaming mode on, someone used the mouse or keyboard in the
  last 10 min, or Strata is computing;
- switches gaming mode: **on** stops Strata and blocks sleep,
  **off** starts Strata again. If stopping failed, **off** leaves the
  old Strata alone and starts no second one. The state survives a restart;
- starts Strata when it is not running, and restarts it when it does not answer
  on `/health` for 60 s (e.g. after standby). After every start
  it waits 4 min for the model to load.

Two web UI buttons go past these rules; neither wakes the PC:

- **Force sleep** appears on the Overview under a refused sleep request
  (*Sleep now*) and in gaming mode. After a confirmation the PC sleeps anyway,
  even if someone just used the mouse or keyboard, Strata is processing a
  request or gaming mode is on (it stays on). A running Strata job is
  cancelled first; downloaded parts are kept. Only a PC service update
  refuses.
- **Force restart Strata** sits above the *Models* and *Connection* settings
  while the PC is awake and gaming mode is off, also when Strata is loading or
  not answering. After a confirmation the PC service cancels a running Strata job, kills Strata hard
  (a hand-started one too) and starts its own Strata again right away, without
  waiting for the watchdog. Without a start script or with
  `auto_start = false`, Strata stays stopped. If Strata cannot be stopped,
  the request names the stop error and no second Strata is started.

Both wait at most `cancel_wait_secs` (60 s) for the cancelled job to end and
then carry on anyway.

## Installing

1. In the NAS web UI, open the **PC** settings and
   press **Create install command**.
2. Paste the command into a PowerShell on the PC, e.g.:
   ```powershell
   irm http://192.168.1.10:8090/admin/agent/install.ps1?code=K7F2Q9AB | iex
   ```
   Windows asks once for administrator rights. The script downloads
   `strata-pc-agent.exe` from the NAS to `%LOCALAPPDATA%\StrataHome`, registers the PC
   with the NAS, makes it start at login, opens port 8091 and Strata's port
   (the one in the proxy's Strata address, 8080 without one; firewall rule
   *Strata from the NAS*) only for the NAS and creates the desktop shortcut **Gaming an-aus**. The NAS fills in the token
   and `PC_AGENT_URL` itself; the service makes the Strata key at every start of Strata.
3. The **Models** settings are where you set up Strata and its start script and
   programs. Until then the service runs, but does not start Strata itself.

The code in the command is valid for 15 minutes and for one PC; a new command makes
the old one invalid. On a PC where the service is already running, a
new command replaces the .exe and registers the PC again (new token, e.g. after
token or address were reset on the NAS); the rest of the configuration
stays.

**Updating:** The **PC** settings show the PC service version and
**Update available** as soon as the NAS image contains a higher version
(after a new image that bumped it). A new image with the same version is no
update, nor is an older one; a build suffix that older services report
(`0.2.0+5e8b9f1`) does not count and is not shown. A change without a version
bump reaches the PC with the next bump or a new install command. The proxy
keeps the last reported version in `DATA_DIR`, so both show after a restart
too, while the PC sleeps. On an awake PC the button reads
**Update to …**; on a sleeping one **Wake PC and update to …**: it wakes the
PC until the service answers, then updates. If the service already runs the
NAS's version or a higher one after the wake, nothing is updated. The PC sleeps again after
the idle timeout.
The service downloads the .exe from the NAS, stops Strata (a hand-started one
too), puts the new .exe in the same place (task and shortcut stay valid),
starts it and exits. The new service starts Strata again right away if it was
running before. The update goes through even when the page that pressed the
button closes. Should the old service still hold the port 5 s after the new one
started, the new one ends it; a new service that cannot start writes why to its
log instead of a message box. As long as Strata is handling a request or a
Strata job is running, it refuses; so it does when Strata still answers 10 s
after the stop.
If the update fails, the old service keeps running, starts the Strata it
stopped again, and the **PC** settings name the reason. A service set up before the update button existed needs
the command from above once.

**Update before next sleep:** Next to the update button, **Update before next
sleep** arms a Planned PC service update instead of updating at once; it does
not wake the PC. The next time the proxy would send its sleep request after
the idle timeout, it asks the PC service to update to the version the NAS
carries then, and sends that sleep request as soon as the new version answers,
without waiting out another idle timeout. A Planned restart armed as well
takes the sleep request's place. The card shows **Update planned before next
sleep** with **Cancel**, the Overview says *PC service update planned*, and the
plan survives a restart of the proxy. Pressing the update button ends it
(*updated by hand*). It ends on its own once the PC service runs the NAS's
version or a newer one. A refused update stays armed with the reason and the
PC sleeps anyway; a failed one ends the plan with today's failure reason and
the PC sleeps.

**What's new:** While an update is available, the PC service card lists what
it brings, from the service's changelog (`crates/pc-agent/CHANGELOG.md`, built
into the proxy): the versions above the installed one up to the one on the
NAS, newest first, two open and older ones behind *Show older changes*. A
service that reports 0.1.0 or no version gets every version. The UI check swaps in
another changelog with `PC_AGENT_CHANGELOG`.

The version follows semver. A PR that changes what the service does
for the user adds a `## x.y.z` section with short `- ` lines written for the
user and sets the same version in `crates/pc-agent/Cargo.toml`; refactors and
test-only changes add none. The major number goes up when the user has to act
on the PC (run the install command again, change the config, anything the
update button can't do): the card marks a version whose major number is above
that of the version before it in the changelog *Needs a step on the PC*, and
its lines say what to do. The minor number goes up for features, the patch
number for fixes. Before 1.0.0 the minor number marked a step and the patch
number covered features and fixes; the first version, 0.2.0, and 1.0.0, which
moved to the product's version, need none. A program on the NAS whose version
is no `x.y.z` counts as no program.
A unit test fails when the newest section and the crate version differ, the
versions do not descend, or a section is empty.

**Removing:** After *Create install command*, the *PC* settings also show the command for this
(`irm http://<NAS>:<Port>/admin/agent/install.ps1?uninstall | iex`). It removes
the task, both firewall rules, shortcut and folder. Afterwards, on the NAS, reset
`PC_AGENT_URL` and `PC_AGENT_TOKEN` in the *PC* settings with *Reset*.

The service writes to `%LOCALAPPDATA%\StrataHome\strata-pc-agent.log`.

## Strata output

The service starts Strata without a console window and reads its output
itself. The lines of the running Strata are in
`%LOCALAPPDATA%\StrataHome\strata.log` (new on every start), the web UI shows the last
500 live on the *Output* page (`/admin/output`). Python programs get `PYTHONUNBUFFERED=1`, so that the
output comes right away and not in bursts. A Strata that you start yourself by
double-click runs in its own window; the service does not see its
output. The same applies if the start script in turn starts Strata with `start` in
its own window. The Strata key appears in the output
as `***`.

Strata writes its output into the service. If the service is stopped or
restarted while Strata is running, Strata's output goes nowhere; if
Strata crashes because of it, the restarted service starts it again.

## A script's output for a test fixture

A fixture of real output from a Python script the service runs with the
Terminal's Python (the `-c` scripts in `crates/pc-agent/src`, such as the
options and catalog scripts) comes from a run that matches the service's own:

- Working folder: the Terminal root. The service passes the script with `-c`,
  which puts that folder first on `sys.path`. A script run as a file finds
  `strata_control` only with `$env:PYTHONPATH` set to the Terminal root.
- Environment: `STRATA_INSTALL_DIR` (the Terminal's `install` folder) and
  `PYTHONNOUSERSITE=1`, as `Terminal::install_env` sets them.
- Output: Windows PowerShell 5.1's `>` writes UTF-16. Pipe to
  `Out-File -Encoding utf8` (it adds a byte order mark; strip it when writing
  the fixture).

The script's argument list is the one the `CommandSpec` of that script names.

## Managed values

If the service sets up Strata itself (*Models* settings of the web UI),
it stores what starts Strata and what belongs to it in
`strata-managed.json` next to the TOML. For the Strata Terminal that is
`strata.cmd` with `serve --profile <run config> --host 0.0.0.0 --port 8080`
(`--host 127.0.0.1` in relay mode, switched under the *Connection* settings or
`relay = true` in the TOML; the web UI's switch, kept here as `relay`, takes
precedence. The service sets the host at every start, so the mode counts
from the next start; the switch restarts Strata once it is idle) and
the folder `strata_home` (default `%LOCALAPPDATA%\Strata`); for a Strata folder
from source, its start script and the folder `strata_dir`. These values take precedence over `strata_start`,
`strata_args` and `strata_processes` from the TOML; the TOML
itself stays unchanged. Without this file the TOML applies as before. Anyone who
wants to set up by hand again deletes the file and restarts the service.

## Model downloads

Before setup runs for a model (adding one, *Pictures*, a repair after an
update), the service downloads the model's files itself; setup then finds
them complete, checks each against the SHA-256 it pins and does not
download it again. The service asks the installed `setup.py` which files a
model has (`FILES_SCRIPT` in `model_download.rs`), so it keeps no table of
its own; families setup lists differently (NVFP4, Ling, Hy4, Inkling) keep
setup's own download, and a Strata too old to answer leaves the download to
setup with one line in the job's output. The script gets the family, the
size as setup spells it, the models folder, the job's context, `yes` or
`no` for pictures and the run-config folder.

Qwen4-35B-A3B's files come the same way, worked out with Strata's own rules
(`qwen4_family`, and the PLE table and MTP from `qwen4_fit_row` of
`tools/strata_mcp.py`, the row Strata's model panel shows): a `.strata`
build's model file, its PLE table and the picture reader, MTP and Loop
files setup would download; a GGUF build's shard 1, shard 2 and picture
reader. Each file lists its sources in setup's order (`STRATA_QWEN4_SOURCE`,
then Strata's shipped list; the first address of each, as setup tries
them); one that fails gives a line and the next is tried. A file no source delivers, and one the script
cannot work out (named with why), is left to setup with one line instead
of failing the job.

- Before the service downloads a file, it deletes setup's own leftover of
  it (`<file>.part` and `<file>.part.chunks`): setup takes a whole file
  only when no `.part` lies beside it. A file with such a leftover beside
  it is not complete.

- A file on `huggingface.co` comes through `huggingface_hub` with `hf_xet`
  (Hugging Face's Xet storage), which the service installs into Strata's
  Python when it is missing (`HF_REQUIREMENTS`); its staging folder is
  `.model-download` in the model's folder.
- Any other host, and a file whose Xet download fails (with one line saying
  why), comes over the download connections in pieces of 32 MiB, into
  `<file>.download` with its piece list `<file>.download.pieces`, never
  setup's `.part`. A connection without a byte for 20 s, or under 1 MB/s
  over 20 s, is dropped and the rest of its piece goes to a new one.
- A file whose ETag changes while it downloads (the host has a new
  version) starts over once; a second change fails the job. Retry
  continues only a piece list with the host's current ETag.
- Each "Model download:" line and the file list's answer also go to
  `strata-pc-agent.log`. The file list may take 3 minutes (Strata detects
  the hardware for a Qwen4 list).
- The packages are checked (and installed) once per job, before its first
  Xet download.
- No new byte for 5 minutes fails the job; Retry continues from the piece
  list. A file with the wrong SHA-256 is downloaded once more, then the
  job fails.
- The download connections (default 16) come from the web UI (*Connection*
  settings, section *Downloads*) with `POST /downloads` and stay in
  `strata-managed.json`.

## Updating Strata

On the Strata Terminal, **Update Strata** (in the *Connection* settings) stops
Strata, runs `strata update` (the engine and newer Terminal files, each only
after a test start) and starts Strata again; if a part fails, the old one
stays and the job names Strata's reason. Once a day a visit of the page asks
`strata update --check`, and when something is newer the service asks GitHub
with Windows' own `curl.exe` what the commits since the installed build bring.
**Run benchmark** runs Strata's standard benchmark (`strata bench run`); its
last report stays in `strata-bench` next to the TOML. Results from the old
Strata folder's `BENCH.bat` are marked as not comparable.

## Switching to the Strata Terminal

A PC that still runs Strata from an old Strata folder from source keeps
running it after a service update. The *Connection* settings then offer
**Switch to Strata Terminal** (with a question first; a sleeping PC wakes
first). The job installs the Strata Terminal with Strata's `install.ps1` and
the engine for the PC with `strata update`, then runs the Terminal's setup
in its install mode for the active model with its context and speed
projection and the same Strata data folder: model files that are already
there are not downloaded again. The model's Chat settings come along, the
service sets loop recovery and sampling in the new run config as in every
other. Once Strata has no request at work, the service stops the old Strata
and starts `strata serve` with the new run config.

Until the old Strata stops, the old Strata folder stays the service's Strata
(`strata-switch.json` next to the TOML holds the start from before); a
service that ends meanwhile undoes the switch at its next start. Until the
Terminal's Strata answers on `/health`, any failure (no engine for the card,
a failed setup, Strata not answering within `context_start_secs`), *Cancel*
and gaming mode (which cancels the job) take the Terminal's run config away
and bring the old start back: the old Strata folder serves again, and the
job names the reason.

After the first answer of the Terminal's Strata (the service keeps
`strata-terminal-served` next to the TOML), **Remove old Strata folder**
deletes `strata_dir`, after a question. The Strata data folder, the Terminal's
folders and the service's own folder stay, also where they lie inside
`strata_dir`.

## Notes

- The service runs in the user account, not as a Windows service: only this way does it see
  mouse and keyboard and can start Strata in your session.
  After a restart, someone therefore has to log in (or Windows
  automatic login is set up).
- With the RX 6800 XT the first request after standby hangs if Strata
  stays loaded; after a restart of Strata it works. That is why
  `fresh_strata_after_standby = true` is in the template: Strata is stopped before
  standby and restarted afterwards. If the stop fails, Strata stays running
  and is not started again after waking. Wake-up then takes 1–3 min.
- A Strata that you started yourself is left alone as long as it answers.
