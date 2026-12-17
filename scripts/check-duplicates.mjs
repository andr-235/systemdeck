import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { isAbsolute, join, relative, resolve } from 'node:path';

const ROOT = join(import.meta.dirname, '..');
const DEFAULT_TARGETS = ['src/renderer', 'src/shared'];
const ACTIVE_TARGETS = ['src'];

const BASE_IGNORE = [
  '**/node_modules/**',
  '**/vendor/**',
  '**/.git/**',
  '**/dist/**',
  '**/out/**',
  '**/build/**',
  '**/release/**',
  '**/coverage/**',
  '**/generated/**',
  '**/*.min.js',
  '**/*.min.css',
  '**/*.map',
  '**/*.lock',
];

const TEST_IGNORE = [
  '**/*.test.*',
  '**/*.spec.*',
  '**/__tests__/**',
  '**/tests/**',
  '**/test/**',
  '**/fixtures/**',
];

function fail(message) {
  console.error(`[check:duplicates] ${message}`);
  process.exit(1);
}

function resolveTarget(input) {
  const abs = resolve(ROOT, input);
  const rel = relative(ROOT, abs);
  if (rel === '' || rel.startsWith('..') || isAbsolute(rel)) {
    fail(`target is outside the repository root: ${input}`);
  }
  if (!existsSync(abs)) {
    fail(`target does not exist: ${input}`);
  }
  return rel.replaceAll('\\', '/');
}

let includeAll = false;
let includeTests = false;
const requestedTargets = [];

for (const arg of process.argv.slice(2)) {
  if (arg === '--all') {
    includeAll = true;
  } else if (arg === '--tests' || arg === 'tests') {
    includeTests = true;
  } else if (arg.startsWith('-')) {
    fail(`unknown option: ${arg}`);
  } else {
    requestedTargets.push(arg);
  }
}

const targets =
  requestedTargets.length > 0
    ? requestedTargets.map(resolveTarget)
    : includeAll
      ? ACTIVE_TARGETS
      : DEFAULT_TARGETS;

if (includeAll && requestedTargets.length > 0) {
  fail('--all cannot be combined with explicit targets');
}

const ignore = [...BASE_IGNORE, ...(includeTests ? [] : TEST_IGNORE)].join(',');
const outputDir = mkdtempSync(join(tmpdir(), 'systemdeck-jscpd-'));

try {
  const args = [
    ...targets,
    '--min-lines',
    '8',
    '--min-tokens',
    '60',
    '--ignore-identifiers=consistent',
    '--ignore',
    ignore,
    '--reporters',
    'json',
    '--output',
    outputDir,
    '--no-colors',
    '--no-tips',
  ];
  const command = ['jscpd', ...args.map((arg) => `"${arg}"`)].join(' ');
  const result = spawnSync(command, {
    cwd: ROOT,
    encoding: 'utf8',
    shell: true,
  });
  if (result.error !== undefined) {
    fail(`could not run jscpd: ${result.error.message}`);
  }
  if (result.status !== 0) {
    const details = (result.stderr || result.stdout || '').trim().slice(0, 1000);
    fail(`jscpd exited with code ${result.status}${details ? `: ${details}` : ''}`);
  }

  const reportPath = join(outputDir, 'jscpd-report.json');
  if (!existsSync(reportPath)) {
    fail('jscpd did not produce jscpd-report.json');
  }
  const report = JSON.parse(readFileSync(reportPath, 'utf8'));
  const duplicates = Array.isArray(report.duplicates) ? report.duplicates : [];
  const total = report.statistics?.total ?? {};

  if (duplicates.length === 0) {
    console.log(`[check:duplicates] OK — no clones in ${targets.join(', ')}`);
    process.exitCode = 0;
  } else {
    const lines = total.duplicatedLines ?? duplicates.reduce((sum, d) => sum + (d.lines ?? 0), 0);
    const tokens =
      total.duplicatedTokens ?? duplicates.reduce((sum, d) => sum + (d.tokens ?? 0), 0);
    console.log(
      `[check:duplicates] ${duplicates.length} clone(s), ${lines} duplicated lines, ${tokens} duplicated tokens`
    );
    for (const clone of duplicates) {
      const first = `${clone.firstFile.name}:${clone.firstFile.start}-${clone.firstFile.end}`;
      const second = `${clone.secondFile.name}:${clone.secondFile.start}-${clone.secondFile.end}`;
      console.log(
        `  ${clone.format} ${clone.lines}L/${clone.tokens}T ${first.replaceAll('\\', '/')} <-> ${second.replaceAll('\\', '/')}`
      );
    }
    process.exitCode = 1;
  }
} finally {
  rmSync(outputDir, { recursive: true, force: true });
}
