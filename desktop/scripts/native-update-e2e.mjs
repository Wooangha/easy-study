#!/usr/bin/env node
// End-to-end test of the native app's updater (native/app/src/updates.rs, crates/es-update) on this computer, with a
// THROWAWAY key and an endpoint on 127.0.0.1. Two release builds (identifier dev.easystudy.desktop.e2e, so their own
// folders; ES_UPDATER_ENDPOINT / ES_UPDATER_PUBKEY at build time: the shipped app has no runtime override), packaged
// by xtask with placeholder resources (the update never starts the server); the newer one is packed and signed as the
// release workflow does and served with latest.json (update-e2e.mjs). The older one, run with
// EASY_STUDY_DESKTOP_SMOKE=update, checks, downloads, verifies, installs and starts the new copy, which reports in
// shell.log. Then the same file signed by another throwaway key is refused and the app stays as it was.
// --from-tauri: the older one is the Tauri app (build.mjs with update-e2e.mjs's config overlay, the same identifier),
// whose updater installs the native app — the switch release's path; the native copy reads the updatedFrom the
// Tauri app wrote.
//   macOS: the .app.tar.gz. Linux: the AppImage, run with APPIMAGE_EXTRACT_AND_RUN=1 (no FUSE; xvfb-run in CI).
//   Windows: the NSIS installer, installed silently into the work folder first (/S /D=…); the update runs it as the
//   app does and it starts the new version (/R: nsis_tauri_utils::RunAsUser). On an elevated runner (CI) RunAsUser
//   starts it with explorer's token and the user profile's environment, without this test's variables: that copy
//   runs without =update, in the default folders. So when no verdict comes, the test waits for the installer, ends
//   that copy and starts the installed program itself in the test's folders, where the update wrote updatedFrom.
//   It leaves the installer's uninstall entry and shortcuts: CI only.
//   node desktop/scripts/native-update-e2e.mjs [--from-tauri] [--target <triple>] [--port 8778] [--work <dir>]
//     [--keep] [--appimage-runtime <file>] (Linux)
import { spawn, spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DESKTOP_DIR, arg, hostTarget } from './targets.mjs';
import { e2eConfig, packApp, serveDir, signE2e, writeLatest } from './update-e2e.mjs';

const NATIVE_DIR = path.join(DESKTOP_DIR, 'native');
const IDENTIFIER = 'dev.easystudy.desktop.e2e';
const TAURI_CLI = path.join(DESKTOP_DIR, 'node_modules', '@tauri-apps', 'cli', 'tauri.js');
const mac = process.platform === 'darwin';
const linux = process.platform === 'linux';
const win = process.platform === 'win32';
const EXE = win ? 'easy-study.exe' : 'easy-study';
/** The bundle each OS updates from: xtask's / build.mjs's type, its folder under bundle/, the file's ending. */
const KIND = mac ? { types: 'app', dir: 'macos', ext: '.app' } : win ? { types: 'nsis', dir: 'nsis', ext: '-setup.exe' } : { types: 'appimage', dir: 'appimage', ext: '.AppImage' };

const sha256 = (file) => crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');

function run(cmd, args, opts = {}) {
  console.log(`$ ${cmd} ${args.join(' ')}`);
  const r = spawnSync(cmd, args, { stdio: 'inherit', ...opts });
  if (r.status !== 0) throw new Error(`${cmd} ${args[0]} failed (${r.status ?? r.signal})`);
}

/** A throwaway key pair: <file> and <file>.pub. */
function newKey(file) {
  run(process.execPath, [TAURI_CLI, 'signer', 'generate', '--ci', '-p', '', '-w', file], { stdio: ['ignore', 'ignore', 'inherit'] });
  return fs.readFileSync(`${file}.pub`, 'utf8').trim();
}

/** Builds and packages `version`; returns the bundle (.app or .AppImage). */
function build({ version, pubkey, endpoint, target, work, runtime }) {
  const env = { ...process.env, ES_VERSION: version, ES_IDENTIFIER: IDENTIFIER, ES_UPDATER_ENDPOINT: endpoint, ES_UPDATER_PUBKEY: pubkey };
  const targetArgs = target ? ['--target', target] : [];
  run('cargo', ['build', '--release', '-p', 'easy-study', ...targetArgs], { cwd: NATIVE_DIR, env });
  const exe = path.join(NATIVE_DIR, 'target', ...(target ? [target] : []), 'release', EXE);
  const binDir = path.join(work, version);
  fs.mkdirSync(binDir, { recursive: true });
  fs.copyFileSync(exe, path.join(binDir, EXE));
  fs.chmodSync(path.join(binDir, EXE), 0o755);
  const extra = linux ? ['--appimage-runtime', runtime] : [];
  run('cargo', ['run', '-q', '--release', '-p', 'xtask', '--', 'package', '--bin-dir', binDir, '--version', version, '--identifier', IDENTIFIER, '--types', KIND.types, '--resources', placeholders(work, target), ...targetArgs, ...extra], { cwd: NATIVE_DIR });
  const dir = path.join(binDir, 'bundle', KIND.dir);
  const found = fs.readdirSync(dir).filter((n) => n.endsWith(KIND.ext));
  if (found.length !== 1) throw new Error(`${dir}: expected one bundle, found ${found.join(', ') || 'none'}`);
  return path.join(dir, found[0]);
}

/** The Tauri app of `version` (update-e2e.mjs's overlay: the e2e identifier, the key, this endpoint); returns its bundle. */
function buildTauri({ version, pubkey, port, target, work }) {
  const overlay = path.join(work, `tauri-${version}.json`);
  fs.writeFileSync(overlay, `${JSON.stringify(e2eConfig({ version, pubkey, port }), null, 2)}\n`);
  const triple = target ?? hostTarget();
  run(process.execPath, [path.join(DESKTOP_DIR, 'scripts', 'build.mjs'), '--target', triple, '--bundles', KIND.types, '--skip-prepare', '--tauri-config', overlay]);
  const dir = path.join(DESKTOP_DIR, 'src-tauri', 'target', triple, 'release', 'bundle', KIND.dir);
  const file = mac ? 'easy-study.app' : fs.readdirSync(dir).find((n) => n.includes(`_${version}_`) && n.endsWith(KIND.ext));
  if (!file || !fs.existsSync(path.join(dir, file))) throw new Error(`${dir}: no bundle of ${version}`);
  return path.join(dir, file);
}

/** Resources with a file in each folder the bundler asks for (and Linux's es-* programs as stubs). */
function placeholders(work, target) {
  const dir = path.join(work, 'resources');
  for (const name of ['node', 'server', 'whisper', 'ffmpeg']) {
    fs.mkdirSync(path.join(dir, name), { recursive: true });
    fs.writeFileSync(path.join(dir, name, 'README.txt'), 'native-update-e2e placeholder\n');
  }
  if (linux) {
    const triple = target ?? spawnSync('rustc', ['-vV'], { encoding: 'utf8' }).stdout.match(/^host: (.+)$/m)[1];
    fs.mkdirSync(path.join(dir, 'bin'), { recursive: true });
    for (const name of ['es-node', 'es-whisper', 'es-ffmpeg']) {
      const file = path.join(dir, 'bin', `${name}-${triple}`);
      fs.writeFileSync(file, '#!/bin/sh\nexit 1\n');
      fs.chmodSync(file, 0o755);
    }
  }
  return dir;
}

function copy(from, to) {
  fs.rmSync(to, { recursive: true, force: true });
  if (mac) run('ditto', [from, to]);
  else {
    fs.copyFileSync(from, to);
    fs.chmodSync(to, 0o755);
  }
}

/** Puts `bundle` where `installed` is: the .app, the AppImage file, or (Windows) the installer run into that folder. */
function install(bundle, installed) {
  if (!win) return copy(bundle, installed);
  // NSIS reads /D= raw, as the last argument and unquoted.
  const r = spawnSync(`"${bundle}" /S /D=${installed}`, { shell: true, stdio: 'inherit', windowsVerbatimArguments: true });
  if (r.status !== 0) throw new Error(`the installer of ${path.basename(bundle)} failed (${r.status})`);
}

const uninstallerTime = (installed) => fs.statSync(path.join(installed, 'uninstall.exe'), { throwIfNoEntry: false })?.mtimeMs ?? null;

const exeOf = (installed) => (mac ? path.join(installed, 'Contents', 'MacOS', EXE) : win ? path.join(installed, EXE) : installed);

/** What is installed: the .app's version, the AppImage's (by its digest), Windows: the program's digest. */
function installedVersion(installed, versions) {
  if (mac) return spawnSync('plutil', ['-extract', 'CFBundleShortVersionString', 'raw', path.join(installed, 'Contents', 'Info.plist')], { encoding: 'utf8' }).stdout.trim();
  const sum = sha256(exeOf(installed));
  if (win) return sum.slice(0, 16);
  return Object.keys(versions).find((v) => versions[v] === sum) ?? `unknown (${sum.slice(0, 12)})`;
}

/** Runs the installed copy in =update mode; returns its exit code, its output and the verdict the copy it started wrote. */
async function runUpdate({ installed, home, expectRelaunch, fresh = true }) {
  if (fresh) {
    fs.rmSync(home, { recursive: true, force: true });
    fs.mkdirSync(path.join(home, 'config'), { recursive: true });
    fs.writeFileSync(path.join(home, 'config', 'desktop.json'), '{"port":5391}\n');
  }
  const exe = exeOf(installed);
  const env = { ...process.env, EASY_STUDY_DESKTOP_SMOKE: 'update', EASY_STUDY_DESKTOP_HOME: home, EASY_STUDY_DESKTOP_SMOKE_TIMEOUT: '180' };
  if (linux) env.APPIMAGE_EXTRACT_AND_RUN = '1';
  const child = spawn(exe, [], { env, stdio: ['ignore', 'pipe', 'pipe'] });
  let out = '';
  child.stdout.on('data', (d) => (out += d));
  child.stderr.on('data', (d) => (out += d));
  const code = await new Promise((resolve) => child.on('exit', (c, s) => resolve(c ?? s)));
  const log = path.join(home, 'logs', 'shell.log');
  const find = () => (fs.existsSync(log) ? fs.readFileSync(log, 'utf8').split('\n') : []).find((l) => /smoke: (ok: updated|FAIL)/.test(l)) ?? null;
  let verdict = find();
  const until = Date.now() + 120_000;
  while (expectRelaunch && !verdict && Date.now() < until) {
    await new Promise((r) => setTimeout(r, 500));
    verdict = find();
  }
  return { code, out, verdict, log: fs.existsSync(log) ? fs.readFileSync(log, 'utf8') : '' };
}

/**
 * Windows, after a run without a verdict: waits until the installer has replaced the program and written its
 * uninstaller, then ends the copies of the installed program that run (the one the installer started).
 */
async function settleInstaller(installed, before) {
  const exe = exeOf(installed);
  const until = Date.now() + 120_000;
  // NSIS keeps the packed program's own time: the uninstaller, written after the files, says the install is done.
  const changed = () => fs.existsSync(exe) && sha256(exe).slice(0, 16) !== before.program && uninstallerTime(installed) !== before.uninstaller;
  while (!changed() && Date.now() < until) await new Promise((r) => setTimeout(r, 1000));
  if (!changed()) return false;
  // .onInstSuccess runs after the files: give it time to start the app, then end that copy.
  await new Promise((r) => setTimeout(r, 8000));
  const ps = `Get-Process -Name easy-study -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq '${exe.replace(/'/g, "''")}' } | ForEach-Object { Write-Output "ending pid $($_.Id)"; Stop-Process -Id $_.Id -Force }`;
  run('powershell', ['-NoProfile', '-Command', ps]);
  await new Promise((r) => setTimeout(r, 2000));
  return true;
}

async function main() {
  const port = Number(arg('port', '8778'));
  const target = typeof arg('target') === 'string' ? arg('target') : undefined;
  const runtime = linux ? path.resolve(String(arg('appimage-runtime', ''))) : undefined;
  if (linux && !fs.existsSync(runtime)) throw new Error('--appimage-runtime <file> is required on Linux');
  // The real path: macOS's temp folder is under /var, a link to /private/var, and the Tauri updater (--from-tauri)
  // refuses to update an app whose path has a link in it.
  const work = fs.realpathSync(typeof arg('work') === 'string' ? path.resolve(arg('work')) : fs.mkdtempSync(path.join(os.tmpdir(), 'es-native-e2e-')));
  fs.mkdirSync(work, { recursive: true });
  const base = JSON.parse(fs.readFileSync(path.join(DESKTOP_DIR, 'package.json'), 'utf8')).version;
  const [older, newer] = [`${base}-e2e.1`, `${base}-e2e.2`];
  const endpoint = `http://127.0.0.1:${port}/latest.json`;
  let server;
  try {
    const key = path.join(work, 'e2e.key');
    const pubkey = newKey(key);
    const fromTauri = arg('from-tauri') === true;
    const oldBundle = fromTauri ? buildTauri({ version: older, pubkey, port, target, work }) : build({ version: older, pubkey, endpoint, target, work, runtime });
    const newBundle = build({ version: newer, pubkey, endpoint, target, work, runtime });

    const srv = path.join(work, 'srv');
    fs.mkdirSync(srv, { recursive: true });
    let file;
    if (mac) {
      const named = path.join(work, 'pack', 'easy-study.app');
      copy(newBundle, named);
      file = await packApp({ app: named, version: newer, outDir: srv });
    } else if (win) {
      file = path.join(srv, `easy-study_${newer}_x64-setup.exe`);
      fs.copyFileSync(newBundle, file);
    } else {
      const arch = /aarch64|arm64/.test(target ?? process.arch) ? 'aarch64' : 'amd64';
      file = path.join(srv, `easy-study_${newer}_${arch}.AppImage`);
      fs.copyFileSync(newBundle, file);
    }
    await signE2e({ key, version: newer, file });
    writeLatest({ dir: srv, version: newer, port });
    server = await serveDir(srv, port, (line) => console.log(`  srv ${line}`));
    const sums = linux ? Object.fromEntries([[older, oldBundle], [newer, newBundle]].map(([v, f]) => [v, sha256(f)])) : {};

    const installed = path.join(work, 'installed', mac ? 'easy-study.app' : win ? 'easy-study' : 'easy-study.AppImage');
    fs.mkdirSync(path.dirname(installed), { recursive: true });
    const failures = [];

    // 1. The update installs and the new copy says so.
    install(oldBundle, installed);
    const before = installedVersion(installed, sums);
    const uninstallerBefore = win ? uninstallerTime(installed) : null;
    let ok = await runUpdate({ installed, home: path.join(work, 'home'), expectRelaunch: true });
    if (win && !ok.verdict) {
      console.log('update: no verdict from the copy the installer started (an elevated runner starts it without the test\'s environment)');
      if (await settleInstaller(installed, { program: before, uninstaller: uninstallerBefore })) {
        const again = await runUpdate({ installed, home: path.join(work, 'home'), expectRelaunch: false, fresh: false });
        console.log(`update: the installed program started by the test: exit ${again.code}`);
        ok = { ...ok, verdict: again.verdict, log: again.log, out: `${ok.out}\n--- started by the test ---\n${again.out}` };
      } else console.log('update: the installer did not replace the program within 2 minutes');
    }
    const now = installedVersion(installed, sums);
    console.log(`update: first copy exit ${ok.code}; ${ok.verdict ?? 'no verdict from the new copy'}; installed ${now} (was ${before})`);
    // Windows: the installer may end the first copy itself (it closes a running app before it replaces it).
    if (ok.code !== 0 && !win) failures.push(`the first copy exited ${ok.code}`);
    if (!ok.verdict?.includes(`ok: updated from ${older} to ${newer}`)) failures.push(`the new copy did not report the update (${ok.verdict ?? 'nothing'})`);
    if (win ? now === before : now !== newer) failures.push(`installed ${now}, expected ${win ? 'another program' : newer}`);
    if (failures.length) console.log(ok.out, '\n--- shell.log ---\n', ok.log);

    // 2. Another key's signature: refused, nothing installed.
    const other = path.join(work, 'other.key');
    newKey(other);
    await signE2e({ key: other, version: newer, file });
    writeLatest({ dir: srv, version: newer, port });
    install(oldBundle, installed);
    const reinstalled = installedVersion(installed, sums);
    const bad = await runUpdate({ installed, home: path.join(work, 'home-bad'), expectRelaunch: false });
    const still = installedVersion(installed, sums);
    const said = bad.verdict ?? '';
    console.log(`wrong key: exit ${bad.code}; ${said}; installed ${still}`);
    if (bad.code !== 4) failures.push(`a wrong signature: exit ${bad.code}, expected 4`);
    if (!/서명|signature/.test(said)) failures.push(`a wrong signature: not refused for its signature (${said})`);
    if (still !== reinstalled) failures.push(`a wrong signature: installed ${still}, expected ${reinstalled}`);
    if (bad.code !== 4) console.log(bad.out, '\n--- shell.log ---\n', bad.log);

    if (failures.length) throw new Error(failures.join('; '));
    console.log('native-update-e2e: ok');
  } finally {
    server?.close();
    if (arg('keep') === true) console.log(`kept ${work}`);
    else fs.rmSync(work, { recursive: true, force: true });
  }
}

main().catch((e) => {
  console.error(`native-update-e2e: ${e.message}`);
  process.exit(1);
});
