// Run through scripts/ui-check.sh. Prints one line per area and viewport and
// exits with 1 when any area has a finding. All checks of one viewport share
// a browser context: a check that changes what the browser stores (a choice
// in local storage) sets it back before it ends.
const fs = require('fs');
const { chromium } = require('playwright');

const base = process.env.BASE;
const areas = ['/admin', '/admin/pc', '/admin/pc/history', '/admin/strata', '/admin/benchmarks', '/admin/strata/output',
  '/admin/strata/version', '/admin/strata/connection', '/admin/strata/requests', '/admin/strata/transport', '/admin/access',
  '/admin/system'];
// Texts an area must show, as innerText gives them: with CSS text-transform
// applied, so e.g. an h3 reads in capitals. The overview's Power row comes from
// scripts/fake-shelly.js, its Hardware card from scripts/fake-pc.js.
// Each text must show at both widths: a column with the class `wide` is
// hidden on a phone, so a text only it shows belongs in a check of its own.
const expected = {
  '/admin': ['87 W', 'Awake', '11.8 / 16.0 GB', '0 rpm', '64 W', 'Last 7 days', 'kWh', 'PC service and updates'],
  // The catalog from scripts/fake-pc.js: Gyro's memory is RAM + VRAM. The
  // speed benchmarks from scripts/ui-check-speed-benchmarks.json and the code
  // benchmarks from scripts/ui-check-code-bench.json and
  // scripts/ui-check-extended-code-bench.json show on the benchmarks page
  // (#519, then the code cards join them); the models page keeps the run
  // action and the link to it.
  '/admin/strata': ['The engine on your PC that runs the models.', 'needs 62 GB RAM (recommended)', 'needs 28 GB RAM + VRAM', 'needs 35 GB RAM + VRAM (not enough RAM + VRAM)', 'DeepSeek-V4.1-Flash UD-Q8_K_XL · 508.4 GB download · needs 306 GB RAM + VRAM (experimental) (does not fit)', '3.5-bit i-quant, the best quality (matches the full model), the slowest. On this PC: fits.', 'Benchmarks page'],
  // The benchmarks page: the speed table, its comparison, the run action, and
  // the two code benchmark cards with their runs.
  '/admin/benchmarks': ['Each model\'s latest benchmark result', 'Fastest', '52.3 tok/s', 'Not installed', 'BENCH.bat, not comparable', 'Compare models', 'Run benchmark', 'No result', '24/33', 'Time limit', 'Last run failed', 'Run code benchmark', 'Extended code benchmark', 'Run extended benchmark', '7/10', 'Benchmark all models', 'No result: model did not load'],
  // The program and changelog from scripts/ui-check.sh.
  '/admin/pc': ['The PC service, and how the proxy wakes your PC and lets it sleep.', 'Needs a step on the PC', 'Show older changes', 'Reports the PC\'s fan speed', 'Update to 0.3.1'],
  '/admin/pc/history': ['Awake and asleep', 'Last 7 days', 'Last 12 months', 'From', 'Energy', 'Saved', "today's price"],
  // The requests sendRequests made through the proxy.
  '/admin/strata/requests': ['Request log', 'Chat app', 'prompt → tool call', 'Gen. tok/s', '40.0', 'embedding', 'Strata error 404',
    'Speeds by model', 'All keys', 'Qwen3-30B-A3B', '1600.0', 'Generation tok/s over time', 'Generation tok/s by prompt tokens'],
  // The cut body sendRequests sent, which the proxy refused.
  '/admin/strata/transport': ['Save broken bodies', 'prompts included', 'Broken request bodies', 'Arrival', 'byte 25 of 25', 'Chat app'],
  '/admin/strata/connection': ['Relay through the PC service', 'Off: the proxy reaches Strata directly over the network.', 'Hide model name', 'Public model name', 'Download connections', 'Code benchmark judge', 'OpenCode Go'],
  '/admin/strata/version': ['Update available', 'Summary by Strata (Qwen3-30B-A3B)', 'Run setup again', 'Show 3 changes', 'Compare on GitHub', 'Remove old Strata folder'],
};
// Texts an area must not show: the code benchmark cards live on the
// benchmarks page now; the models page keeps the run action and the link to
// the benchmarks page, nothing of the cards.
const forbidden = {
  '/admin/strata': ['Run code benchmark', 'Extended code benchmark', 'Run extended benchmark', 'Benchmark all models', 'Time limit', 'Last run failed', '24/33', '7/10', 'No result: model did not load'],
};
// After the areas, scripts/fake-pc.js moves upstream on and holds or refuses
// the summary, so the Version tab shows the other two summary states.
const summaryStates = [
  ['writing', 'hold', ['Strata is writing a summary', 'Show 3 changes']],
  ['unavailable', 'fail', ['Summary not available: Strata answers 500', 'Generate summary now', 'Show 3 changes']],
];
const views = [
  ['desk', { width: 1280, height: 900 }, 'light', false, 1],
  ['phone', { width: 390, height: 844 }, 'dark', false, 1],
  // The layout matrix of the very wide monitors and of the 200 % zoom case
  // (Faun: "it should work on 4K monitors"): every area, the page column and
  // the settings drawer at each width, light and dark, with screenshots. The
  // passes below drive the product, and a width or a zoom cannot change what
  // they test, so these views stop after movedPages. zoom200 is a 4K panel at
  // 200 % scaling: a 1920 CSS-px viewport rendered at twice the density.
  ['wide2560', { width: 2560, height: 1440 }, 'light', true, 1],
  ['wide2560-dark', { width: 2560, height: 1440 }, 'dark', true, 1],
  ['wide3840', { width: 3840, height: 2160 }, 'dark', true, 1],
  ['wide3840-light', { width: 3840, height: 2160 }, 'light', true, 1],
  ['zoom200', { width: 1920, height: 1080 }, 'light', true, 2],
];
// The same markers as crates/nas-proxy/tests/ui_language.rs.
const german = /[äöüßÄÖÜ]|\b(nicht|und|oder|der|das|ist|wird|bitte|keine?|Abgelehnt|Einstellung|Fehler|Passwort)\b/; // language-check: allow
const password = 'a password of my own';

// A fresh DATA_DIR starts with "admin" and asks for a new password first.
async function login(page) {
  await page.goto(base + '/admin');
  await page.fill('#password', 'admin');
  await page.click('button[type=submit]');
  await page.waitForSelector('#repeat');
  await page.fill('#current', 'admin');
  await page.fill('#new', password);
  await page.fill('#repeat', password);
  // The form sits on /admin itself, so the URL says nothing; the new session
  // cookie comes with the answer to the password change.
  await Promise.all([
    page.waitForResponse(r => r.url().endsWith('/api/change-password') && r.ok()),
    page.click('button[type=submit]'),
  ]);
  await page.waitForSelector('#repeat', { state: 'detached' });
}

// Goes to a page and waits until it is hydrated. The server-rendered HTML
// holds the buttons and forms, but their state (a checked input, the overview)
// only arrives once hydration runs, and a click before that is a DOM no-op the
// check then waits out. Every authenticated admin page renders the Frame,
// which opens the overview stream while it loads, so that request is the
// page's hydration signal. The login pages have no Frame yet, so login() and
// the phone login keep their plain goto.
async function nav(page, url, reload = false) {
  const hydrated = page
    .waitForRequest(r => r.url().includes('/admin/api/overview-stream'), { timeout: 30000 })
    .then(() => true, () => false);
  if (reload) await page.reload({ waitUntil: 'domcontentloaded' });
  else await page.goto(url, { waitUntil: 'domcontentloaded' });
  if (!(await hydrated)) throw new Error(`${url} did not hydrate: no overview stream request within 30 s`);
  await page.waitForTimeout(300);
}

// A new build of the version the PC runs is no update; the fake PC still
// reports a build suffix, as older services do, and the card hides it. The
// card hides the older versions behind the toggle otherwise.
async function sameVersion(page, errors, name) {
  await nav(page, base + '/admin/pc');
  await page.waitForTimeout(1500);
  const hidden = !(await page.getByText('Fixes gaming mode staying on').isVisible());
  const program = fs.readFileSync(process.env.PROGRAM);
  fs.writeFileSync(process.env.PROGRAM, 'MZ strata-pc-agent-version:0.1.0\n');
  try {
    const findings = await check(page, errors, name, '/admin/pc (same version)', ['Up to date'], '_admin_pc-same-version');
    if (!hidden) console.log(`FAIL ${name} /admin/pc: 0.2.1 shows outside "Show older changes"`);
    const suffix = (await page.locator('main').innerText()).includes('+ui-check');
    if (suffix) console.log(`FAIL ${name} /admin/pc: shows the build suffix of the installed version`);
    return findings + (hidden ? 0 : 1) + (suffix ? 1 : 0);
  } finally {
    fs.writeFileSync(process.env.PROGRAM, program);
  }
}

// Creates an API key under Access and sends two streamed chat requests with
// it through the proxy, which scripts/fake-pc.js answers with a tool call,
// so the request log has rows. Returns the number of findings.
async function sendRequests(page, errors) {
  const wait = { timeout: 15000 };
  errors.length = 0;
  let issue = null;
  try {
    await nav(page, base + '/admin/access');
    await page.waitForTimeout(1500);
    await page.fill('#key-name', 'Chat app');
    await page.getByRole('button', { name: 'Create key' }).click(wait);
    const key = await page.locator('#new-key').inputValue(wait);
    // Strata has no embeddings: a row with Strata's error, below the others.
    const embedding = await fetch(base + '/v1/embeddings', {
      method: 'POST',
      headers: { authorization: `Bearer ${key}`, 'content-type': 'application/json' },
      body: JSON.stringify({ model: 'any', input: 'hi' }),
    });
    if (embedding.status !== 404) throw new Error(`the embeddings request got ${embedding.status}`);
    // A body cut after a field name: the proxy refuses it, the Transport check shows it.
    const cut = await fetch(base + '/v1/chat/completions', {
      method: 'POST',
      headers: { authorization: `Bearer ${key}`, 'content-type': 'application/json' },
      body: '{"model": "x", "messages"',
    });
    if (cut.status !== 400) throw new Error(`the cut body got ${cut.status}`);
    for (let i = 0; i < 2; i++) {
      const resp = await fetch(base + '/v1/chat/completions', {
        method: 'POST',
        headers: { authorization: `Bearer ${key}`, 'content-type': 'application/json' },
        body: JSON.stringify({ model: 'any', stream: true, messages: [{ role: 'user', content: 'hi' }] }),
      });
      if (!(await resp.text()).includes('call_1')) throw new Error(`request ${i + 1} got no tool call`);
    }
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n')[0];
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} desk requests for the request log${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

// On a phone a request's row shows the rest on tap. Returns the number of
// findings.
async function requestDetails(page, errors, name) {
  const wait = { timeout: 15000 };
  errors.length = 0;
  let issue = null;
  try {
    await nav(page, base + '/admin/strata/requests');
    await page.waitForTimeout(1500);
    const first = page.locator('tbody.request').first();
    const prefill = first.locator('tr.request-more').getByText('1600.0 tok/s');
    if (await prefill.isVisible()) throw new Error('the prefill speed shows before the tap');
    await first.locator('tr').first().click(wait);
    await prefill.waitFor(wait);
    // The thinking estimate, a column only a wide screen shows.
    await first.locator('tr.request-more').getByText('≈ 32').waitFor(wait);
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_requests-open.jpg`, type: 'jpeg', quality: 60, fullPage: true });
    }
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n')[0];
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} ${name} request details on tap${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

// The speed charts have a dot per chat request, for all keys and for the
// key that sent them. Returns the number of findings.
async function requestCharts(page, errors, name) {
  const wait = { timeout: 15000 };
  errors.length = 0;
  let issue = null;
  try {
    await nav(page, base + '/admin/strata/requests');
    await page.waitForTimeout(1500);
    const dots = page.locator('.chart circle');
    const count = async () => {
      const n = await dots.count();
      if (n !== 4) throw new Error(`the charts have ${n} dots, not 2 each`);
    };
    await count();
    const title = await dots.first().locator('title').textContent();
    if (!title.startsWith('Qwen3-30B-A3B: 40.0 tok/s')) throw new Error(`a dot says "${title}"`);
    await page.selectOption('#request-key', 'Chat app', wait);
    await count();
    await page.locator('.averages').getByText('2', { exact: true }).waitFor(wait);
    await page.selectOption('#request-key', '', wait);
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n')[0];
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} ${name} request charts and key filter${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

// Console errors of the current area, listed when the area fails.
const consoleErrors = [];

// Visits one area and prints its line; returns the number of findings.
async function check(page, errors, name, area, texts, shot) {
  errors.length = 0;
  consoleErrors.length = 0;
  await nav(page, base + area.split(' ')[0]);
  // The overview stream stays open, so the network is never idle; this
  // gives hydration and the first stream update time.
  await page.waitForTimeout(1500);
  const r = await page.evaluate(() => ({
    overflow: document.documentElement.scrollWidth - window.innerWidth,
    unlabeled: [...document.querySelectorAll('input:not([type=hidden]), select, textarea')]
      .filter(e => !e.labels?.length && !e.getAttribute('aria-label') && !e.getAttribute('aria-labelledby'))
      .map(e => e.id || e.name || e.type),
    small: [...document.querySelectorAll('main button, main a, nav a')]
      .filter(e => { const b = e.getBoundingClientRect(); return b.width > 0 && b.height < 24; })
      .map(e => e.textContent.trim().slice(0, 20)),
    // A wide screen shows the request tables whole; inside their scroll box
    // a cut-off column doesn't make the page scroll.
    cut: window.innerWidth >= 1200 ? [...document.querySelectorAll('.request-table, .averages')]
      .filter(e => e.scrollWidth > e.clientWidth).map(e => `${e.className} by ${e.scrollWidth - e.clientWidth}px`) : [],
    signedOut: !!document.querySelector('#password'),
    text: document.body.innerText,
  }));
  const de = r.text.split('\n').filter(l => german.test(l));
  const issues = [];
  for (const text of texts) {
    if (!r.text.includes(text)) issues.push(`missing "${text}"`);
  }
  for (const text of forbidden[area] ?? []) {
    if (r.text.includes(text)) issues.push(`does not belong here: "${text}"`);
  }
  if (r.signedOut) issues.push('shows the sign-in form, so nothing behind it was checked');
  if (r.overflow > 0) issues.push(`scrolls sideways by ${r.overflow}px`);
  if (r.cut.length) issues.push(`table scrolls sideways: ${r.cut.join(', ')}`);
  if (r.unlabeled.length) issues.push(`no label: ${r.unlabeled.join(', ')}`);
  if (r.small.length) issues.push(`under 24px: ${r.small.join(', ')}`);
  if (de.length) issues.push(`German: ${de.slice(0, 3).join(' / ')}`);
  if (errors.length) issues.push(`JS error: ${errors[0]}`);
  // A wasm panic shows as "unreachable"; its message went to the console.
  if (issues.length) issues.push(...consoleErrors);
  console.log(`${issues.length ? 'FAIL' : 'ok  '} ${name} ${area}${issues.length ? '\n     ' + issues.join('\n     ') : ''}`);
  if (process.env.SHOTS === '1') {
    await page.screenshot({ path: `${process.env.OUT}/${name}${shot}.jpg`, type: 'jpeg', quality: 60, fullPage: true });
  }
  return issues.length;
}

// Drives Force sleep and Force restart Strata against the states
// scripts/fake-pc.js can take; one line per step, like the areas. Returns the
// number of findings.
async function forced(page, errors) {
  const fakePc = state => fetch(`${process.env.FAKE_PC}/fake/pc?state=${state}`, { method: 'POST' });
  // The overview stream polls the PC every 5 s.
  const wait = { timeout: 15000 };
  const restart = page.getByRole('button', { name: 'Force restart Strata' });
  const force = page.getByRole('button', { name: 'Force sleep' });
  const dialog = page.locator('dialog.confirm');
  let findings = 0;
  // What a failed step names besides its timeout: console errors and the
  // server functions it called.
  const logged = [];
  page.on('console', m => { if (m.type() === 'error') logged.push(`console: ${m.text().slice(0, 300)}`); });
  page.on('response', r => { if (r.url().includes('/admin/api/')) logged.push(`${r.status()} ${new URL(r.url()).pathname}`); });
  const step = async (name, shot, run) => {
    errors.length = 0;
    logged.length = 0;
    let issue = null;
    try {
      await run();
    } catch (e) {
      // The first line says what timed out, the last line of the call log
      // on what, the status lines what the page showed instead.
      const lines = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n');
      const shown = await page.locator('[role=status], [role=alert], dialog[open]').allInnerTexts().catch(() => []);
      issue = [lines[0], lines.length > 1 ? lines.at(-1).trim() : null, shown.length ? `page shows: ${shown.join(' / ')}` : null,
        ...errors.map(e => `JS error: ${e}`), ...logged]
        .filter(Boolean).join('\n     ');
    }
    if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
    console.log(`${issue ? 'FAIL' : 'ok  '} desk ${name}${issue ? '\n     ' + issue : ''}`);
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/desk_forced-${shot}.jpg`, type: 'jpeg', quality: 60, fullPage: true });
    }
    if (issue) findings++;
  };
  const sees = async text => page.getByText(text).first().waitFor(wait);

  await step('Force restart Strata: confirm and result', 'restart', async () => {
    await nav(page, base + '/admin/strata');
    await restart.click(wait);
    await dialog.getByText('killed hard').waitFor(wait);
    await dialog.getByRole('button', { name: 'Restart Strata' }).click();
    await sees('stays stopped: nothing to start');
  });
  await step('saved conversations: disk use, models without, and the question before a restart', 'saved-conversations', async () => {
    await nav(page, base + '/admin/strata');
    const section = page.locator('section[aria-label="Saved conversations"]');
    await section.getByText('Saved conversations: 3.2 GB').waitFor(wait);
    await section.getByText('Not for: coder-IQ1_M, swift-IQ2_XS').waitFor(wait);
    await section.getByLabel('Delete conversations not used for').waitFor(wait);
    await section.getByLabel('Keep conversations across restarts').click(wait);
    const question = section.getByRole('group', { name: 'Confirm the switch' });
    await question.getByText('the saved conversations are deleted').waitFor(wait);
    if (await section.getByLabel('Keep conversations across restarts').isChecked() !== true) {
      throw new Error('the switch moved before the question was answered');
    }
    if (process.env.SHOTS === '1') {
      await question.scrollIntoViewIfNeeded();
      await page.screenshot({ path: `${process.env.OUT}/desk_saved-conversations-question.jpg`, type: 'jpeg', quality: 60 });
    }
    await question.getByRole('button', { name: 'Cancel' }).click();
    await question.waitFor({ state: 'detached', ...wait });
    if (process.env.SHOTS === '1') {
      await section.scrollIntoViewIfNeeded();
      await page.screenshot({ path: `${process.env.OUT}/desk_saved-conversations.jpg`, type: 'jpeg', quality: 60 });
    }
  });
  await step('Force restart Strata while Strata loads', 'loading', async () => {
    await fakePc('loading');
    await page.locator('.strata-state .badge', { hasText: 'Loading' }).waitFor(wait);
    await restart.waitFor(wait);
  });
  await step('a Strata the NAS cannot reach shows as not reachable', 'unreachable', async () => {
    await fakePc('unreachable');
    await page.locator('.strata-state .badge', { hasText: 'Not reachable' }).waitFor(wait);
    await sees("Check the PC's firewall");
  });
  await step('Force restart Strata while Strata hangs', 'hung', async () => {
    await fakePc('hung');
    await page.locator('.strata-state .badge', { hasText: 'Offline' }).waitFor(wait);
    await restart.waitFor(wait);
  });
  await step('no Force restart Strata while gaming', 'gaming-strata', async () => {
    await fakePc('gaming');
    await page.locator('.strata-state .badge', { hasText: 'Paused' }).waitFor(wait);
    if (await restart.count()) throw new Error('Force restart Strata shows in gaming mode');
  });
  await step('a failed job keeps its card with the error until closed', 'failed-job', async () => {
    // The gaming step above left the PC in gaming mode; the failed job's
    // card only shows on an awake PC.
    await fakePc('awake');
    await fetch(`${process.env.FAKE_PC}/fake/last-job?state=failed`, { method: 'POST' });
    await nav(page, base + '/admin/strata');
    await sees("DeepSeek's engine is not available for this computer yet. Nothing has been downloaded.");
    await page.waitForTimeout(1500);
    // Scoped to the card: the drawer's close button, titled "Close settings",
    // matches the name "Close" too while the drawer is open.
    await page.locator('section.failed-job').getByRole('button', { name: 'Close' }).click(wait);
    await page.locator('section.failed-job').waitFor({ state: 'detached', ...wait });
    await fetch(`${process.env.FAKE_PC}/fake/last-job?state=done`, { method: 'POST' });
  });
  await step('a PC without Strata sets up Strata alone, then offers the first model', 'first-install', async () => {
    const strataState = state => fetch(`${process.env.FAKE_PC}/fake/strata?state=${state}`, { method: 'POST' });
    await strataState('none');
    await nav(page, base + '/admin/strata');
    await sees('Then you choose the first model');
    if (await page.locator('select[id="Install-size"]').count()) throw new Error('the setup asks for a model');
    await strataState('first');
    await nav(page, base + '/admin/strata');
    await sees('Choose the first model');
    await page.locator('select[id="AddModel-size"]').waitFor(wait);
    await strataState('installed');
  });
  await step('the model form offers picture reading, ticked by default', 'pictures', async () => {
    await nav(page, base + '/admin/strata');
    const tick = page.locator('input[id$="-pictures"]').first();
    await tick.waitFor(wait);
    await sees('Lets the model read pictures');
    if (!(await tick.isChecked())) throw new Error('the Pictures tick is off by default');
  });
  await step("a size that reads no pictures offers no tick and shows Strata's words", 'pictures-size', async () => {
    await nav(page, base + '/admin/strata');
    await page.waitForTimeout(1500);
    await page.locator('#AddModel-size').selectOption('deepseek-v4.1-flash-UD-Q8_K_XL');
    await sees('On this PC: does not fit');
    await page.locator('#AddModel-pictures').waitFor({ state: 'detached', ...wait });
  });
  await step("the models list shows each model's picture state", 'pictures-state', async () => {
    await nav(page, base + '/admin/strata');
    await sees('Pictures: on (GPU)');
    await sees('Pictures: on (CPU)');
    await sees('Pictures: off');
  });
  await step('the picture reading switch asks, then the model shows its new state', 'pictures-switch', async () => {
    // Switching picture reading starts a Strata job, and in gaming mode no
    // job starts.
    await fakePc('awake');
    await nav(page, base + '/admin/strata');
    // The first row: another one's text can name IQ3_XXS too.
    const row = page.locator('li.model', { hasText: 'IQ3_XXS' }).first();
    const switchOff = row.getByRole('button', { name: 'Switch picture reading off' });
    await switchOff.waitFor(wait);
    await switchOff.click();
    await dialog.getByText('Switch picture reading off for IQ3_XXS?').waitFor(wait);
    await dialog.getByText('The picture file stays on disk').waitFor(wait);
    await dialog.getByRole('button', { name: 'Switch off' }).click();
    // The fake PC finishes the job in 1.5 s; wait for it rather than guess.
    // An earlier step's job stays done until this one reaches the fake PC, so
    // only the switch's own job counts.
    for (let i = 0; i < 30; i++) {
      const job = await (await fetch(`${process.env.FAKE_PC}/strata/job`)).json();
      if (job?.kind === 'set_pictures' && job.state === 'done') break;
      await page.waitForTimeout(500);
    }
    await nav(page, base + '/admin/strata');
    await row.getByText('Pictures: off').waitFor(wait);
    await row.getByRole('button', { name: 'Switch picture reading on' }).waitFor(wait);
  });
  await step('the delete question names what Delete frees', 'delete-frees', async () => {
    await fakePc('awake');
    await nav(page, base + '/admin/strata');
    const row = page.locator('li.model', { hasText: 'swift-IQ2_XS' }).first();
    await row.getByRole('button', { name: 'Delete' }).click(wait);
    await dialog.getByText('This frees 20.0 GB on the PC').waitFor(wait);
    await dialog.getByRole('button', { name: 'Cancel' }).click();
  });
  await step("a model's own contexts are offered past 256K", 'own-contexts', async () => {
    await nav(page, base + '/admin/strata');
    const picker = page.locator('#swift-IQ2_XS-new-context');
    await picker.locator('option', { hasText: '512K tokens' }).waitFor({ state: 'attached', ...wait });
  });
  await step('Restart at next sleep: planned, then cancelled', 'planned-restart', async () => {
    await fakePc('awake');
    await nav(page, base + '/admin');
    await page.getByRole('button', { name: 'Restart at next sleep' }).click(wait);
    await sees('Restart planned');
    await page.locator('.restart').getByRole('button', { name: 'Cancel' }).click();
    await page.getByRole('button', { name: 'Restart at next sleep' }).waitFor(wait);
    await fakePc('gaming');
  });
  await step('Force sleep in the gaming state', 'gaming-overview', async () => {
    await nav(page, base + '/admin');
    await force.click(wait);
    await dialog.getByText('Gaming mode is on. The PC sleeps anyway').waitFor(wait);
    await dialog.getByRole('button', { name: 'Cancel' }).click();
  });
  await step('Force sleep under a refused Sleep now', 'refused', async () => {
    await fakePc('awake');
    await page.getByRole('button', { name: 'Sleep now' }).click(wait);
    await sees('Refused: Someone used the PC 2 min ago');
    await force.click(wait);
    await dialog.getByText('open requests fail').waitFor(wait);
  });
  await step('forced sleep: the PC sleeps', 'asleep', async () => {
    await dialog.getByRole('button', { name: 'Force sleep' }).click();
    await page.locator('.hero-state', { hasText: 'Asleep' }).waitFor(wait);
    await sees('Forced to sleep; the next request wakes the PC.');
    if (await force.count()) throw new Error('Force sleep still shows while asleep');
  });
  await step('no Force restart Strata while asleep', 'asleep-strata', async () => {
    await nav(page, base + '/admin/strata');
    await page.locator('.strata-state .badge').waitFor(wait);
    if (await restart.count()) throw new Error('Force restart Strata shows while asleep');
  });
  // The phone pass starts from an awake PC again.
  await fakePc('awake');
  await nav(page, base + '/admin');
  await page.getByRole('button', { name: 'Sleep now' }).waitFor({ timeout: 30000 });
  return findings;
}

// Drives the Planned PC service update against scripts/fake-pc.js: the card's
// two buttons, the armed line with the Overview's, a refusal, and the hero
// while the update runs. Returns the number of findings.
async function pcServiceUpdate(page, errors, name) {
  // Long enough for the idle loop to wake from its default interval after
  // IDLE_CHECK_SECS below is saved.
  const wait = { timeout: 30000 };
  let findings = 0;
  const fake = (path, query) => fetch(`${process.env.FAKE_PC}/fake/${path}?${query}`, { method: 'POST' });
  const save = values => page.evaluate(async values => {
    const resp = await fetch('/admin/api/save-settings', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ values }),
    });
    if (!resp.ok) throw new Error(`save-settings ${resp.status}: ${await resp.text()}`);
  }, values.map(([key, value]) => ({ key, value })));
  const call = path => page.evaluate(async path => {
    const resp = await fetch(`/admin/api/${path}`, {
      method: 'POST',
      headers: { 'content-type': 'application/x-www-form-urlencoded' },
    });
    return resp.status;
  }, path);
  const sees = text => page.getByText(text).first().waitFor(wait);
  const shot = async file => {
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_pc-service-${file}.jpg`, type: 'jpeg', quality: 60, fullPage: true });
    }
  };
  const step = async (label, file, run) => {
    errors.length = 0;
    let issue = null;
    try {
      await run();
    } catch (e) {
      const lines = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n');
      const shown = await page.locator('[role=status], [role=alert]').allInnerTexts().catch(() => []);
      issue = [lines[0], shown.length ? `page shows: ${shown.join(' / ')}` : null,
        ...errors.map(e => `JS error: ${e}`)]
        .filter(Boolean).join('\n     ');
    }
    if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
    console.log(`${issue ? 'FAIL' : 'ok  '} ${name} PC service update: ${label}${issue ? '\n     ' + issue : ''}`);
    await shot(file);
    if (issue) findings++;
  };
  const arm = async () => {
    const status = await call('plan-pc-service-update');
    if (status !== 200) throw new Error(`plan-pc-service-update got ${status}`);
  };

  await step('the plan button next to the main button', 'button', async () => {
    await fake('update', 'mode=reset');
    await fake('pc', 'state=awake');
    // The idle check reads its interval each round; a short one lets the
    // refusal and the running update arrive without waiting out the default.
    // The short retry lets the next plan run right after a refused sleep.
    await save([['IDLE_CHECK_SECS', '1'], ['SLEEP_RETRY_SECS', '1']]);
    await nav(page, base + '/admin/pc');
    await page.getByRole('button', { name: 'Update to 0.3.1' }).waitFor(wait);
    await page.getByRole('button', { name: 'Update before next sleep' }).waitFor(wait);
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    if (overflow > 0) throw new Error(`scrolls sideways by ${overflow}px`);
  });
  await step('an armed plan keeps the main button and shows Cancel', 'planned', async () => {
    await arm();
    await nav(page, base + '/admin/pc');
    await sees('Update planned before next sleep');
    await page.getByRole('button', { name: 'Update to 0.3.1' }).waitFor(wait);
    await page.getByRole('button', { name: 'Cancel' }).waitFor(wait);
    await shot('planned-card');
    await nav(page, base + '/admin');
    await sees('PC service update planned');
  });
  await step('a refused planned update shows its reason', 'refused', async () => {
    await fake('update', 'mode=refuse');
    await save([['IDLE_TIMEOUT_SECS', '1']]);
    await nav(page, base + '/admin/pc');
    await sees('Last try refused: Strata is processing a request');
    // The main button stays next to the plan's line.
    await page.getByRole('button', { name: 'Update to 0.3.1' }).waitFor(wait);
    await page.getByRole('button', { name: 'Cancel' }).click(wait);
    await page.getByRole('button', { name: 'Update before next sleep' }).waitFor(wait);
  });
  await step('the hero says the planned update runs', 'running', async () => {
    await fake('update', 'mode=slow');
    await arm();
    await nav(page, base + '/admin');
    await sees('Updating the PC service …');
    await sees('The PC sleeps once the new version answers.');
    await shot('running-hero');
    await nav(page, base + '/admin/pc');
    await sees('The PC service restarts with the new version …');
    // End the slow update now, so the next pass starts from the old version.
    await fake('update', 'mode=finish');
    await nav(page, base + '/admin/pc');
    await sees('Up to date');
  });
  await save([['IDLE_TIMEOUT_SECS', '900'], ['IDLE_CHECK_SECS', '15'], ['SLEEP_RETRY_SECS', '60']]);
  await fake('update', 'mode=finish');
  await page.waitForTimeout(1500);
  await fake('update', 'mode=reset');
  await fake('pc', 'state=awake');
  return findings;
}

// Opens the optimization prompt of the first installed model: the dialog
// with the text and Copy. Returns the number of findings.
async function optimizationPrompt(page, errors, name) {
  const wait = { timeout: 15000 };
  errors.length = 0;
  let issue = null;
  try {
    await nav(page, base + '/admin/strata');
    await page.getByRole('button', { name: 'Optimization prompt' }).first().click(wait);
    const dialog = page.locator('dialog[open]');
    const text = dialog.locator('textarea');
    await text.waitFor(wait);
    const value = await text.inputValue();
    for (const part of ['I run a local LLM with Strata', '## PC', '## Benchmarks']) {
      if (!value.includes(part)) throw new Error(`prompt lacks "${part}"`);
    }
    await dialog.getByRole('button', { name: 'Copy' }).click();
    await dialog.getByText(/Copied|copy it with Ctrl\+C/).first().waitFor(wait);
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_optimization-prompt.jpg`, type: 'jpeg', quality: 60 });
    }
    await dialog.getByRole('button', { name: 'Close' }).click();
    await page.locator('dialog[open]').waitFor({ state: 'detached', ...wait });
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n')[0];
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} ${name} optimization prompt${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

// Opens a model's earlier speed benchmark runs and the settings of one on the
// benchmarks page, then — below the speed table — a code benchmark run's
// tasks and a model's earlier code benchmark runs on the two code cards, and
// asks to delete a run and a removed model's runs. Returns the number of findings.
async function benchHistory(page, errors, name) {
  const wait = { timeout: 15000 };
  errors.length = 0;
  let issue = null;
  try {
    // The speed table lives on the benchmarks page (#519).
    await nav(page, base + '/admin/benchmarks');
    await page.waitForTimeout(1500);
    await page.getByRole('button', { name: /^▸ IQ3_XXS/ }).click(wait);
    const earlier = page.locator('tr.bench-earlier');
    await earlier.first().waitFor(wait);
    await earlier.first().getByRole('button', { name: 'Settings' }).click(wait);
    await page.getByText('Preset: coding quick (n_gpu_layers 40, threads 12)').waitFor(wait);
    await page.getByText('Engine environment: GGML_CUDA_GRAPHS=1').waitFor(wait);
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_speed-history.jpg`, type: 'jpeg', quality: 60, fullPage: true });
    }
    // Deleting asks first; cancelled, the runs stay for the steps after.
    const dialog = page.locator('dialog[open]');
    await earlier.first().getByRole('button', { name: /^Delete run of IQ3_XXS/ }).click(wait);
    await dialog.getByText('Delete the run of IQ3_XXS from').waitFor(wait);
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_delete-run.jpg`, type: 'jpeg', quality: 60 });
    }
    await dialog.getByRole('button', { name: 'Cancel' }).click();
    await dialog.waitFor({ state: 'detached', ...wait });
    await page.locator('tr.bench-head').filter({ hasText: 'gyro-Gyro-S' })
      .getByRole('button', { name: 'Delete all runs' }).click(wait);
    await dialog.getByText('Delete all runs of gyro-Gyro-S?').waitFor(wait);
    await dialog.getByRole('button', { name: 'Cancel' }).click();
    await dialog.waitFor({ state: 'detached', ...wait });
    // The code cards sit below the speed table on the same page: a model's
    // details show its tasks.
    const code = page.locator('tr.bench-head').filter({ hasText: '24/33' });
    await code.getByRole('button', { name: 'Details' }).click(wait);
    await page.getByText('Broken: 1 earlier test fails now').waitFor(wait);
    // The repo task's score takes the broken test off.
    const repoTask = page.locator('li').filter({ hasText: '6/9 added tests pass, −1 broken' });
    await repoTask.getByText('5/9', { exact: true }).waitFor(wait);
    // A task shows the warnings its change added, its size against the
    // reference and that no judge has graded it.
    await page.getByText('1.8× reference').first().waitFor(wait);
    // The size is rounded to one decimal, and a reference with no counted
    // line shows no size at all.
    await page.getByText('1.5× reference').first().waitFor(wait);
    const noSize = page.locator('li').filter({ hasText: 'LRU cache' });
    if (await noSize.getByText(/× reference/).count()) {
      throw new Error('a task without reference lines shows a size');
    }
    await page
      .getByText('summary.py: F841 local variable `rows` is assigned to but never used')
      .waitFor(wait);
    // The table has a Quality column; a judge graded this run.
    const codeCard = page.locator('section[data-bench=code]');
    await codeCard.getByRole('columnheader', { name: 'Quality' }).waitFor(wait);
    await page.getByText('Quality: 9.5/10').first().waitFor(wait);
    // A run from before the judge reads as "–".
    await codeCard
      .locator('tr.bench-head').filter({ hasText: 'coder-IQ1_M' })
      .locator('td.quality-cell').getByText('–', { exact: true }).waitFor(wait);
    // The task's details show the reference change after its own change.
    const csvTask = page.locator('li').filter({ hasText: 'CSV summary' });
    await csvTask.locator('summary').filter({ hasText: 'Code and test output' }).click(wait);
    await csvTask.getByText('Reference change').waitFor(wait);
    await csvTask.getByText('+import csv').waitFor(wait);
    // The expanded task has the judge's grade and one sentence per criterion.
    await csvTask.getByText('Quality', { exact: true }).waitFor(wait);
    await csvTask.getByText(/readability 8/).waitFor(wait);
    await page.getByRole('button', { name: /^▸ coder-IQ1_M/ }).last().click(wait);
    await page.getByText('No result: the model did not load').waitFor(wait);
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_code-history.jpg`, type: 'jpeg', quality: 60, fullPage: true });
    }
    // The extended card: its own row and an expanded task with its files.
    const extended = page.locator('section[data-bench=extended]');
    const run = extended.locator('tr.bench-head').filter({ hasText: '7/10' });
    await run.getByRole('button', { name: 'Details' }).click(wait);
    await extended.getByText('7/10 hidden tests pass').waitFor(wait);
    await extended.getByText('Bookmarks HTTP service (Python, new repo)', { exact: true }).first().waitFor(wait);
    // Every warning of a new-repo task counts, and its change is measured
    // against the reference solution.
    await extended.getByText('1.3× reference').first().waitFor(wait);
    await extended.getByText('server.py: F401 `os` imported but unused').waitFor(wait);
    const bookmarks = extended.locator('li').filter({ hasText: 'Bookmarks HTTP service' });
    await bookmarks.locator('summary').filter({ hasText: 'Code and test output' }).click(wait);
    await bookmarks.getByText('Reference change').waitFor(wait);
    // What the agent said last, with its change.
    await bookmarks.getByText("The agent's last message").waitFor(wait);
    await extended.getByText('Quality: 7.5/10').first().waitFor(wait);
    // A run graded by another judge than the newest of the table says so.
    await extended.getByText('other judge, not comparable').waitFor(wait);
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_extended-code-benchmark.jpg`, type: 'jpeg', quality: 60, fullPage: true });
    }
    const overflow = await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth);
    if (overflow > 0) throw new Error(`scrolls sideways by ${overflow}px`);
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n')[0];
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} ${name} benchmark history${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

// Opens and cancels the question before removing the old Strata folder,
// which scripts/fake-pc.js offers. Returns the number of findings.
async function oldFolder(page, errors, name) {
  const wait = { timeout: 15000 };
  errors.length = 0;
  let issue = null;
  try {
    await nav(page, base + '/admin/strata/version');
    await page.waitForTimeout(1500);
    await page.getByRole('button', { name: 'Remove old Strata folder' }).click(wait);
    const dialog = page.locator('dialog.confirm');
    await dialog.getByText('The Strata data folder with the models stays').waitFor(wait);
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_old-folder.jpg`, type: 'jpeg', quality: 60 });
    }
    await dialog.getByRole('button', { name: 'Cancel' }).click();
    await page.locator('dialog.confirm[open]').waitFor({ state: 'detached', ...wait });
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n')[0];
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} ${name} remove old Strata folder${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

// Clicks the OpenCode Go link under the judge's address: the URL field takes
// its preset, without saving it.
async function judgePreset(page, errors, name) {
  const wait = { timeout: 15000 };
  errors.length = 0;
  let issue = null;
  try {
    await nav(page, base + '/admin/strata/connection');
    await page.waitForTimeout(1500);
    const input = page.locator('#setting-CODE_BENCH_JUDGE_URL');
    await input.waitFor(wait);
    await page.getByRole('button', { name: 'OpenCode Go' }).click(wait);
    const value = await input.inputValue();
    if (value !== 'https://opencode.ai/inference/go') {
      throw new Error(`the preset filled "${value}"`);
    }
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n')[0];
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} ${name} OpenCode Go preset${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

// Turns Hide model name on in the Connection settings and saves it, then
// creates an API key that shows the model's real name and switches it to
// Hide in the key list; all of it again as it was at the end.
// Returns the number of findings.
async function publicName(page, errors, name) {
  const wait = { timeout: 15000 };
  errors.length = 0;
  let issue = null;
  try {
    await nav(page, base + '/admin/strata/connection');
    await page.waitForTimeout(1500);
    const section = page.locator('#strata-connection');
    const toggle = section.getByRole('switch', { name: 'Hide model name' });
    await toggle.click(wait);
    if (await toggle.getAttribute('aria-checked') !== 'true') throw new Error('the switch did not turn on');
    await section.getByRole('button', { name: 'Save' }).click(wait);
    await section.getByText('Saved', { exact: true }).waitFor(wait);
    if (process.env.SHOTS === '1') {
      await section.screenshot({ path: `${process.env.OUT}/${name}_hide-model.jpg`, type: 'jpeg', quality: 60 });
    }
    await toggle.click(wait);
    await section.getByRole('button', { name: 'Save' }).click(wait);
    await section.getByText('Saved', { exact: true }).waitFor(wait);

    await nav(page, base + '/admin/access');
    await page.waitForTimeout(1500);
    const client = `Script ${name}`;
    await page.fill('#key-name', client);
    await page.selectOption('#key-model-name', 'show');
    await page.getByRole('button', { name: 'Create key' }).click(wait);
    await page.getByText(`New key for “${client}”`).waitFor(wait);
    const row = page.getByLabel(`Model name for ${client}`);
    if (await row.inputValue() !== 'show') throw new Error('the new key does not show the real name');
    await row.selectOption('hide');
    await page.waitForTimeout(1500);
    await nav(page, base + '/admin/access', true);
    await page.waitForTimeout(1500);
    if (await page.getByLabel(`Model name for ${client}`).inputValue() !== 'hide') {
      throw new Error('the key list did not keep Hide');
    }
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_key-model-name.jpg`, type: 'jpeg', quality: 60, fullPage: true });
    }
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n')[0];
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} ${name} public model name${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

// Turns relay mode on in the Connection settings, sees the switch and its
// end as scripts/fake-pc.js reports them, turns it off again and sees it
// disabled with its reason in gaming mode.
// Returns the number of findings.
async function relay(page, errors, name) {
  const wait = { timeout: 15000 };
  errors.length = 0;
  let issue = null;
  try {
    await nav(page, base + '/admin/strata/connection');
    await page.waitForTimeout(1500);
    const toggle = page.getByLabel('Relay through the PC service');
    await toggle.check(wait);
    await page.getByText('Switching: Strata runs with the new mode from its next start').waitFor(wait);
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_relay-switching.jpg`, type: 'jpeg', quality: 60 });
    }
    await page.getByText('On: Strata listens on the PC only').waitFor(wait);
    await toggle.uncheck(wait);
    await page.getByText('Off: the proxy reaches Strata directly').waitFor(wait);
    // In gaming mode the switch is disabled and says why.
    await fetch(`${process.env.FAKE_PC}/fake/pc?state=gaming`, { method: 'POST' });
    await nav(page, base + '/admin/strata/connection', true);
    await page.getByText('Gaming mode is on: switch it off to switch relay mode.').waitFor(wait);
    if (await toggle.isEnabled()) throw new Error('the relay switch can be used in gaming mode');
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_relay-gaming.jpg`, type: 'jpeg', quality: 60 });
    }
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n')[0];
  } finally {
    // Whatever this check saw, the next one starts from an awake PC.
    await fetch(`${process.env.FAKE_PC}/fake/pc?state=awake`, { method: 'POST' });
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} ${name} relay mode${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

// Opens the active model's Engine settings: both fields as the PC service
// reported them, Save and restart once changed; a refused save keeps the
// dialog open; Cancel drops the edits.
// Returns the number of findings.
async function engineOptions(page, errors, name) {
  const wait = { timeout: 15000 };
  errors.length = 0;
  let issue = null;
  try {
    await nav(page, base + '/admin/strata');
    await page.getByRole('button', { name: 'Engine settings' }).first().click(wait);
    const dialog = page.locator('dialog[open]');
    const field = dialog.locator('#IQ3_XXS-engine-options');
    const env = dialog.locator('#IQ3_XXS-engine-env');
    await field.waitFor(wait);
    if ((await field.inputValue()) !== '--threads 8') throw new Error(`options hold "${await field.inputValue()}"`);
    if ((await env.inputValue()) !== 'STRATA_PIN_BY_NEED=1') throw new Error(`env holds "${await env.inputValue()}"`);
    await dialog.getByText('Strata starts with: --native').waitFor(wait);
    const save = dialog.getByRole('button', { name: 'Save and restart' });
    if (!(await save.isDisabled())) throw new Error('Save is enabled before a change');
    await env.fill('STRATA_PIN_BY_NEED=1\nSTRATA_X=1');
    if (await save.isDisabled()) throw new Error('Save stays disabled after a change');
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_engine-settings.jpg`, type: 'jpeg', quality: 60 });
    }
    // Its expert profiles: the warning about learned ones, Standard, the
    // learning one with its progress, and Learn new profile.
    const experts = dialog.locator('.expert-profiles');
    await experts.getByText('Standard', { exact: true }).waitFor(wait);
    await experts.locator('.warning', { hasText: 'together with --adapt-async or --expert-cache-per-layer' }).waitFor(wait);
    await experts.getByText(/^learning: .* tokens/).waitFor(wait);
    await experts.getByRole('button', { name: 'Stop learning' }).waitFor(wait);
    await experts.getByRole('button', { name: 'Learn new profile' }).waitFor(wait);
    if (process.env.SHOTS === '1') {
      await experts.scrollIntoViewIfNeeded();
      await page.screenshot({ path: `${process.env.OUT}/${name}_expert-profiles.jpg`, type: 'jpeg', quality: 60 });
    }
    // A refused save keeps the dialog open with the reason and what was typed.
    await env.fill('9X=1');
    await save.click(wait);
    // The proxy's own refusal, or on the phone pass the PC's (a code
    // benchmark from the desk pass still runs).
    await dialog.getByRole('alert').waitFor(wait);
    if ((await env.inputValue()) !== '9X=1') throw new Error('the refused text is gone');
    await dialog.getByRole('button', { name: 'Cancel' }).click();
    await page.locator('dialog[open]').waitFor({ state: 'detached', ...wait });
    await page.getByRole('button', { name: 'Engine settings' }).first().click(wait);
    const again = page.locator('dialog[open] #IQ3_XXS-engine-env');
    if ((await again.inputValue()) !== 'STRATA_PIN_BY_NEED=1') throw new Error('Cancel kept the edit');
    await page.locator('dialog[open]').getByRole('button', { name: 'Cancel' }).click();
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n')[0];
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} ${name} engine settings${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

// Shows the 1k | 1M switch for the energy lines at the top of the models
// list: 1k pressed at first; after pressing 1M and reloading the page, 1M is
// pressed and 1k is not, remembered in this browser. Then back to 1k, so a
// later check of this page and a second run of this one see 1k again.
// Returns the number of findings.
async function energyUnit(page, errors, name) {
  const wait = { timeout: 15000 };
  errors.length = 0;
  let issue = null;
  try {
    await nav(page, base + '/admin/strata');
    await page.waitForTimeout(1500);
    const group = page.getByRole('group', { name: 'Energy per' });
    const k = group.getByRole('button', { name: '1k', exact: true });
    const m = group.getByRole('button', { name: '1M', exact: true });
    await k.waitFor(wait);
    const pressed = async button => (await button.getAttribute('aria-pressed')) === 'true';
    if (!(await pressed(k))) throw new Error('1k is not pressed at first');
    if (await pressed(m)) throw new Error('1M is pressed at first');
    await m.click(wait);
    if (await pressed(k)) throw new Error('1k is still pressed after the click');
    if (!(await pressed(m))) throw new Error('1M is not pressed after the click');
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_energy-unit.jpg`, type: 'jpeg', quality: 60, fullPage: true });
    }
    await nav(page, base + '/admin/strata', true);
    await page.waitForTimeout(1500);
    const again = page.getByRole('group', { name: 'Energy per' });
    if (!(await pressed(again.getByRole('button', { name: '1M', exact: true })))) {
      throw new Error('1M is not pressed after the reload');
    }
    if (await pressed(again.getByRole('button', { name: '1k', exact: true }))) {
      throw new Error('1k is pressed after the reload');
    }
    // Back to 1k: the stored choice is what every later check of this page runs in.
    await again.getByRole('button', { name: '1k', exact: true }).click(wait);
    if (!(await pressed(again.getByRole('button', { name: '1k', exact: true })))) {
      throw new Error('1k is not pressed after the second click');
    }
    if (await pressed(again.getByRole('button', { name: '1M', exact: true }))) {
      throw new Error('1M is still pressed after the second click');
    }
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n')[0];
  } finally {
    // Back to 1k whatever the switch saw: the stored choice is what every
    // later check of this page runs in.
    const units = page.getByRole('group', { name: 'Energy per' });
    await units.getByRole('button', { name: '1k', exact: true }).click({ timeout: 3000 }).catch(() => {});
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} ${name} energy unit switch${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

// Opens Tune of the first installed model: the dialog with how long and for
// what, closed again without starting; then the preset lines, Undo's and Turn off's questions, and a
// running tune's log and measurements. Returns the number of findings.
async function tune(page, errors, name) {
  const wait = { timeout: 15000 };
  errors.length = 0;
  let issue = null;
  try {
    await nav(page, base + '/admin/strata');
    await page.getByText('Last tune (quick, coding)').first().waitFor(wait);
    await page.getByRole('button', { name: 'Tune', exact: true }).first().click(wait);
    const dialog = page.locator('dialog[open]');
    await dialog.getByLabel('How long').selectOption('thorough');
    await dialog.getByLabel('For').selectOption('chat');
    await dialog.getByRole('button', { name: 'Start tuning' }).waitFor(wait);
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_tune.jpg`, type: 'jpeg', quality: 60 });
    }
    await dialog.getByRole('button', { name: 'Cancel' }).click();
    await page.locator('dialog[open]').waitFor({ state: 'detached', ...wait });
    // The preset lines, and Undo asks first.
    await page.getByText('active; re-check offered, because the graphics driver changed').waitFor(wait);
    await page.getByText(': not applied', { exact: false }).first().waitFor(wait);
    await page.getByText('No tuning for this context').waitFor(wait);
    await page.getByRole('button', { name: 'Undo preset' }).first().click(wait);
    await page.locator('dialog[open]').getByText('Undo the preset for IQ3_XXS?').waitFor(wait);
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_preset-undo.jpg`, type: 'jpeg', quality: 60 });
    }
    await page.locator('dialog[open]').getByRole('button', { name: 'Cancel' }).click();
    await page.locator('dialog[open]').waitFor({ state: 'detached', ...wait });
    await page.getByRole('button', { name: 'Apply preset' }).first().waitFor(wait);
    // Turn off asks first too.
    await page.getByRole('button', { name: 'Turn off preset' }).first().click(wait);
    await page.locator('dialog[open]').getByText('Turn the preset off for IQ3_XXS?').waitFor(wait);
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_preset-off.jpg`, type: 'jpeg', quality: 60 });
    }
    await page.locator('dialog[open]').getByRole('button', { name: 'Cancel' }).click();
    await page.locator('dialog[open]').waitFor({ state: 'detached', ...wait });
    // A tune with nothing measured yet: its running time, no 0 % bar.
    await fetch(`${process.env.FAKE_PC}/fake/tune-start`, { method: 'POST' });
    await page.getByText('Running for 12m').waitFor(wait);
    const bars = await page.locator('section.job progress').count();
    if (bars) throw new Error(`a tune with nothing measured shows ${bars} progress bar(s)`);
    if (process.env.SHOTS === '1') {
      await page.getByText('Running for 12m').scrollIntoViewIfNeeded();
      await page.screenshot({ path: `${process.env.OUT}/${name}_tune-start.jpg`, type: 'jpeg', quality: 60 });
    }
    // A running tune: its step log and its measurements so far.
    await fetch(`${process.env.FAKE_PC}/fake/tune`, { method: 'POST' });
    await page.getByText('[5m] Trying: Keep more of the conversation', { exact: false }).waitFor(wait);
    await page.getByText('Measured so far').waitFor(wait);
    await page.getByText('Your current settings: 171.4 tok/s').waitFor(wait);
    await page.getByText('172.2 tok/s (+0.5 %) · fastest so far', { exact: false }).waitFor(wait);
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_tune-running.jpg`, type: 'jpeg', quality: 60 });
    }
    await page.getByText('Measured so far').waitFor({ state: 'detached', ...wait });
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n').slice(0, 3).join(' ');
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} ${name} tune${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

// Drives "Benchmark all models" against scripts/fake-pc.js: the dialog, then a
// run over all models with its progress. Returns the number of findings.
async function codeBench(page, errors) {
  const wait = { timeout: 15000 };
  let findings = 0;
  const sees = async text => page.getByText(text).first().waitFor(wait);
  const step = async (name, shot, run) => {
    errors.length = 0;
    let issue = null;
    try {
      await run();
    } catch (e) {
      const lines = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n');
      const shown = await page.locator('[role=status], [role=alert], dialog[open]').allInnerTexts().catch(() => []);
      issue = [lines[0], lines.length > 1 ? lines.at(-1).trim() : null,
        shown.length ? `page shows: ${shown.join(' / ')}` : null, ...errors.map(e => `JS error: ${e}`)]
        .filter(Boolean).join('\n     ');
    }
    if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
    console.log(`${issue ? 'FAIL' : 'ok  '} desk code-benchmark ${name}${issue ? '\n     ' + issue : ''}`);
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/desk_code-benchmark-${shot}.jpg`, type: 'jpeg', quality: 60, fullPage: true });
    }
    if (issue) return 1;
    return 0;
  };

  const code = page.locator('section[data-bench=code]');
  const extended = page.locator('section[data-bench=extended]');

  findings += await step('the extended card runs with the active model', 'extended', async () => {
    await nav(page, base + '/admin/benchmarks');
    await page.waitForTimeout(2000);
    await extended.getByRole('button', { name: 'Run extended benchmark' }).click(wait);
    const dialog = page.locator('dialog.confirm');
    await dialog.getByText('Run the extended benchmark?').waitFor(wait);
    await dialog.getByRole('button', { name: 'Run extended benchmark' }).click();
    await sees('Running with IQ3_XXS');
    await extended.getByRole('button', { name: 'Cancel extended benchmark' }).click(wait);
    await page.locator('dialog.confirm').locator('button.danger').click();
    await extended.getByText(/The last run with .* was cancelled\./).waitFor(wait);
  });

  findings += await step('the dialog and a run over all models', 'all', async () => {
    await nav(page, base + '/admin/benchmarks');
    // The model count comes from the Strata answer the benchmarks-page visit
    // above left; give the card time to read it before opening the dialog.
    await page.waitForTimeout(2000);
    await code.getByRole('button', { name: 'Benchmark all models' }).click(wait);
    const dialog = page.locator('dialog.confirm');
    await dialog.getByText('3 models').waitFor(wait);
    await dialog.getByText('4 tasks each').waitFor(wait);
    await dialog.getByText('comes back at the end').waitFor(wait);
    await dialog.getByRole('button', { name: 'Benchmark all models' }).click();
    // The fake PC finishes the first Activate and the runner reports a task
    // running, so the progress reaches the first task of the first model.
    await sees('Model 1 of 3 · task 1 of 4');
    // Stop it, so the run does not keep the PC awake throughout the phone pass.
    await page.getByRole('button', { name: 'Cancel code benchmark' }).click(wait);
    const cancelDialog = page.locator('dialog.confirm');
    await cancelDialog.locator('button.danger').click();
    await code.getByText(/The last run with .* was cancelled\./).waitFor(wait);
  });
  return findings;
}

// The design's column width at a viewport: the 1008px design, wider in steps
// on very wide monitors (main.css). The page column matches this exactly
// wherever the main area can hold it, so a CSS step and its test cannot
// drift apart.
const designWidth = w => (w >= 3440 ? 1536 : w >= 2560 ? 1280 : 1008);

// The page fits its own screen: the document gets no sideways scrollbar, the
// centered page column keeps an equal empty gutter on each side on a wide
// screen and never grows past its design width — 1008px, or a wider step on
// a very wide monitor (#512) — and the overview's hero card keeps its whole
// height: a flex column that scrolls shrinks its items, and the hero, the one
// child with overflow hidden, was crushed to a sliver with its buttons
// unclickable underneath the tiles below (#506).
// Returns the number of findings.
// The overview deck at this viewport: every cell keeps its value and its
// sub-line inside its box — a nowrap sub-line once ran across the divider
// into the next cell's text, and the speed cell's single nowrap value line
// ran over the divider whenever its numbers were wide (#520, #520 review) —
// and a divider sits only between cells that share a
// row: the cell that starts a row, its left edge at the band's content
// edge, carries no border-left. Returns 0 or 1.
async function deckFits(page, errors, name) {
  errors.length = 0;
  let issue = null;
  try {
    await nav(page, base + '/admin');
    await page.locator('.deck').waitFor({ timeout: 15000 });
    const bad = await page.evaluate(() => {
      const deck = document.querySelector('.deck');
      const edge = deck.getBoundingClientRect().left + parseFloat(window.getComputedStyle(deck).paddingLeft);
      const out = [];
      for (const cell of deck.querySelectorAll('.dcell')) {
        const label = (cell.querySelector('.dl')?.textContent || cell.className).trim();
        const dv = cell.querySelector('.dv');
        const sub = cell.querySelector('.ds');
        if (dv && dv.scrollWidth > dv.clientWidth + 1) out.push(`${label}: its value line overflows the cell`);
        if (sub && sub.scrollWidth > sub.clientWidth + 1) out.push(`${label}: its sub-line overflows the cell`);
        const startsRow = Math.abs(cell.getBoundingClientRect().left - edge) < 1.5;
        const width = parseFloat(window.getComputedStyle(cell).borderLeftWidth);
        if (startsRow && width !== 0) out.push(`${label}: a divider sits at the start of its row`);
        if (!startsRow && width === 0) out.push(`${label}: no divider between it and the cell beside it`);
      }
      return out;
    });
    if (bad.length) issue = bad.join('; ');
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n')[0];
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} ${name} deck cells hold their lines and dividers${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

async function pageFits(page, errors, name) {
  const wait = { timeout: 15000 };
  errors.length = 0;
  let issue = null;
  // The column and the empty gutters beside it, inside the scroller's
  // padding and past its scrollbar: what a centered column leaves.
  const gutters = () => {
    const content = document.querySelector('main.content');
    const col = content.querySelector(':scope > .page');
    if (!col) return { hasCol: false };
    const cs = window.getComputedStyle(content);
    const padL = parseFloat(cs.paddingLeft);
    const padR = parseFloat(cs.paddingRight);
    const cr = content.getBoundingClientRect();
    const scrollW = content.offsetWidth - content.clientWidth;
    const pr = col.getBoundingClientRect();
    return {
      hasCol: true,
      colW: Math.round(pr.width),
      avail: content.clientWidth - padL - padR,
      gapLeft: Math.round(pr.left - cr.left - padL),
      gapRight: Math.round(cr.right - scrollW - pr.right - padR),
    };
  };
  try {
    await nav(page, base + '/admin');
    await page.waitForSelector('.hero', wait);
    await page.waitForTimeout(800);
    const vp = page.viewportSize();
    const facts = await page.evaluate(() => {
      const doc = document.documentElement;
      const hero = document.querySelector('.hero');
      const btn = hero.querySelector('.hero-btn');
      btn.scrollIntoView({ block: 'center' });
      const br = btn.getBoundingClientRect();
      const top = document.elementFromPoint(br.left + br.width / 2, br.top + br.height / 2);
      // The sleep ring's label sits wholly inside the ring's hole, so the
      // stroke never covers the words and the words never cover the ring:
      // at the old 78px the label's ends sat on the arc (#520 review).
      const ring = document.querySelector('.ring');
      let ringFits = true;
      if (ring) {
        const circle = ring.querySelector('circle');
        const r = +circle.getAttribute('r');
        const half = +circle.getAttribute('stroke-width') / 2;
        const box = ring.getBoundingClientRect();
        const center = box.left + box.width / 2;
        const label = ring.querySelector('.rv span').getBoundingClientRect();
        ringFits = label.left >= center - (r - half) && label.right <= center + (r - half);
      }
      return {
        docSideways: doc.scrollWidth - doc.clientWidth,
        bodySideways: document.body.scrollWidth - document.body.clientWidth,
        heroClipped: hero.scrollHeight - hero.clientHeight,
        btnHit: !!top && (top === btn || btn.contains(top)),
        ringFits,
      };
    });
    if (facts.docSideways > 0) throw new Error(`the document scrolls sideways by ${facts.docSideways}px`);
    if (facts.bodySideways > 0) throw new Error(`the body scrolls sideways by ${facts.bodySideways}px`);
    if (facts.heroClipped > 1) throw new Error(`the hero card clips ${facts.heroClipped}px of its own content`);
    if (!facts.btnHit) throw new Error("the hero card's first button does not take the click");
    if (!facts.ringFits) throw new Error("the sleep ring's label sits on its own stroke");
    // The column at this viewport: centered, and exactly the design's width
    // wherever the main area can hold it — the 1008px design or a wider step
    // on a very wide monitor.
    const own = await page.evaluate(gutters);
    if (!own.hasCol) throw new Error('the content column has no centered page of its own');
    if (Math.abs(own.gapLeft - own.gapRight) > 1) {
      throw new Error(`the page column is off-center: ${own.gapLeft}px left, ${own.gapRight}px right`);
    }
    if (vp.width >= 1280 && own.avail >= designWidth(vp.width) && Math.abs(own.colW - designWidth(vp.width)) > 1) {
      throw new Error(`the page column is ${own.colW}px at ${vp.width}px wide, not the design's ${designWidth(vp.width)}px`);
    }
    // And on a wide screen: the empty columns exist and stay equal (#512).
    await page.setViewportSize({ width: 1920, height: 900 });
    await page.waitForTimeout(400);
    const wide = await page.evaluate(gutters);
    await page.setViewportSize(vp);
    if (!wide.hasCol) throw new Error('the content column has no centered page of its own');
    if (Math.abs(wide.colW - designWidth(1920)) > 1) {
      throw new Error(`the page column grows to ${wide.colW}px on a wide screen, past the design's ${designWidth(1920)}px`);
    }
    if (wide.gapLeft < 1 || wide.gapRight < 1) {
      throw new Error(`the page column fills the wide screen: ${wide.gapLeft}px left, ${wide.gapRight}px right`);
    }
    if (Math.abs(wide.gapLeft - wide.gapRight) > 1) {
      throw new Error(`the page column is off-center on a wide screen: ${wide.gapLeft}px left, ${wide.gapRight}px right`);
    }
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_page-fits.jpg`, type: 'jpeg', quality: 60 });
    }
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n')[0];
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} ${name} page fits its screen${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

// The settings drawer: opens from the sidebar's foot with every group folded,
// and is as wide as the viewport allows — wide enough that the settings'
// widest table shows whole instead of cut at the panel edge (#506). It holds
// the proxy's own settings only — Connection, Transport and System; every
// other page is a page of its own now (#511, #519). One group unfolds at a
// time: a head expands itself and folds the others, and the head of the open
// group folds it again while the drawer stands. Nothing of the open group
// sits past the panel's edge outside a table's own scroll box. Returns the
// number of findings.
async function settingsDrawer(page, errors, name) {
  const wait = { timeout: 15000 };
  errors.length = 0;
  let issue = null;
  let opened = false;
  try {
    await nav(page, base + '/admin');
    await page.locator('.sidetrigger').click(wait);
    const drawer = page.locator('aside.drawer');
    await drawer.waitFor(wait);
    opened = true;
    const vw = page.viewportSize().width;
    const width = await drawer.evaluate(el => Math.round(el.getBoundingClientRect().width));
    const want = Math.min(1000, vw);
    if (Math.abs(width - want) > 1) throw new Error(`the drawer is ${width}px wide, not the ${want}px the widest table needs`);
    const groups = (await page.locator('.dghead b').allTextContents()).map(t => t.trim().toLowerCase());
    const wantGroups = ['connection', 'transport', 'system'];
    if (groups.join(',') !== wantGroups.join(',')) {
      throw new Error(`the drawer's groups are ${groups.join(', ')}, not ${wantGroups.join(', ')}`);
    }
    const head = i => page.locator('.dghead').nth(i);
    const expanded = i => head(i).getAttribute('aria-expanded');
    for (let i = 0; i < wantGroups.length; i++) {
      if ((await expanded(i)) !== 'false') throw new Error('a group is open when the drawer opens from the sidebar');
    }
    if (process.env.SHOTS === '1') {
      await page.screenshot({ path: `${process.env.OUT}/${name}_settings-drawer.jpg`, type: 'jpeg', quality: 60 });
    }
    for (let i = 0; i < wantGroups.length; i++) {
      await head(i).click(wait);
      if ((await expanded(i)) !== 'true') throw new Error(`the ${i + 1}th group did not open`);
      if ((await page.locator('.dgroup.open').count()) !== 1) throw new Error(`more than one group is open after opening the ${i + 1}th`);
      for (let j = 0; j < wantGroups.length; j++) {
        if (j !== i && (await expanded(j)) !== 'false') throw new Error(`the ${j + 1}th group stayed open beside the ${i + 1}th`);
      }
      const past = await page.evaluate(() => {
        const dr = document.querySelector('aside.drawer').getBoundingClientRect();
        const body = document.querySelector('.dgroup.open .dgbody');
        const out = [];
        for (const el of body.querySelectorAll('*')) {
          const r = el.getBoundingClientRect();
          if (r.width < 1 || r.height < 1) continue;
          if (r.right > dr.right - 1 && !el.closest('.table-scroll')) out.push(el.tagName);
        }
        const dbody = document.querySelector('.dbody');
        return { out: out.slice(0, 3), dbodySideways: dbody.scrollWidth - dbody.clientWidth };
      });
      if (past.dbodySideways > 1) throw new Error(`the drawer body scrolls sideways by ${past.dbodySideways}px`);
      if (past.out.length) throw new Error(`content sits past the panel edge outside a table: ${past.out.join(', ')}`);
    }
    // The open group's own head folds it again; the drawer stands, folded.
    await head(2).click(wait);
    if ((await expanded(2)) !== 'false') throw new Error('the open group did not fold on its own head');
    if ((await page.locator('.dgroup.open').count()) !== 0) throw new Error('a group stayed open after folding it');
    await drawer.waitFor(wait);
    await page.locator('.dclose').click(wait);
    await drawer.waitFor({ state: 'detached', timeout: 15000 });
    opened = false;
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n')[0];
  } finally {
    if (opened) await page.locator('.dclose').click({ timeout: 3000 }).catch(() => {});
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} ${name} settings drawer${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

// The pages Models and the PC, out of the settings drawer (#511): no link on
// the overview points at a fragment that moved out, the hero's quiet link
// lands on the PC page, the deck's Strata cell always links to the models
// page and leads there, and the models page answers on its own address —
// each with its own heading and lead.
async function movedPages(page, errors, name) {
  const wait = { timeout: 15000 };
  errors.length = 0;
  let issue = null;
  try {
    await nav(page, base + '/admin');
    const fragments = await page.evaluate(() =>
      [...document.querySelectorAll('a[href*="#models"], a[href*="#pc"], a[href*="#access"]')]
        .map(a => a.getAttribute('href')));
    if (fragments.length) throw new Error(`links still point at the moved fragments: ${fragments.join(', ')}`);
    await page.locator('a.hero-link', { hasText: 'PC service and updates' }).click(wait);
    await page.waitForURL('**/admin/pc', wait);
    await page.locator('.page-head h1', { hasText: 'PC' }).waitFor(wait);
    await page.locator('.page-head .lead', { hasText: 'The PC service' }).waitFor(wait);
    // Back to the overview, then the deck's Strata cell — a link even when
    // no Strata job runs — leads to the models page.
    await nav(page, base + '/admin');
    await page.locator('a.dcell[href="/admin/strata"]').click(wait);
    await page.waitForURL('**/admin/strata', wait);
    await page.locator('.page-head h1', { hasText: 'Models' }).waitFor(wait);
    await page.locator('.page-head .lead', { hasText: 'runs the models' }).waitFor(wait);
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n')[0];
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} ${name} moved pages${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

// The left bar carries every page of the proxy but the settings (#519): the
// two bands and the eight items in order, visible and labelled on every page,
// each item clickable from every page and landing on its route, and the
// collapsed rail showing every icon. The phone's bottom bar hides the bands
// and keeps the buttons, so there the items are clicked once. The drawer holds
// the settings groups only; the settings drawer's check names them.
async function sidebarNav(page, errors, name) {
  const wait = { timeout: 15000 };
  errors.length = 0;
  let issue = null;
  const items = [
    ['/admin', 'Overview'],
    ['/admin/requests', 'Requests'],
    ['/admin/strata', 'Models'],
    ['/admin/benchmarks', 'Benchmarks'],
    ['/admin/output', 'Output'],
    ['/admin/history', 'History'],
    ['/admin/pc', 'PC'],
    ['/admin/access', 'Access'],
  ];
  try {
    await nav(page, base + '/admin');
    const bands = page.locator('.sidebar .band');
    const shown = [];
    for (let i = 0; i < await bands.count(); i++) {
      if (await bands.nth(i).isVisible()) shown.push((await bands.nth(i).innerText()).trim().toUpperCase());
    }
    if (name === 'phone') {
      if (shown.length) throw new Error(`the phone's bottom bar shows a band: ${shown.join(', ')}`);
    } else if (shown.join(', ') !== 'LIVE, MANAGEMENT') {
      throw new Error(`the sidebar's bands read: ${shown.join(', ')}`);
    }
    // Every item is visible and labelled, in the order of the bands.
    const navItems = page.locator('.sidebar a.navbtn');
    if (await navItems.count() !== items.length) {
      throw new Error(`the sidebar shows ${await navItems.count()} items, not ${items.length}`);
    }
    for (const [href, label] of items) {
      const item = page.locator(`.sidebar a.navbtn[href="${href}"]`);
      await item.waitFor(wait);
      if (!(await item.isVisible())) throw new Error(`the ${label} item is not visible`);
      const text = (await item.innerText()).trim();
      if (text !== label) throw new Error(`the ${label} item reads "${text}"`);
    }
    // Every item is clickable and lands on its route: from the overview, and
    // on the desk view from every page of the bar.
    const land = async href => {
      await page.locator(`.sidebar a.navbtn[href="${href}"]`).click(wait);
      await page.waitForURL(`**${href}`, wait);
    };
    if (name === 'desk') {
      for (const [href] of items) {
        await nav(page, base + href);
        for (const [target] of items) await land(target);
      }
    } else {
      await nav(page, base + '/admin');
      for (const [href] of items) await land(href);
    }
    if (name !== 'phone') {
      // The collapsed rail shows every icon.
      await nav(page, base + '/admin');
      await page.locator('.sidetoggle').click(wait);
      const icons = page.locator('.sidebar a.navbtn svg');
      if (await icons.count() !== items.length) {
        throw new Error(`the rail shows ${await icons.count()} icons, not ${items.length}`);
      }
      for (let i = 0; i < items.length; i++) {
        if (!(await icons.nth(i).isVisible())) throw new Error(`the rail hides the ${items[i][1]} icon`);
      }
      await page.locator('.sidetoggle').click(wait);
    }
  } catch (e) {
    issue = e.message.replace(/\x1b\[\d+m/g, '').trim().split('\n')[0];
  }
  if (!issue && errors.length) issue = `JS error: ${errors[0]}`;
  console.log(`${issue ? 'FAIL' : 'ok  '} ${name} sidebar nav${issue ? '\n     ' + issue : ''}`);
  return issue ? 1 : 0;
}

(async () => {
  const browser = await chromium.launch();
  let findings = 0;
  for (const [name, viewport, colorScheme, layoutOnly, deviceScaleFactor] of views) {
    const ctx = await browser.newContext({ viewport, colorScheme, deviceScaleFactor });
    const page = await ctx.newPage();
    const errors = [];
    page.on('pageerror', e => errors.push(e.message));
    page.on('console', m => { if (m.type() === 'error') consoleErrors.push(`console: ${m.text().slice(0, 600)}`); });
    if (name === 'desk') {
      await login(page);
      findings += await sendRequests(page, errors);
    } else {
      await page.goto(base + '/admin');
      if (await page.locator('#password').count()) {
        await page.fill('#password', password);
        await page.click('button[type=submit]');
        await page.waitForSelector('#password', { state: 'detached' });
      }
    }
    for (const area of areas) {
      findings += await check(page, errors, name, area, expected[area] ?? [], area.replace(/\//g, '_'));
    }
    findings += await deckFits(page, errors, name);
    findings += await pageFits(page, errors, name);
    findings += await settingsDrawer(page, errors, name);
    findings += await movedPages(page, errors, name);
    findings += await sidebarNav(page, errors, name);
    // The wide views and the zoom case verify the layout only: the passes
    // below drive the product, and no width or zoom changes what they test.
    if (!layoutOnly) {
      findings += await requestCharts(page, errors, name);
      if (name === 'phone') findings += await requestDetails(page, errors, name);
      findings += await optimizationPrompt(page, errors, name);
      findings += await oldFolder(page, errors, name);
      findings += await benchHistory(page, errors, name);
      findings += await tune(page, errors, name);
      findings += await engineOptions(page, errors, name);
      findings += await energyUnit(page, errors, name);
      // Before the code benchmark, whose background run holds the PC awake.
      findings += await pcServiceUpdate(page, errors, name);
      findings += await sameVersion(page, errors, name);
      findings += await publicName(page, errors, name);
      findings += await judgePreset(page, errors, name);
      if (name === 'desk') {
        for (const [state, mode, texts] of summaryStates) {
          const upstream = state.padEnd(40, '0');
          await fetch(`${process.env.FAKE_PC}/fake/summary?mode=${mode}&upstream=${upstream}`, { method: 'POST' });
          // The first visit starts the summary; a refused one shows on the next.
          if (mode === 'fail') await nav(page, base + '/admin/strata/version');
          findings += await check(page, errors, name, `/admin/strata/version (${state})`, texts, `_admin_strata_version-${state}`);
        }
        // The phone pass starts again from the first upstream and a written summary.
        await fetch(`${process.env.FAKE_PC}/fake/summary?mode=answer`, { method: 'POST' });
        // An unreadable catalog asks for a Strata update instead of the list.
        await fetch(`${process.env.FAKE_PC}/fake/catalog?state=unreadable`, { method: 'POST' });
        findings += await check(page, errors, name, '/admin/strata (catalog unreadable)', ['Update Strata to choose a model', 'IQ3_XXS'], '_admin_strata-unreadable');
        await fetch(`${process.env.FAKE_PC}/fake/catalog?state=read`, { method: 'POST' });
        findings += await relay(page, errors, name);
        findings += await forced(page, errors);
        findings += await codeBench(page, errors);
      }
    }
    await ctx.close();
  }
  await browser.close();
  process.exit(findings ? 1 : 0);
})();
