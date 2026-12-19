// Usage: npm run bump -- 0.2.0
// Writes the version to package.json, package-lock.json, src-tauri/Cargo.toml,
// src-tauri/Cargo.lock and src-tauri/tauri.conf.json, so that the release
// workflow's version check passes and `cargo --locked` builds keep working.
// Only the version lines change; the rest of each file is left as it is.
import { readFileSync, writeFileSync } from 'node:fs';

const version = process.argv[2];
if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version ?? '')) {
  console.error('Usage: npm run bump -- <major.minor.patch>');
  process.exit(1);
}

// Replace the version captured by `re` (group 1 = prefix) in the first `count` matches.
function bump(path, re, count = 1) {
  const text = readFileSync(path, 'utf8');
  let n = 0;
  const out = text.replace(new RegExp(re.source, re.flags.includes('g') ? re.flags : re.flags + 'g'),
    (m, prefix) => (n++ < count ? `${prefix}"${version}"` : m));
  if (n < count) throw new Error(`${path}: expected ${count} version field(s), found ${n}`);
  writeFileSync(path, out);
  console.log(`  ${path}`);
}

console.log(`Setting version ${version}:`);
const JSON_VERSION = /^(\s*"version":\s*)"[^"]*"/m;
bump('package.json', JSON_VERSION);
bump('package-lock.json', JSON_VERSION, 2); // top level + packages[""]
bump('src-tauri/tauri.conf.json', JSON_VERSION);
bump('src-tauri/Cargo.toml', /^(version\s*=\s*)"[^"]*"/m);
bump('src-tauri/Cargo.lock', /(name = "pc-manager"\r?\nversion = )"[^"]*"/);

console.log(`\nNext:\n  git commit -am "Release v${version}"\n  git tag v${version}\n  git push origin main v${version}`);
