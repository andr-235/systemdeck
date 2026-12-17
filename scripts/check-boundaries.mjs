import { readFileSync, readdirSync, statSync } from 'node:fs';
import { dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';

const ROOT = join(import.meta.dirname, '..');
const SRC = join(ROOT, 'src');
const RENDERER_DIR = join(SRC, 'renderer');
const SHARED_DIR = join(SRC, 'shared');
const MAIN_DIR = join(SRC, 'main');
const PRELOAD_DIR = join(SRC, 'preload');
const TAURI_DIR = join(ROOT, 'src-tauri');
const TAURI_SRC_DIR = join(TAURI_DIR, 'src');
const ADAPTER_FILE = join(RENDERER_DIR, 'src', 'applicationApi.ts');
const TS_EXTS = ['.ts', '.tsx', '.js', '.mjs', '.cjs'];

function collectFiles(dir, exts = TS_EXTS) {
  let out = [];
  let entries = [];
  try {
    entries = readdirSync(dir);
  } catch {
    return out;
  }
  for (const entry of entries) {
    const path = join(dir, entry);
    const stats = statSync(path);
    if (stats.isDirectory()) out.push(...collectFiles(path, exts));
    else if (exts.some((ext) => path.endsWith(ext))) out.push(path);
  }
  return out;
}

function readImportSpecifiers(text) {
  const specifiers = [];
  const re = /(?:\bfrom\s+|\bimport\s*\(\s*|\brequire\s*\(\s*|\bimport\s+)['"]([^'"]+)['"]/g;
  let match;
  while ((match = re.exec(text)) !== null) specifiers.push(match[1]);
  return specifiers;
}

function resolveSpecifier(file, specifier) {
  if (specifier.startsWith('@shared/')) return join(SHARED_DIR, specifier.slice('@shared/'.length));
  if (specifier.startsWith('@renderer/')) {
    return join(RENDERER_DIR, 'src', specifier.slice('@renderer/'.length));
  }
  if (specifier.startsWith('.')) return resolve(dirname(file), specifier);
  return null;
}

function isInside(dir, path) {
  const rel = relative(dir, path);
  return rel === '' || (!rel.startsWith('..') && !rel.startsWith(sep) && !isAbsolute(rel));
}

function isForbiddenPackage(specifier, patterns) {
  return patterns.some((pattern) =>
    pattern.endsWith('/*')
      ? specifier === pattern.slice(0, -2) || specifier.startsWith(pattern.slice(0, -1))
      : specifier === pattern
  );
}

function fail(message) {
  console.error(`[check:boundaries] ${message}`);
}

let errors = 0;

const rendererForbidden = [
  '@tauri-apps/*',
  'electron',
  'electron/*',
  'node:*',
  '@electron-toolkit/*',
];

// 1. Renderer (except Application API Adapter) may import only Shared and its own modules.
for (const file of collectFiles(RENDERER_DIR)) {
  if (resolve(file) === resolve(ADAPTER_FILE)) continue;
  const text = readFileSync(file, 'utf8');
  for (const specifier of readImportSpecifiers(text)) {
    const rel = relative(ROOT, file).replaceAll('\\', '/');
    if (isForbiddenPackage(specifier, rendererForbidden)) {
      fail(
        `${rel}: forbidden import '${specifier}' (Renderer -/-> Tauri/Electron/Node/Electron toolkit)`
      );
      errors++;
      continue;
    }
    const resolved = resolveSpecifier(file, specifier);
    if (resolved !== null && !isInside(RENDERER_DIR, resolved) && !isInside(SHARED_DIR, resolved)) {
      fail(`${rel}: import '${specifier}' escapes Renderer/Shared layers`);
      errors++;
    } else if (specifier.startsWith('src/') || specifier.includes('src-tauri')) {
      fail(`${rel}: forbidden layer import '${specifier}'`);
      errors++;
    }
  }
}

// 2. Application API Adapter may import only @tauri-apps/api/* and @shared/*.
if (!collectFiles(RENDERER_DIR).some((file) => resolve(file) === resolve(ADAPTER_FILE))) {
  fail('Application API Adapter missing: src/renderer/src/applicationApi.ts');
  errors++;
} else {
  const adapterText = readFileSync(ADAPTER_FILE, 'utf8');
  for (const specifier of readImportSpecifiers(adapterText)) {
    const allowed =
      specifier === '@tauri-apps/api' ||
      specifier.startsWith('@tauri-apps/api/') ||
      specifier.startsWith('@shared/');
    if (!allowed) {
      fail(
        `src/renderer/src/applicationApi.ts: import '${specifier}' is not allowed (only @tauri-apps/api/* and @shared/*)`
      );
      errors++;
    }
  }
}

// 3. Shared must not import Tauri/Electron/Node or other layers.
const sharedForbidden = [
  '@tauri-apps/*',
  'electron',
  'electron/*',
  'node:*',
  '@electron-toolkit/*',
];

for (const file of collectFiles(SHARED_DIR)) {
  const text = readFileSync(file, 'utf8');
  const rel = relative(ROOT, file).replaceAll('\\', '/');
  for (const specifier of readImportSpecifiers(text)) {
    if (isForbiddenPackage(specifier, sharedForbidden)) {
      fail(`${rel}: Shared must not import Tauri/Electron/Node ('${specifier}')`);
      errors++;
      continue;
    }
    const resolved = resolveSpecifier(file, specifier);
    if (resolved !== null && !isInside(SHARED_DIR, resolved)) {
      fail(`${rel}: Shared import '${specifier}' escapes Shared layer`);
      errors++;
    } else if (specifier.startsWith('@renderer/') || specifier.startsWith('src/')) {
      fail(`${rel}: Shared must not import other layers ('${specifier}')`);
      errors++;
    }
  }
}

// 4. Electron legacy rules: Preload is the only place using contextBridge (until Electron removal).
const preloadFiles = collectFiles(PRELOAD_DIR);
if (preloadFiles.length > 0) {
  const preloadHasBridge = preloadFiles.some((file) =>
    readFileSync(file, 'utf8').includes('contextBridge')
  );
  if (!preloadHasBridge) {
    fail('Preload must expose window.api via contextBridge (src/preload/index.ts)');
    errors++;
  }
}
for (const layer of [MAIN_DIR, RENDERER_DIR, SHARED_DIR]) {
  for (const file of collectFiles(layer)) {
    if (readFileSync(file, 'utf8').includes('contextBridge')) {
      fail(
        `${relative(ROOT, file).replaceAll('\\', '/')}: contextBridge is allowed only in src/preload`
      );
      errors++;
    }
  }
}

for (const layer of [MAIN_DIR, PRELOAD_DIR]) {
  for (const file of collectFiles(layer)) {
    const text = readFileSync(file, 'utf8');
    const rel = relative(ROOT, file).replaceAll('\\', '/');
    for (const specifier of readImportSpecifiers(text)) {
      if (isForbiddenPackage(specifier, ['@tauri-apps/*'])) {
        fail(`${rel}: legacy Electron layer must not import Tauri ('${specifier}')`);
        errors++;
      }
    }
  }
}

// 5. Rust: ipc/ is the only place for #[tauri::command]; pure modules do not depend on tauri.
const rustFiles = collectFiles(TAURI_SRC_DIR, ['.rs']);
if (rustFiles.length === 0) {
  fail('Rust core missing: src-tauri/src/*.rs');
  errors++;
}
for (const file of rustFiles) {
  const text = readFileSync(file, 'utf8');
  const rel = relative(TAURI_SRC_DIR, file).replaceAll('\\', '/');
  const inIpc = rel.startsWith('ipc/');
  const runtimeWiring = rel === 'lib.rs' || rel === 'main.rs';
  if (!inIpc && /#\[\s*tauri::command/.test(text)) {
    fail(`${rel}: #[tauri::command] is allowed only in src-tauri/src/ipc/`);
    errors++;
  }
  if (!inIpc && !runtimeWiring) {
    if (
      /\btauri::/.test(text) ||
      /\buse\s+tauri\b/.test(text) ||
      /\bextern\s+crate\s+tauri\b/.test(text)
    ) {
      fail(`${rel}: pure Rust module must not depend on the tauri crate`);
      errors++;
    }
  }
}

// 6. Storage core: ADR 0019 forbids FileType::is_symlink, file_type() and canonicalize
// in production code (any reparse point is detected via raw FILE_ATTRIBUTE_REPARSE_POINT).
const storageDir = join(TAURI_SRC_DIR, 'storage');
for (const file of collectFiles(storageDir, ['.rs'])) {
  const production = readFileSync(file, 'utf8').split('#[cfg(test)]')[0];
  const rel = relative(ROOT, file).replaceAll('\\', '/');
  for (const forbidden of ['file_type(', 'is_symlink(', 'canonicalize(']) {
    if (production.includes(forbidden)) {
      fail(`${rel}: ADR 0019 forbids '${forbidden}' in storage core`);
      errors++;
    }
  }
}

if (errors > 0) {
  console.error(`[check:boundaries] FAILED with ${errors} violation(s)`);
  process.exit(1);
} else {
  console.log('[check:boundaries] OK — allowed dependency directions respected');
}
