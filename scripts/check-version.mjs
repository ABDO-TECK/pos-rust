import fs from 'node:fs';
import path from 'node:path';

const root = path.resolve(import.meta.dirname, '..');

function readText(relPath) {
  return fs.readFileSync(path.join(root, relPath), 'utf8').trim();
}

function readJsonVersion(relPath) {
  const data = JSON.parse(readText(relPath));
  return data.version;
}

function readCargoWorkspaceVersion(relPath) {
  const content = readText(relPath);
  const match = content.match(/^\[workspace\.package\][\s\S]*?^version\s*=\s*"([^"]+)"/m);
  if (!match) {
    throw new Error(`Could not find [workspace.package] version in ${relPath}`);
  }
  return match[1];
}

const canonical = readText('VERSION');
const checks = [
  ['VERSION', canonical],
  ['package.json', readJsonVersion('package.json')],
  ['frontend/package.json', readJsonVersion('frontend/package.json')],
  ['Cargo.toml', readCargoWorkspaceVersion('Cargo.toml')],
  ['src-tauri/tauri.conf.json', readJsonVersion('src-tauri/tauri.conf.json')],
];

let failed = false;
for (const [file, version] of checks) {
  if (version !== canonical) {
    console.error(`Version mismatch in ${file}: expected "${canonical}", found "${version}"`);
    failed = true;
  } else {
    console.log(`OK ${file}: ${version}`);
  }
}

if (failed) {
  process.exit(1);
}

console.log(`All manifests match canonical version ${canonical}`);
