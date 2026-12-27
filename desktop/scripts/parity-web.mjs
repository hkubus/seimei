#!/usr/bin/env node
// Captures deterministic reference screenshots of the seimei web UI against a running QA server.
// Uses headless Chromium over Chrome DevTools Protocol with zero external npm dependencies.

import { spawn } from 'node:child_process';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const baseUrl = (process.env.SEIMEI_QA_URL || 'http://127.0.0.1:8431').replace(/\/$/, '');
const password = process.env.SEIMEI_QA_PASSWORD || '';
const outDir = process.argv[2] || 'tmp/parity/web';
mkdirSync(outDir, { recursive: true });

const profile = mkdtempSync(join(tmpdir(), 'seimei-parity-'));
const chrome = spawn(
  process.env.CHROMIUM || 'chromium',
  [
    '--headless=new',
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-background-networking',
    '--disable-sync',
    '--mute-audio',
    '--remote-debugging-port=0',
    `--user-data-dir=${profile}`,
    'about:blank',
  ],
  { stdio: ['ignore', 'pipe', 'pipe'] },
);

function cleanup() {
  try { chrome.kill('SIGTERM'); } catch {}
  try { rmSync(profile, { recursive: true, force: true }); } catch {}
}
process.on('exit', cleanup);
process.on('SIGINT', () => { cleanup(); process.exit(130); });

async function waitForDevTools() {
  return new Promise((resolve, reject) => {
    let buf = '';
    const timer = setTimeout(() => reject(new Error('Timed out waiting for Chromium DevTools URL')), 15000);
    chrome.stderr.on('data', (chunk) => {
      buf += chunk.toString();
      const m = buf.match(/DevTools listening on (ws:\/\/[^\s]+)/);
      if (m) {
        clearTimeout(timer);
        resolve(m[1]);
      }
    });
    chrome.on('exit', (code) => {
      clearTimeout(timer);
      reject(new Error(`Chromium exited early with code ${code}: ${buf}`));
    });
  });
}

class Cdp {
  constructor(ws) {
    this.ws = ws;
    this.id = 0;
    this.pending = new Map();
    ws.addEventListener('message', (ev) => {
      const msg = JSON.parse(ev.data);
      if (msg.id && this.pending.has(msg.id)) {
        const { resolve, reject } = this.pending.get(msg.id);
        this.pending.delete(msg.id);
        if (msg.error) reject(new Error(msg.error.message));
        else resolve(msg.result);
      }
    });
  }
  send(method, params = {}) {
    const id = ++this.id;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }
  async eval(expression) {
    const r = await this.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.text || 'JS eval failed');
    return r.result?.value;
  }
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function connectPage(browserWsUrl) {
  const port = new URL(browserWsUrl).port;
  const targets = await fetch(`http://127.0.0.1:${port}/json/list`).then((r) => r.json());
  const page = targets.find((t) => t.type === 'page');
  if (!page) throw new Error('No page target found');
  const ws = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    ws.addEventListener('open', resolve);
    ws.addEventListener('error', reject);
  });
  const cdp = new Cdp(ws);
  await cdp.send('Page.enable');
  await cdp.send('Runtime.enable');
  await cdp.send('Emulation.setEmulatedMedia', {
    features: [{ name: 'prefers-reduced-motion', value: 'reduce' }],
  });
  return cdp;
}

async function setViewport(cdp, width, height) {
  await cdp.send('Emulation.setDeviceMetricsOverride', {
    width,
    height,
    deviceScaleFactor: 1,
    mobile: width < 720,
  });
}

async function setTheme(cdp, mode) {
  await cdp.eval(`(() => {
    localStorage.setItem('seimei.theme', JSON.stringify({ theme: 'catppuccin', mode: '${mode}', accent: 'mauve', seed: null }));
    localStorage.removeItem('seimei.themeVars');
  })()`);
  await cdp.send('Page.reload', { ignoreCache: true });
  await waitForApp(cdp);
}

async function waitForApp(cdp) {
  for (let i = 0; i < 60; i++) {
    const ready = await cdp.eval(`(() => {
      const log = document.getElementById('log');
      const conn = document.getElementById('connecting');
      return !!log && (!conn || conn.hidden) && document.fonts.status === 'loaded';
    })()`);
    if (ready) break;
    await sleep(150);
  }
  await sleep(400);
}

async function shot(cdp, name) {
  const { data } = await cdp.send('Page.captureScreenshot', { format: 'png' });
  const path = join(outDir, `${name}.png`);
  writeFileSync(path, Buffer.from(data, 'base64'));
  console.log(`saved ${path}`);
}

try {
  const browserWs = await waitForDevTools();
  const cdp = await connectPage(browserWs);
  await setViewport(cdp, 1280, 820);
  await cdp.send('Page.navigate', { url: `${baseUrl}/` });
  await sleep(600);

  // Capture login screen if auth is enabled, then sign in.
  const isLogin = await cdp.eval(`document.body.classList.contains('login')`);
  if (isLogin) {
    await shot(cdp, 'login-desktop-dark');
    if (password) {
      await cdp.eval(`(async () => {
        const r = await fetch('api/auth/password', {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify({ password: ${JSON.stringify(password)} }),
        });
        if (!r.ok) throw new Error('QA login failed: ' + r.status);
      })()`);
      await cdp.send('Page.reload', { ignoreCache: true });
    }
  }
  await waitForApp(cdp);
  await setTheme(cdp, 'dark');

  // 1. Chat (desktop dark)
  await shot(cdp, 'chat-desktop-dark');

  // 2. Trajectory
  await cdp.eval(`document.getElementById('lt-traj')?.click()`);
  await sleep(300);
  await shot(cdp, 'trajectory-desktop-dark');

  // 3. Tasks Now & All tasks
  await cdp.eval(`document.getElementById('lt-tasks')?.click()`);
  await sleep(350);
  await shot(cdp, 'tasks-now-desktop-dark');
  await cdp.eval(`document.querySelectorAll('.tview button')[1]?.click()`);
  await sleep(300);
  await shot(cdp, 'tasks-all-desktop-dark');
  await cdp.eval(`document.querySelectorAll('.tview button')[0]?.click()`);

  // 4. Agents & first Agent detail page
  await cdp.eval(`location.hash = '#agents'`);
  await sleep(400);
  await shot(cdp, 'agents-desktop-dark');
  await cdp.eval(`document.querySelector('#agents .agent')?.click()`);
  await sleep(450);
  await shot(cdp, 'agent-detail-desktop-dark');
  await cdp.eval(`document.querySelector('#spage .back')?.click()`);
  await sleep(300);

  // 5. Threads, Search, Watches, Files, Usage, Settings
  for (const [hash, label] of [
    ['threads', 'threads-desktop-dark'],
    ['search', 'search-desktop-dark'],
    ['watches', 'watches-desktop-dark'],
    ['files', 'files-desktop-dark'],
    ['usage', 'usage-desktop-dark'],
    ['settings', 'settings-desktop-dark'],
  ]) {
    await cdp.eval(`location.hash = '#${hash}'`);
    await sleep(450);
    await shot(cdp, label);
  }

  // 6. Theme picker sheet
  await cdp.eval(`(() => {
    const btns = [...document.querySelectorAll('#settings .mopt')];
    btns.find((b) => b.textContent.includes('Theme'))?.click();
  })()`);
  await sleep(350);
  await shot(cdp, 'theme-picker-desktop-dark');
  await cdp.eval(`document.getElementById('scrim')?.click()`);
  await sleep(250);

  // 7. Light mode chat
  await cdp.eval(`location.hash = ''`);
  await sleep(250);
  await setTheme(cdp, 'light');
  await shot(cdp, 'chat-desktop-light');

  // 8. Compact viewport (dark) + open drawer
  await setViewport(cdp, 480, 840);
  await setTheme(cdp, 'dark');
  await shot(cdp, 'chat-compact-dark');
  await cdp.eval(`document.getElementById('drawer-btn')?.click()`);
  await sleep(350);
  await shot(cdp, 'drawer-compact-dark');
} finally {
  cleanup();
}
