/**
 * Real-Tauri smoke test: builds the debug binary without bundle, launches it with
 * SYSTEMDECK_SMOKE=1/SYSTEMDECK_SMOKE_RESULT, and validates the JSON result written
 * by the Rust `smoke_report` command after probing window.api inside the WebView.
 */
import { spawn, spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const root = join(import.meta.dirname, '..');
const tauriCli = join(root, 'node_modules', '@tauri-apps', 'cli', 'tauri.js');
const TIMEOUT_MS = 60000;

function fail(message) {
  console.error(`SMOKE: FAIL — ${message}`);
  process.exit(1);
}

if (!existsSync(tauriCli)) {
  fail(`Tauri CLI not found at ${tauriCli}; run npm install first`);
}

const build = spawnSync(process.execPath, [tauriCli, 'build', '--debug', '--no-bundle'], {
  cwd: root,
  stdio: 'inherit',
  env: process.env,
});
if (build.error) fail(`build failed to start: ${build.error.message}`);
if (build.status !== 0) fail(`build failed with exit code ${build.status}`);

const candidates = [
  join(root, 'src-tauri', 'target', 'debug', 'SystemDeck.exe'),
  join(root, 'src-tauri', 'target', 'debug', 'systemdeck.exe'),
];
const exePath = candidates.find((candidate) => existsSync(candidate));
if (!exePath) {
  fail(`built binary not found (looked for ${candidates.join(', ')})`);
}

const tempDir = mkdtempSync(join(tmpdir(), 'systemdeck-smoke-'));
const resultPath = join(tempDir, 'result.json');
const cleanup = () => {
  try {
    rmSync(tempDir, { recursive: true, force: true });
  } catch {
    // ignore cleanup errors
  }
};

const child = spawn(exePath, [], {
  cwd: root,
  env: {
    ...process.env,
    SYSTEMDECK_SMOKE: '1',
    SYSTEMDECK_SMOKE_RESULT: resultPath,
  },
  stdio: ['ignore', 'pipe', 'pipe'],
});

let stdout = '';
let stderr = '';
child.stdout.on('data', (chunk) => {
  stdout += chunk;
});
child.stderr.on('data', (chunk) => {
  stderr += chunk;
});

let finished = false;
const timer = setTimeout(() => {
  if (finished) return;
  finished = true;
  try {
    child.kill();
  } catch {
    // ignore kill errors
  }
  cleanup();
  fail(`timeout waiting for app exit (${TIMEOUT_MS / 1000} s)`);
}, TIMEOUT_MS);

child.on('error', (error) => {
  if (finished) return;
  finished = true;
  clearTimeout(timer);
  cleanup();
  fail(`failed to start app: ${error.message}`);
});

child.on('close', (code) => {
  if (finished) return;
  finished = true;
  clearTimeout(timer);
  if (stderr.trim()) process.stderr.write(`${stderr}\n`);
  if (stdout.trim()) process.stdout.write(`${stdout}\n`);

  let result;
  try {
    result = JSON.parse(readFileSync(resultPath, 'utf8'));
  } catch (error) {
    cleanup();
    fail(`result file missing or invalid (exit=${code}): ${error.message}`);
  }
  console.log(JSON.stringify(result, null, 2));

  const ok =
    code === 0 &&
    result !== null &&
    typeof result === 'object' &&
    result.hasApi === true &&
    result.pingOk === true &&
    result.storageOk === true &&
    result.storageGetOk === true &&
    result.storageValidationOk === true &&
    result.storageCancelOk === true &&
    result.systemOk === true &&
    result.cpuOk === true &&
    result.gpuOk === true &&
    result.liveOk === true &&
    result.processOk === true &&
    result.terminateOk === true &&
    result.cleanerOk === true;
  cleanup();
  if (!ok) fail(`required checks failed (exit=${code})`);
  console.log('SMOKE: PASS');
  process.exit(0);
});
