// Tests for the provider adapters. Never runs the real CLIs or APIs:
// - CLI providers run fake CLIs from tests/fixtures (via CLAUDE_BIN / CODEX_BIN / AGY_BIN),
// - API providers talk to a local mock HTTP server (via ANTHROPIC_BASE_URL / OPENAI_BASE_URL).
// Run: node --test tests/providers.test.ts
import assert from 'node:assert/strict';
import { execFile } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import type { AddressInfo } from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { after, afterEach, before, beforeEach, describe, mock, test } from 'node:test';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { promisify } from 'node:util';
import sharp from 'sharp';
import type { TokenUsage, UsageLimits } from '../shared/types.ts';
import { inlinePathFor } from '../server/assets.ts';
import type { Part, Provider, ProviderRunInput, ProviderRunResult } from '../server/providers/types.ts';
import { ProviderError, providerErrorKind } from '../server/providers/types.ts';
import {
  CLAUDE_BIN_SPEC,
  CLAUDE_CHILD_ENV_DEFAULTS,
  CLAUDE_EFFORTS,
  CLAUDE_TOOLS,
  claudeArgs,
  claudeCodeProvider,
  claudeEnv,
  claudeInstallHint,
  classifyClaudeFailure,
  toolStatus,
} from '../server/providers/claudeCode.ts';
import { findCodexRollout, uuidV7Time } from '../server/providers/codexRollout.ts';
import {
  AGY_BIN_SPEC,
  AGY_DENIED_ACTIONS,
  AgyStreamState,
  agyArgs,
  agyInstallHint,
  agyLoginStatus,
  agyModels,
  agyPrompt,
  agyProvider,
  agyToolStatus,
  classifyAgyFailure,
  clearAgyModelsCache,
  doneRemainder,
  parseAgyModels,
} from '../server/providers/agy.ts';
import {
  CODEX_BIN_SPEC,
  CODEX_DISABLED_INTEGRATIONS,
  CODEX_DISABLED_TOOLS,
  CODEX_PERMISSION_PROFILE,
  CodexStreamState,
  classifyCodexFailure,
  confinementHint,
  codexArgs,
  codexConfinementEnabled,
  codexExecutable,
  codexInstallHint,
  codexMcpServerNames,
  codexPrompt,
  codexProvider,
  codexReadRootsToml,
  tomlString,
} from '../server/providers/codex.ts';
import {
  AnthropicStreamState,
  MAX_REQUEST_BYTES,
  anthropicApiProvider,
  anthropicContextWindow,
  buildAnthropicRequest,
  checkAnthropicRequest,
  classifyAnthropicError,
  estimateAnthropicInputTokens,
} from '../server/providers/anthropicApi.ts';
import {
  CODEX_CATALOG_TTL_MS,
  clearCodexCatalogCache,
  codexCatalog,
  codexConfigModel,
  codexModelChoices,
  loadCodexCatalog,
  parseCodexCatalog,
} from '../server/providers/codexCatalog.ts';
import type { CodexCatalogModel } from '../server/providers/codexCatalog.ts';
import { buildOpenAIRequest, classifyOpenAIError, openaiApiProvider } from '../server/providers/openaiApi.ts';
import { clearProviderInfoCache, getProvider, listProviders, providerInfos } from '../server/providers/index.ts';
import {
  INLINE_IMAGE_MAX_BYTES,
  INLINE_IMAGE_MAX_EDGE,
  JsonlParser,
  clearInlineImageCache,
  loadInlineImage,
  cliCommand,
  resolveBin,
  runJsonlProcess,
  stopProcess,
  taskkillPath,
} from '../server/providers/proc.ts';
import type { ExecFileLike } from '../server/providers/proc.ts';

const execFileAsync = promisify(execFile);

const FIXTURES = path.join(path.dirname(fileURLToPath(import.meta.url)), 'fixtures');
const FAKE_CLAUDE = path.join(FIXTURES, 'fake-claude.mjs');
const FAKE_CODEX = path.join(FIXTURES, 'fake-codex.mjs');
const FAKE_AGY = path.join(FIXTURES, 'fake-agy.mjs');
fs.chmodSync(FAKE_CLAUDE, 0o755);
fs.chmodSync(FAKE_CODEX, 0o755);
fs.chmodSync(FAKE_AGY, 0o755);

/**
 * Tests that execute the fake CLIs (or rely on POSIX symlinks and exec bits). The providers spawn the CLI
 * without a shell, and Windows cannot start a .mjs script that way (it only runs .exe / .com files).
 */
const FAKE_CLI = {
  skip: process.platform === 'win32' ? 'the fake CLIs are .mjs scripts, which Windows cannot spawn without a shell' : false,
};

// A 1x1 PNG (slide) and a small red PNG (overview sheet), created in `before`.
const PNG = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==',
  'base64',
);
let SHEET_PNG = Buffer.alloc(0);
before(async () => {
  SHEET_PNG = await sharp({ create: { width: 8, height: 6, channels: 3, background: '#ff0000' } }).png().toBuffer();
});

/** How an image file is embedded by the adapters that send images inline (JPEG, see loadInlineImage). */
async function inline(file: string): Promise<{ type: 'base64'; media_type: string; data: string }> {
  const image = await loadInlineImage(file);
  return { type: 'base64', media_type: image.mediaType, data: image.data };
}

/** The hardening overrides every codex call carries (no MCP servers configured in the test CODEX_HOME). */
const CODEX_HARDENING = ['-c', 'notify=[]', ...CODEX_DISABLED_INTEGRATIONS.flatMap((f) => ['-c', `features.${f}=false`])];
/** Overrides every codex call carries whether or not reads are confined. */
const CODEX_NO_ESCALATION = ['-c', 'approval_policy="never"', '-c', 'approvals_reviewer="user"', '-c', 'project_root_markers=[]'];

/** The -c overrides that confine a codex call's reads to `dirs` (see the top of server/providers/codex.ts). */
function codexConfined(...dirs: string[]): string[] {
  const table = [':minimal', ...dirs].map((dir) => `"${dir}"="read"`).join(',');
  return [
    '-c',
    'sandbox_mode="read-only"',
    '-c',
    `default_permissions="${CODEX_PERMISSION_PROFILE}"`,
    '-c',
    `permissions.${CODEX_PERMISSION_PROFILE}.filesystem={${table}}`,
    ...CODEX_NO_ESCALATION,
  ];
}

const ENV_KEYS = [
  'CLAUDE_BIN',
  'CODEX_BIN',
  'AGY_BIN',
  'FAKE_AGY_LOGIN',
  'FAKE_AGY_MODELS',
  'FAKE_AGY_MODELS_LOG',
  'AGY_ADC_AUTH',
  'GEMINI_API_KEY',
  'FAKE_CLI_MODE',
  'FAKE_CLI_RECORD',
  'FAKE_CODEX_CATALOG',
  'FAKE_CODEX_CATALOG_LOG',
  'FAKE_CODEX_ROLLOUT',
  'FAKE_CODEX_RATE_LIMITS',
  'FAKE_CLAUDE_RATE_LIMIT',
  'CLAUDECODE',
  'ANTHROPIC_API_KEY',
  'ANTHROPIC_AUTH_TOKEN',
  'ANTHROPIC_BASE_URL',
  'OPENAI_API_KEY',
  'OPENAI_BASE_URL',
  'OPENAI_MODEL',
  'EASY_STUDY_ANTHROPIC_MODEL',
  'EASY_STUDY_ANTHROPIC_FALLBACKS',
  'EASY_STUDY_CLAUDE_USE_API_KEY',
  'EASY_STUDY_CODEX_CONFINE',
  'CODEX_HOME',
  'CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC',
  'ENABLE_CLAUDEAI_MCP_SERVERS',
  'MIMALLOC_PURGE_DELAY',
  'EASY_STUDY_PASSWORD',
  'EASY_STUDY_TLS_KEY',
  'EASY_STUDY_TLS_CERT',
];

/** The server's secrets (remote mode, DESIGN §16), set while a CLI runs: none of them may reach it. */
function setServerSecrets(): void {
  process.env.EASY_STUDY_PASSWORD = 'secret-access-password';
  process.env.EASY_STUDY_TLS_KEY = '/etc/easy-study/server.key';
  process.env.EASY_STUDY_TLS_CERT = '/etc/easy-study/server.crt';
}

function assertNoServerSecrets(env: Record<string, string | null> | undefined): void {
  assert.ok(env, 'the fake CLI recorded its environment');
  assert.equal(env.EASY_STUDY_PASSWORD, null, 'the access password stays in the server');
  assert.equal(env.EASY_STUDY_TLS_KEY, null);
  assert.equal(env.EASY_STUDY_TLS_CERT, null);
}
let savedEnv: Record<string, string | undefined> = {};
let workDir = '';
let recordFile = '';
let sheetPng = '';
let slidePng = '';

beforeEach(() => {
  savedEnv = Object.fromEntries(ENV_KEYS.map((k) => [k, process.env[k]]));
  for (const k of ENV_KEYS) delete process.env[k];
  // realpath: the fake CLI reports process.cwd() (e.g. /private/var/... on macOS).
  workDir = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'easy-study-providers-')));
  fs.mkdirSync(path.join(workDir, 'slides'));
  fs.mkdirSync(path.join(workDir, 'sheets'));
  slidePng = path.join(workDir, 'slides', '003.png');
  sheetPng = path.join(workDir, 'sheets', 'sheet-01.png');
  fs.writeFileSync(slidePng, PNG);
  fs.writeFileSync(sheetPng, SHEET_PNG);
  recordFile = path.join(workDir, 'record.json');
  process.env.FAKE_CLI_RECORD = recordFile;
  // Never read the user's real Codex config (its MCP servers would change the argv).
  process.env.CODEX_HOME = path.join(workDir, 'codex-home');
});

afterEach(() => {
  for (const k of ENV_KEYS) {
    if (savedEnv[k] === undefined) delete process.env[k];
    else process.env[k] = savedEnv[k];
  }
  fs.rmSync(workDir, { recursive: true, force: true });
});

function parts(): Part[] {
  return [
    { type: 'text', text: 'Overview image: slides 1–4' },
    { type: 'image', path: sheetPng, detail: 'low', label: 'Slides 1–4 overview' },
    { type: 'text', text: 'Full-resolution image of slide 3:' },
    { type: 'image', path: slidePng, detail: 'high', label: 'Slide 3' },
    { type: 'text', text: "Student's question (about slide 3):\n이게 뭐야?" },
  ];
}

interface RunOutcome {
  result?: ProviderRunResult;
  error?: Error;
  deltas: string[];
  statuses: string[];
}

async function run(
  provider: Provider,
  overrides: Partial<ProviderRunInput> = {},
  onDelta?: (text: string, controller: AbortController) => void,
  onStatus?: (text: string, controller: AbortController) => void,
): Promise<RunOutcome> {
  const controller = new AbortController();
  const deltas: string[] = [];
  const statuses: string[] = [];
  try {
    const result = await provider.run({
      cwd: workDir,
      systemPrompt: 'SYSTEM PROMPT',
      parts: parts(),
      resume: null,
      history: [],
      model: '',
      signal: controller.signal,
      onDelta: (t) => {
        deltas.push(t);
        onDelta?.(t, controller);
      },
      onStatus: (t) => {
        statuses.push(t);
        onStatus?.(t, controller);
      },
      ...overrides,
    });
    return { result, deltas, statuses };
  } catch (error) {
    return { error: error as Error, deltas, statuses };
  }
}

function record(): { argv: string[]; stdin: string; pid: number; script?: string; env?: Record<string, string | null> } {
  return JSON.parse(fs.readFileSync(recordFile, 'utf8'));
}

function assertDead(pid: number): void {
  assert.throws(() => process.kill(pid, 0), (err: NodeJS.ErrnoException) => err.code === 'ESRCH');
}

const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

// ---------------------------------------------------------------------------
// proc.ts
// ---------------------------------------------------------------------------

describe('proc', () => {
  test('JsonlParser buffers partial lines and ignores non-JSON lines', () => {
    const seen: unknown[] = [];
    const parser = new JsonlParser((o) => seen.push(o));
    parser.push('{"a":');
    parser.push('1}\nnot json\n\n[1,2]\n{"b":2}\n{"broken":');
    parser.push('\n{"c":3}');
    assert.deepEqual(seen, [{ a: 1 }, { b: 2 }]);
    parser.flush();
    assert.deepEqual(seen, [{ a: 1 }, { b: 2 }, { c: 3 }]);
  });

  test('a missing binary rejects with a readable error', async () => {
    await assert.rejects(
      runJsonlProcess({
        bin: path.join(workDir, 'does-not-exist'),
        args: [],
        cwd: workDir,
        signal: new AbortController().signal,
        onEvent: () => {},
      }),
      /찾을 수 없습니다/,
    );
  });

  test('an already-aborted signal rejects without spawning', async () => {
    const controller = new AbortController();
    controller.abort();
    await assert.rejects(
      runJsonlProcess({ bin: FAKE_CLAUDE, args: [], cwd: workDir, signal: controller.signal, onEvent: () => {} }),
      { name: 'AbortError' },
    );
    assert.equal(fs.existsSync(recordFile), false);
  });

  test('loadInlineImage: downscaled JPEG within the byte target, cached; small images are not enlarged', async () => {
    clearInlineImageCache();
    const big = path.join(workDir, 'big.png');
    await sharp({ create: { width: 3200, height: 1800, channels: 3, background: '#3366cc' } }).png().toFile(big);
    const image = await loadInlineImage(big);
    assert.equal(image.mediaType, 'image/jpeg');
    const bytes = Buffer.from(image.data, 'base64');
    const meta = await sharp(bytes).metadata();
    assert.deepEqual([meta.format, meta.width, meta.height], ['jpeg', INLINE_IMAGE_MAX_EDGE, 882]);
    assert.ok(bytes.length <= INLINE_IMAGE_MAX_BYTES);
    assert.equal(await loadInlineImage(big), image, 'the second load comes from the cache');

    const small = await sharp(Buffer.from((await loadInlineImage(slidePng)).data, 'base64')).metadata();
    assert.deepEqual([small.format, small.width, small.height], ['jpeg', 1, 1]);
  });

  test('loadInlineImage: a noise-like picture still ends up under the byte target', async () => {
    const noisy = path.join(workDir, 'noisy.png');
    const pixels = Buffer.alloc(1600 * 900 * 3);
    let x = 12345;
    for (let i = 0; i < pixels.length; i++) {
      x = (x * 1103515245 + 12345) >>> 0;
      pixels[i] = x >>> 24;
    }
    await sharp(pixels, { raw: { width: 1600, height: 900, channels: 3 } }).png().toFile(noisy);
    const bytes = Buffer.from((await loadInlineImage(noisy)).data, 'base64');
    assert.ok(bytes.length <= INLINE_IMAGE_MAX_BYTES, `${bytes.length} bytes`);
  });

  test('loadInlineImage: an undecodable file is sent unchanged; a missing file rejects', async () => {
    const bogus = path.join(workDir, 'bogus.png');
    fs.writeFileSync(bogus, 'not a png');
    assert.deepEqual(await loadInlineImage(bogus), { mediaType: 'image/png', data: Buffer.from('not a png').toString('base64') });
    await assert.rejects(loadInlineImage(path.join(workDir, 'missing.png')), /슬라이드 이미지를 읽을 수 없습니다/);
  });

  test("loadInlineImage: the image worker's JPEG is sent as it is (never cached); an empty or stale one is ignored", async () => {
    clearInlineImageCache();
    const b64 = (text: string) => Buffer.from(text).toString('base64');
    const jpeg = inlinePathFor(slidePng)!;
    assert.equal(jpeg, path.join(workDir, 'inline', 'slides-003.jpg'));
    fs.mkdirSync(path.dirname(jpeg));
    fs.writeFileSync(jpeg, 'pre-encoded v1');
    assert.deepEqual(await loadInlineImage(slidePng), { mediaType: 'image/jpeg', data: b64('pre-encoded v1') });
    fs.writeFileSync(jpeg, 'pre-encoded v2');
    assert.deepEqual(await loadInlineImage(slidePng), { mediaType: 'image/jpeg', data: b64('pre-encoded v2') });

    const isJpeg = async (data: string) => (await sharp(Buffer.from(data, 'base64')).metadata()).format === 'jpeg';
    // Empty (e.g. being written): encoded here instead.
    fs.writeFileSync(jpeg, '');
    const fallback = await loadInlineImage(slidePng);
    assert.equal(fallback.mediaType, 'image/jpeg');
    assert.ok(await isJpeg(fallback.data));
    // Older than the PNG (the slide was re-rendered): encoded here instead.
    fs.writeFileSync(jpeg, 'pre-encoded v3');
    const later = new Date(Date.now() + 60_000);
    fs.utimesSync(slidePng, later, later);
    const fresh = await loadInlineImage(slidePng);
    assert.notEqual(fresh.data, b64('pre-encoded v3'));
    assert.ok(await isJpeg(fresh.data));
  });

  test('the SDKs and sharp are only loaded when needed (idle memory)', async () => {
    const jpeg = inlinePathFor(slidePng)!;
    fs.mkdirSync(path.dirname(jpeg));
    fs.writeFileSync(jpeg, 'pre-encoded');
    const url = (file: string) => JSON.stringify(pathToFileURL(path.join(FIXTURES, '..', '..', 'server', 'providers', file)).href);
    // Records every bare import of the watched packages, then reports after each step.
    const script = `
      import { registerHooks } from 'node:module';
      const watched = ['@anthropic-ai/sdk', 'openai', 'sharp'];
      const loaded = new Set();
      registerHooks({
        resolve(specifier, context, next) {
          for (const name of watched) if (specifier === name || specifier.startsWith(name + '/')) loaded.add(name);
          return next(specifier, context);
        },
      });
      const steps = {};
      const report = (step) => (steps[step] = [...loaded].sort());
      await import(${url('index.ts')});
      report('import');
      const proc = await import(${url('proc.ts')});
      await proc.loadInlineImage(${JSON.stringify(slidePng)});
      report('preEncoded');
      await proc.loadInlineImage(${JSON.stringify(sheetPng)});
      report('encoded');
      console.log(JSON.stringify(steps));
    `;
    const { stdout } = await execFileAsync(process.execPath, ['--input-type=module', '-e', script], { cwd: workDir });
    assert.deepEqual(JSON.parse(stdout), { import: [], preEncoded: [], encoded: ['sharp'] });
  });
});

describe('cliCommand', () => {
  test('Windows: a JavaScript file as the CLI is run by this Node; anything else as it is', () => {
    assert.deepEqual(cliCommand('C:\\fixtures\\fake-claude.mjs', ['-p'], 'win32'), {
      file: process.execPath,
      args: ['C:\\fixtures\\fake-claude.mjs', '-p'],
    });
    assert.deepEqual(cliCommand('C:\\bin\\claude.exe', ['-p'], 'win32'), { file: 'C:\\bin\\claude.exe', args: ['-p'] });
    assert.deepEqual(cliCommand('/fixtures/fake-claude.mjs', ['-p'], 'darwin'), { file: '/fixtures/fake-claude.mjs', args: ['-p'] });
  });
});

describe('resolveBin', () => {
  const NPM = 'C:\\Users\\hong\\AppData\\Roaming\\npm';
  const LOCAL = 'C:\\Users\\hong\\.local\\bin';
  const CLAUDE_PKG = `${NPM}\\node_modules\\@anthropic-ai\\claude-code`;
  const CODEX_PKG = `${NPM}\\node_modules\\@openai\\codex`;
  /** Size of a native CLI binary (anything ≥ 4 KB counts as real). */
  const BIG = 200_000_000;

  function disk(files: Record<string, number>): (file: string) => Promise<number | null> {
    return async (file) => (Object.hasOwn(files, file) ? files[file] : null);
  }

  function win(env: NodeJS.ProcessEnv, files: Record<string, number>, arch = 'x64') {
    return { platform: 'win32' as const, arch, env: { PATHEXT: '.COM;.EXE;.BAT;.CMD', ...env }, fileSize: disk(files) };
  }

  test('POSIX: the override or the bare name, without looking at the disk', async () => {
    const fileSize = async (): Promise<number | null> => {
      throw new Error('no lookup expected');
    };
    assert.equal(await resolveBin(CLAUDE_BIN_SPEC, { platform: 'darwin', env: { PATH: '/usr/bin' }, fileSize }), 'claude');
    assert.equal(await resolveBin(CODEX_BIN_SPEC, { platform: 'linux', env: { CODEX_BIN: ' /opt/codex ' }, fileSize }), '/opt/codex');
    assert.equal(await resolveBin(CLAUDE_BIN_SPEC, { platform: 'darwin', env: { CLAUDE_BIN: 'x.cmd' }, fileSize }), 'x.cmd');
  });

  test('Windows: a native .exe anywhere on PATH wins over an npm .cmd shim earlier on PATH', async () => {
    const files = { [`${NPM}\\claude.cmd`]: 300, [`${CLAUDE_PKG}\\bin\\claude.exe`]: BIG, [`${LOCAL}\\claude.exe`]: BIG };
    // "Path" is the usual spelling; quoted, relative and empty entries are tolerated.
    const env = { Path: `${NPM};relative\\bin;;"${LOCAL}"` };
    assert.equal(await resolveBin(CLAUDE_BIN_SPEC, win(env, files)), `${LOCAL}\\claude.exe`);
    // .com / .exe in PATHEXT order within a directory; other PATHEXT entries are never spawned.
    const both = { [`${LOCAL}\\claude.com`]: BIG, [`${LOCAL}\\claude.exe`]: BIG, [`${LOCAL}\\claude.bat`]: 10 };
    assert.equal(await resolveBin(CLAUDE_BIN_SPEC, win({ PATH: LOCAL }, both)), `${LOCAL}\\claude.com`);
    assert.equal(await resolveBin(CLAUDE_BIN_SPEC, win({ PATH: LOCAL, PATHEXT: '.EXE;.COM;.BAT' }, both)), `${LOCAL}\\claude.exe`);
    assert.equal(await resolveBin(CLAUDE_BIN_SPEC, win({ PATH: LOCAL }, { [`${LOCAL}\\claude.bat`]: 10 })), 'claude');
  });

  test("Windows: an npm claude.cmd shim maps to the package's native claude.exe (not its pre-postinstall stub)", async () => {
    const env = { PATH: `${NPM};${LOCAL}` };
    const shim = { [`${NPM}\\claude.cmd`]: 300 };
    assert.equal(
      await resolveBin(CLAUDE_BIN_SPEC, win(env, { ...shim, [`${CLAUDE_PKG}\\bin\\claude.exe`]: BIG })),
      `${CLAUDE_PKG}\\bin\\claude.exe`,
    );
    const nested = `${CLAUDE_PKG}\\node_modules\\@anthropic-ai\\claude-code-win32-x64\\claude.exe`;
    assert.equal(await resolveBin(CLAUDE_BIN_SPEC, win(env, { ...shim, [`${CLAUDE_PKG}\\bin\\claude.exe`]: 500, [nested]: BIG })), nested);
    const hoisted = `${NPM}\\node_modules\\@anthropic-ai\\claude-code-win32-arm64\\claude.exe`;
    assert.equal(await resolveBin(CLAUDE_BIN_SPEC, win(env, { ...shim, [hoisted]: BIG }, 'arm64')), hoisted);
    // A shim whose target is missing: the bare name, which spawn reports as not found.
    assert.equal(await resolveBin(CLAUDE_BIN_SPEC, win(env, shim)), 'claude');
    assert.equal(await resolveBin(CLAUDE_BIN_SPEC, win(env, {})), 'claude');
  });

  test('Windows: an npm codex.cmd shim maps to the vendored codex.exe that bin/codex.js would spawn', async () => {
    const env = { PATH: NPM };
    const shim = { [`${NPM}\\codex.cmd`]: 400 };
    const x64 = `@openai\\codex-win32-x64\\vendor\\x86_64-pc-windows-msvc\\bin\\codex.exe`;
    const nested = `${CODEX_PKG}\\node_modules\\${x64}`;
    const hoisted = `${NPM}\\node_modules\\${x64}`;
    assert.equal(await resolveBin(CODEX_BIN_SPEC, win(env, { ...shim, [nested]: BIG, [hoisted]: BIG })), nested);
    assert.equal(await resolveBin(CODEX_BIN_SPEC, win(env, { ...shim, [hoisted]: BIG })), hoisted);
    const legacy = `${CODEX_PKG}\\vendor\\aarch64-pc-windows-msvc\\bin\\codex.exe`;
    assert.equal(await resolveBin(CODEX_BIN_SPEC, win(env, { ...shim, [legacy]: BIG }, 'arm64')), legacy);
    assert.equal(await resolveBin(CODEX_BIN_SPEC, win(env, { ...shim, [hoisted]: BIG }, 'arm64')), 'codex', 'wrong architecture');
  });

  test('Windows overrides: a .cmd path is mapped, other paths are kept, a bare name is searched on PATH', async () => {
    const files = {
      [`${NPM}\\claude.cmd`]: 300,
      [`${CLAUDE_PKG}\\bin\\claude.exe`]: BIG,
      [`${LOCAL}\\codex-beta.exe`]: BIG,
    };
    const env = (vars: NodeJS.ProcessEnv) => win({ PATH: `${NPM};${LOCAL}`, ...vars }, files);
    assert.equal(await resolveBin(CLAUDE_BIN_SPEC, env({ CLAUDE_BIN: `${NPM}\\claude.cmd` })), `${CLAUDE_PKG}\\bin\\claude.exe`);
    assert.equal(await resolveBin(CLAUDE_BIN_SPEC, env({ CLAUDE_BIN: 'D:\\tools\\claude.exe' })), 'D:\\tools\\claude.exe');
    // Not mappable: kept, and spawning it fails with a message about batch files.
    assert.equal(await resolveBin(CLAUDE_BIN_SPEC, env({ CLAUDE_BIN: 'D:\\tools\\claude.cmd' })), 'D:\\tools\\claude.cmd');
    assert.equal(await resolveBin(CODEX_BIN_SPEC, env({ CODEX_BIN: 'codex-beta' })), `${LOCAL}\\codex-beta.exe`);
    assert.equal(await resolveBin(CODEX_BIN_SPEC, env({ CODEX_BIN: 'codex-gone' })), 'codex-gone');
    assert.equal(await resolveBin(CLAUDE_BIN_SPEC, env({ CLAUDE_BIN: 'claude.cmd' })), `${CLAUDE_PKG}\\bin\\claude.exe`);
  });

  test('install hints recommend the native installers on Windows', () => {
    assert.match(claudeInstallHint('win32'), /irm https:\/\/claude\.ai\/install\.ps1 \| iex/);
    assert.match(claudeInstallHint('win32'), /winget install Anthropic\.ClaudeCode/);
    assert.match(codexInstallHint('win32'), /irm https:\/\/chatgpt\.com\/codex\/install\.ps1 \| iex/);
    assert.match(agyInstallHint('win32'), /irm https:\/\/antigravity\.google\/cli\/install\.ps1 \| iex/);
    for (const hint of [claudeInstallHint('win32'), codexInstallHint('win32'), agyInstallHint('win32')]) assert.doesNotMatch(hint, /npm/);
    assert.match(claudeInstallHint('darwin'), /install\.sh/);
    assert.match(codexInstallHint('linux'), /install\.sh/);
    assert.match(agyInstallHint('darwin'), /curl -fsSL https:\/\/antigravity\.google\/cli\/install\.sh \| bash/);
  });

  test("agy: AGY_BIN or the bare name; on Windows the installer's agy.exe on PATH (no npm shim to map)", async () => {
    const fileSize = disk({});
    assert.equal(await resolveBin(AGY_BIN_SPEC, { platform: 'darwin', env: { PATH: '/usr/bin' }, fileSize }), 'agy');
    assert.equal(await resolveBin(AGY_BIN_SPEC, { platform: 'linux', env: { AGY_BIN: ' /opt/agy ' }, fileSize }), '/opt/agy');
    const AGY_DIR = 'C:\\Users\\hong\\AppData\\Local\\agy\\bin';
    assert.equal(await resolveBin(AGY_BIN_SPEC, win({ PATH: `${NPM};${AGY_DIR}` }, { [`${AGY_DIR}\\agy.exe`]: BIG })), `${AGY_DIR}\\agy.exe`);
    assert.equal(await resolveBin(AGY_BIN_SPEC, win({ PATH: NPM }, { [`${NPM}\\agy.cmd`]: 300 })), 'agy', 'an unknown shim is not run');
  });
});

describe('stopProcess', () => {
  test('POSIX: SIGTERM; Windows: taskkill of the whole process tree, the child alone if taskkill fails', () => {
    const kills: string[] = [];
    const child = {
      pid: 4321,
      kill: (signal?: NodeJS.Signals | number) => {
        kills.push(String(signal ?? 'default'));
        return true;
      },
    };
    const calls: unknown[][] = [];
    const record: ExecFileLike = (file, args, options, callback) => {
      calls.push([file, args, options]);
      callback(null);
    };
    stopProcess(child, 'darwin', record);
    assert.deepEqual(kills, ['SIGTERM']);
    assert.deepEqual(calls, []);

    kills.length = 0;
    stopProcess(child, 'win32', record);
    assert.deepEqual(calls, [[taskkillPath(), ['/PID', '4321', '/T', '/F'], { windowsHide: true }]]);
    assert.deepEqual(kills, []);
    stopProcess(child, 'win32', (_file, _args, _options, callback) => callback(new Error('taskkill: access denied')));
    assert.deepEqual(kills, ['default']);
    stopProcess(child, 'win32', () => {
      throw new Error('spawn EPERM');
    });
    assert.deepEqual(kills, ['default', 'default']);

    assert.equal(taskkillPath({ SystemRoot: 'C:\\Windows' }), 'C:\\Windows\\System32\\taskkill.exe');
    assert.equal(taskkillPath({}), 'taskkill.exe');
  });
});

// ---------------------------------------------------------------------------
// claude-code
// ---------------------------------------------------------------------------

describe('claude-code provider', () => {
  beforeEach(() => {
    process.env.CLAUDE_BIN = FAKE_CLAUDE;
  });

  test('new conversation: exact argv, stdin message with base64 images, streamed text', FAKE_CLI, async () => {
    process.env.CLAUDECODE = '1';
    process.env.ANTHROPIC_API_KEY = 'sk-should-not-leak';
    setServerSecrets();
    const out = await run(claudeCodeProvider, { model: 'sonnet' });
    assert.ifError(out.error);

    const rec = record();
    const sessionId = rec.argv[rec.argv.length - 1];
    assert.match(sessionId, UUID_RE);
    assert.deepEqual(rec.argv, [
      '-p',
      '--input-format',
      'stream-json',
      '--output-format',
      'stream-json',
      '--verbose',
      '--include-partial-messages',
      '--system-prompt',
      'SYSTEM PROMPT',
      '--tools',
      'Read,Glob,Grep',
      '--strict-mcp-config',
      '--model',
      'sonnet',
      '--session-id',
      sessionId,
    ]);
    assert.equal(rec.env?.CLAUDECODE, null, 'CLAUDECODE is removed from the child env');
    assert.equal(rec.env?.ANTHROPIC_API_KEY, null, 'the subscription is used, not an API key');
    assert.equal(rec.env?.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC, '1');
    assert.equal(rec.env?.ENABLE_CLAUDEAI_MCP_SERVERS, 'false');
    assert.equal(rec.env?.MIMALLOC_PURGE_DELAY, '0');
    assertNoServerSecrets(rec.env);

    assert.ok(rec.stdin.endsWith('\n'));
    const lines = rec.stdin.trim().split('\n');
    assert.equal(lines.length, 1);
    assert.deepEqual(JSON.parse(lines[0]), {
      type: 'user',
      message: {
        role: 'user',
        content: [
          { type: 'text', text: 'Overview image: slides 1–4' },
          { type: 'image', source: await inline(sheetPng) },
          { type: 'text', text: 'Full-resolution image of slide 3:' },
          { type: 'image', source: await inline(slidePng) },
          { type: 'text', text: "Student's question (about slide 3):\n이게 뭐야?" },
        ],
      },
    });

    assert.deepEqual(out.deltas, ['안녕 ', '세계', '\n\n두 번째 블록']);
    assert.equal(out.result?.text, '안녕 세계\n\n두 번째 블록');
    assert.equal(out.result?.text, out.deltas.join(''));
    assert.doesNotMatch(out.result!.text, /SECRET/, 'thinking is not forwarded');
    assert.deepEqual(out.statuses, ['생각하는 중…', '파일 읽는 중: slides/012.png']);
    assert.deepEqual(out.result?.resume, { cliSessionId: sessionId });
  });

  test('resume: --resume <id>, no --model when the model is empty, reported session id wins', FAKE_CLI, async () => {
    const out = await run(claudeCodeProvider, { resume: { cliSessionId: 'sess-123' } });
    assert.ifError(out.error);
    const rec = record();
    assert.deepEqual(rec.argv.slice(-2), ['--resume', 'sess-123']);
    assert.ok(!rec.argv.includes('--model'));
    assert.ok(!rec.argv.includes('--session-id'));
    assert.deepEqual(out.result?.resume, { cliSessionId: 'sess-123-next' });
  });

  test('falls back to result.result when no deltas were streamed', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'no-deltas';
    const out = await run(claudeCodeProvider);
    assert.ifError(out.error);
    assert.equal(out.result?.text, '최종 답변');
    assert.deepEqual(out.deltas, ['최종 답변']);
  });

  test('is_error result rejects with the CLI message', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'is_error';
    const out = await run(claudeCodeProvider);
    assert.ok(out.error);
    assert.match(out.error.message, /Invalid API key/);
    assert.match(out.error.message, /로그인/);
  });

  test('non-zero exit rejects with the stderr tail', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'exit1';
    const out = await run(claudeCodeProvider);
    assert.ok(out.error);
    assert.match(out.error.message, /exit code 1/);
    assert.match(out.error.message, /fatal: something went badly wrong/);
  });

  test('abort kills the child and rejects with AbortError', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'hang';
    const out = await run(claudeCodeProvider, {}, (_t, controller) => controller.abort());
    assert.equal(out.error?.name, 'AbortError');
    assert.deepEqual(out.deltas, ['부분 답변']);
    assertDead(record().pid);
  });

  test('abort escalates to SIGKILL when SIGTERM is ignored', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'hang-ignore-term';
    const started = Date.now();
    const out = await run(claudeCodeProvider, {}, (_t, controller) => controller.abort());
    assert.equal(out.error?.name, 'AbortError');
    assert.ok(Date.now() - started >= 2_900, 'waited for the grace period');
    assertDead(record().pid);
  });

  test('detect reports the version, or unavailability', FAKE_CLI, async () => {
    assert.deepEqual(await claudeCodeProvider.detect(), { available: true, version: '9.9.9 (Claude Code fake)' });
    process.env.CLAUDE_BIN = path.join(workDir, 'missing-claude');
    const missing = await claudeCodeProvider.detect();
    assert.equal(missing.available, false);
    assert.match(missing.reason ?? '', /찾을 수 없습니다/);
  });

  test('claudeEnv: memory-saving defaults unless the user set them; no CLAUDECODE, no API key', () => {
    assert.deepEqual(CLAUDE_CHILD_ENV_DEFAULTS, {
      CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: '1',
      ENABLE_CLAUDEAI_MCP_SERVERS: 'false',
      MIMALLOC_PURGE_DELAY: '0',
    });
    process.env.CLAUDECODE = '1';
    process.env.ANTHROPIC_API_KEY = 'sk-test';
    let env = claudeEnv();
    for (const [key, value] of Object.entries(CLAUDE_CHILD_ENV_DEFAULTS)) assert.equal(env[key], value, key);
    assert.equal(env.CLAUDECODE, undefined);
    assert.equal(env.ANTHROPIC_API_KEY, undefined);
    process.env.MIMALLOC_PURGE_DELAY = '500';
    process.env.ENABLE_CLAUDEAI_MCP_SERVERS = '';
    process.env.EASY_STUDY_CLAUDE_USE_API_KEY = '1';
    env = claudeEnv();
    assert.equal(env.MIMALLOC_PURGE_DELAY, '500', "the user's value wins");
    assert.equal(env.ENABLE_CLAUDEAI_MCP_SERVERS, '', 'an empty value is still a setting of the user');
    assert.equal(env.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC, '1');
    assert.equal(env.ANTHROPIC_API_KEY, 'sk-test');
    // Every image stays in the CLI conversation and is resent each turn: roll over sooner than the API providers.
    assert.equal(claudeCodeProvider.maxImagesPerConversation, 48);
  });

  test('effort: --effort <level> on new and resumed conversations, none for the default', FAKE_CLI, async () => {
    const fresh = await run(claudeCodeProvider, { model: 'opus', effort: 'xhigh' });
    assert.ifError(fresh.error);
    let argv = record().argv;
    assert.deepEqual(argv.slice(argv.indexOf('--model'), argv.indexOf('--model') + 4), ['--model', 'opus', '--effort', 'xhigh']);
    const resumed = await run(claudeCodeProvider, { resume: { cliSessionId: 'sess-9' }, effort: 'low' });
    assert.ifError(resumed.error);
    argv = record().argv;
    assert.equal(argv[argv.indexOf('--effort') + 1], 'low');
    assert.deepEqual(argv.slice(-2), ['--resume', 'sess-9']);
    assert.ok(!claudeArgs({ systemPrompt: 's', model: 'opus', effort: '' }).includes('--effort'));
    assert.ok(!claudeArgs({ systemPrompt: 's', model: 'opus' }).includes('--effort'));
  });

  test('efforts: the levels of `claude --help` with Korean labels; Haiku takes none', () => {
    assert.deepEqual(
      CLAUDE_EFFORTS.map((e) => [e.id, e.label]),
      [
        ['low', '낮음'],
        ['medium', '보통'],
        ['high', '높음'],
        ['xhigh', '매우 높음'],
        ['max', '최대'],
      ],
    );
    assert.ok(CLAUDE_EFFORTS.every((e) => e.description));
    assert.equal(claudeCodeProvider.efforts, CLAUDE_EFFORTS);
    assert.deepEqual(claudeCodeProvider.models.find((m) => m.id === 'haiku')?.efforts, []);
    assert.equal(claudeCodeProvider.models.find((m) => m.id === 'opus')?.efforts, undefined, 'every level');
  });

  test('claudeArgs generates a session id when none is given', () => {
    const args = claudeArgs({ systemPrompt: 's', model: '' });
    assert.equal(args[args.length - 2], '--session-id');
    assert.match(args[args.length - 1], UUID_RE);
  });

  test('ephemeral: --no-session-persistence without --session-id; the reported session id is returned', FAKE_CLI, async () => {
    const out = await run(claudeCodeProvider, { ephemeral: true, model: 'haiku' });
    assert.ifError(out.error);
    const rec = record();
    assert.deepEqual(rec.argv.slice(-3), ['--model', 'haiku', '--no-session-persistence']);
    assert.ok(!rec.argv.includes('--session-id'));
    assert.ok(!rec.argv.includes('--resume'));
    assert.deepEqual(out.result?.resume, { cliSessionId: 'fake-ephemeral-session' });
    assert.equal(out.result?.text, '안녕 세계\n\n두 번째 블록');
  });

  test('ephemeral without a reported session id resolves with an empty resume handle', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'no-session-id';
    const out = await run(claudeCodeProvider, { ephemeral: true });
    assert.ifError(out.error);
    assert.deepEqual(out.result?.resume, {});
  });

  test('extraReadDirs: one --add-dir per existing directory (deduplicated), before the session flags', FAKE_CLI, async () => {
    const other = path.join(workDir, 'lectures', 'l6-parsing-2');
    const third = path.join(workDir, 'lectures', 'l8-bottom-up');
    fs.mkdirSync(other, { recursive: true });
    fs.mkdirSync(third, { recursive: true });
    const out = await run(claudeCodeProvider, {
      extraReadDirs: [other, '', path.join(workDir, 'lectures', 'deleted'), third, other],
      resume: { cliSessionId: 'sess-9' },
      model: 'opus',
    });
    assert.ifError(out.error);
    const argv = record().argv;
    const at = argv.indexOf('--strict-mcp-config');
    assert.deepEqual(argv.slice(at + 1), ['--add-dir', other, '--add-dir', third, '--model', 'opus', '--resume', 'sess-9']);
  });

  test('claudeArgs: ephemeral + resume keeps --resume; no extra dirs means no --add-dir', () => {
    const args = claudeArgs({ systemPrompt: 's', model: '', resumeId: 'r1', ephemeral: true, addDirs: [] });
    assert.deepEqual(args.slice(-3), ['--no-session-persistence', '--resume', 'r1']);
    assert.ok(!args.includes('--add-dir'));
    assert.ok(!args.includes('--session-id'));
  });

  test('allowTools: false runs without any tool (--tools "") and without --add-dir', FAKE_CLI, async () => {
    const other = path.join(workDir, 'lectures', 'l6');
    fs.mkdirSync(other, { recursive: true });
    const out = await run(claudeCodeProvider, { allowTools: false, ephemeral: true, extraReadDirs: [other] });
    assert.ifError(out.error);
    const argv = record().argv;
    const at = argv.indexOf('--tools');
    assert.deepEqual(argv.slice(at, at + 3), ['--tools', '', '--strict-mcp-config']);
    assert.ok(!argv.includes('--add-dir'));
    // Tutoring keeps the read-only tools.
    const tutor = claudeArgs({ systemPrompt: 's', model: '' });
    assert.deepEqual(tutor.slice(tutor.indexOf('--tools'), tutor.indexOf('--tools') + 2), ['--tools', CLAUDE_TOOLS]);
  });

  test('a --resume of a CLI session that no longer exists is resume_invalid (result event or stderr)', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'resume-missing';
    let out = await run(claudeCodeProvider, { resume: { cliSessionId: 'gone-1' } });
    assert.ok(out.error instanceof ProviderError);
    assert.equal(providerErrorKind(out.error), 'resume_invalid');
    assert.match(out.error.message, /No conversation found with session ID: gone-1/);
    assert.match(out.error.message, /새 대화/);
    assert.deepEqual(out.deltas, []);

    process.env.FAKE_CLI_MODE = 'resume-missing-stderr';
    out = await run(claudeCodeProvider, { resume: { cliSessionId: 'gone-2' } });
    assert.equal(providerErrorKind(out.error), 'resume_invalid');
    assert.match(out.error?.message ?? '', /exit code 1/);
    assert.match(out.error?.message ?? '', /gone-2/);
  });

  test('size, model and login failures are classified', FAKE_CLI, async () => {
    const failure = async (mode: string) => {
      process.env.FAKE_CLI_MODE = mode;
      const out = await run(claudeCodeProvider, { resume: { cliSessionId: 's-1' } });
      return { kind: providerErrorKind(out.error), message: out.error?.message ?? '' };
    };
    let f = await failure('prompt-too-long');
    assert.equal(f.kind, 'context_overflow');
    assert.match(f.message, /Prompt is too long/);
    assert.equal((await failure('request-too-large')).kind, 'context_overflow');
    f = await failure('model-unavailable');
    assert.equal(f.kind, 'model_unavailable');
    assert.match(f.message, /claude update/);
    assert.equal((await failure('model-needs-update')).kind, 'model_unavailable');
    f = await failure('is_error');
    assert.equal(f.kind, 'auth');
    assert.match(f.message, /로그인/);
    assert.equal((await failure('exit1')).kind, 'other');
  });

  test('classifyClaudeFailure: "No conversation found" only means a lost session when resuming', () => {
    assert.equal(classifyClaudeFailure('No conversation found with session ID: x', true), 'resume_invalid');
    assert.equal(classifyClaudeFailure('No conversation found with session ID: x', false), 'other');
    assert.equal(
      classifyClaudeFailure('API Error: 400 input length and `max_tokens` exceed context limit: 190000 + 64000 > 200000', false),
      'context_overflow',
    );
    assert.equal(classifyClaudeFailure('Not logged in · Please run /login', false), 'auth');
    assert.equal(classifyClaudeFailure('Credit balance is too low', false), 'other');
  });

  test('tool status shows paths relative to the doc dir, including other lectures', () => {
    const cwd = '/library/l7-parsing-abc123';
    assert.equal(toolStatus('Read', { file_path: `${cwd}/slides/012.png` }, cwd), '파일 읽는 중: slides/012.png');
    assert.equal(
      toolStatus('Read', { file_path: '/library/l6-parsing-def456/DIGEST.md' }, cwd),
      '파일 읽는 중: ../l6-parsing-def456/DIGEST.md',
    );
    assert.equal(toolStatus('Read', { file_path: '/etc/hosts' }, cwd), '파일 읽는 중: /etc/hosts');
  });

  test('token usage: live per model call (snapshots not counted twice), then the run total; limits of rate_limit_event', FAKE_CLI, async () => {
    const usages: TokenUsage[] = [];
    const limits: UsageLimits[] = [];
    const out = await run(claudeCodeProvider, { onUsage: (u) => usages.push(u), onLimits: (l) => limits.push(l) });
    assert.ifError(out.error);
    // Input = input_tokens + cache writes + cache reads (Claude counts the cache apart); output includes thinking.
    const firstCall = { input: 46_203, cachedInput: 45_000, cacheWrite: 1_200 };
    const total = { input: 92_508, output: 180, cachedInput: 91_300, cacheWrite: 1_200, reasoning: 30 };
    assert.deepEqual(usages, [
      { ...firstCall, output: 1 }, // message_start
      { ...firstCall, output: 120, reasoning: 30 }, // message_delta
      { input: 92_508, output: 121, cachedInput: 91_300, cacheWrite: 1_200, reasoning: 30 }, // second call starts
      total, // its message_delta (null counts keep message_start's)
      total, // result: the run's total
    ]);
    assert.deepEqual(out.result?.usage, total);

    assert.equal(limits.length, 1);
    assert.equal(limits[0].status, 'ok');
    assert.deepEqual(
      limits[0].windows.map((w) => [w.minutes, w.usedPercent, w.label]),
      [
        [300, 12, undefined],
        [10_080, 9, undefined],
      ],
    );
    assert.ok(limits[0].windows.every((w) => w.resetsAt && Date.parse(w.resetsAt) > Date.now()));
    assert.deepEqual(out.result?.limits, limits[0]);
  });

  test('usage limits: none without rate_limit_event (an API key); a warning on a model-family window', FAKE_CLI, async () => {
    process.env.FAKE_CLAUDE_RATE_LIMIT = 'none';
    const plain = await run(claudeCodeProvider, { onLimits: () => assert.fail('no limits') });
    assert.ifError(plain.error);
    assert.equal(plain.result?.limits, undefined);
    assert.ok(plain.result?.usage, 'usage is still reported');

    process.env.FAKE_CLAUDE_RATE_LIMIT = JSON.stringify({
      status: 'allowed_warning',
      rateLimitType: 'seven_day_opus',
      utilization: 0.91,
      resetsAt: 1790982000,
      unifiedWindows: { five_hour: { utilization: 0.4, resetsAt: 1790634600 } },
    });
    const warned = await run(claudeCodeProvider);
    assert.ifError(warned.error);
    assert.equal(warned.result?.limits?.status, 'warning');
    assert.deepEqual(warned.result?.limits?.windows, [
      { minutes: 300, usedPercent: 40, resetsAt: '2026-09-28T22:30:00.000Z' },
      // The window the warning is about.
      { minutes: 10_080, usedPercent: 91, resetsAt: '2026-10-02T23:00:00.000Z', label: 'Opus', binding: true },
    ]);
  });

  test('an aborted run has reported the usage streamed so far', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'hang';
    const usages: TokenUsage[] = [];
    const out = await run(claudeCodeProvider, { onUsage: (u) => usages.push(u) }, (_t, controller) => controller.abort());
    assert.equal(out.error?.name, 'AbortError');
    assert.deepEqual(usages, [{ input: 46_203, output: 1, cachedInput: 45_000, cacheWrite: 1_200 }]);
  });
});

// ---------------------------------------------------------------------------
// codex
// ---------------------------------------------------------------------------

/** What detect() reports for the fake CLI's live catalog (tests/fixtures/fake-codex.mjs), without a config model. */
const FAKE_CODEX_EFFORTS = ['low', 'medium', 'high', 'xhigh', 'max', 'ultra'];
const FAKE_CODEX_MODELS = [
  // The config default can use the levels every listed model supports.
  { id: '', label: 'Codex 설정 기본값', efforts: ['low', 'medium', 'high'] },
  { id: 'gpt-fake-small', label: 'GPT-Fake-Small', efforts: ['low', 'medium', 'high'] },
  { id: 'gpt-fake-big', label: 'GPT-Fake-Big', description: 'Big fake model.', efforts: FAKE_CODEX_EFFORTS },
];

describe('codex provider', () => {
  beforeEach(() => {
    process.env.CODEX_BIN = FAKE_CODEX;
    clearCodexCatalogCache();
  });

  test('new conversation: exact argv (reads confined to the document), instructions + image markers on stdin', FAKE_CLI, async () => {
    setServerSecrets();
    const out = await run(codexProvider, { model: 'gpt-5-codex' });
    assert.ifError(out.error);
    const rec = record();
    assertNoServerSecrets(rec.env);
    assert.deepEqual(rec.argv, [
      'exec',
      '--json',
      '--skip-git-repo-check',
      '-C',
      workDir,
      ...codexConfined(workDir),
      ...CODEX_HARDENING,
      '-m',
      'gpt-5-codex',
      '-i',
      sheetPng,
      '-i',
      slidePng,
    ]);
    assert.ok(rec.stdin.startsWith('<instructions>\nSYSTEM PROMPT\n</instructions>\n\n'));
    const first = rec.stdin.indexOf('[Attached image #1: Slides 1–4 overview]');
    const second = rec.stdin.indexOf('[Attached image #2: Slide 3]');
    assert.ok(first > rec.stdin.indexOf('Overview image: slides 1–4'));
    assert.ok(second > first && second > rec.stdin.indexOf('Full-resolution image of slide 3:'));
    assert.ok(rec.stdin.trimEnd().endsWith('이게 뭐야?'));

    // Only the last agent message is the answer; earlier ones become status lines.
    assert.deepEqual(out.deltas, ['최종 답변입니다.']);
    assert.equal(out.result?.text, '최종 답변입니다.');
    assert.deepEqual(out.result?.resume, { cliSessionId: 'thread-new-1' });
    assert.deepEqual(out.statuses, [
      '생각하는 중…',
      '요청한 파일을 확인할게요.',
      "명령 실행 중: bash -lc 'ls slides'",
      '중간 메시지',
    ]);
  });

  test("resume: 'exec resume <id> -', sandbox and profile via -c, no -C, no -m, no instructions", FAKE_CLI, async () => {
    const out = await run(codexProvider, {
      resume: { cliSessionId: 'thread-42' },
      parts: [
        { type: 'text', text: 'Full-resolution image of slide 3:' },
        { type: 'image', path: slidePng, detail: 'high', label: 'Slide 3' },
        { type: 'text', text: 'Q' },
      ],
    });
    assert.ifError(out.error);
    const rec = record();
    assert.deepEqual(rec.argv, [
      'exec',
      'resume',
      'thread-42',
      '-',
      '--json',
      '--skip-git-repo-check',
      ...codexConfined(workDir),
      ...CODEX_HARDENING,
      '-i',
      slidePng,
    ]);
    assert.doesNotMatch(rec.stdin, /<instructions>/);
    assert.match(rec.stdin, /\[Attached image #1: Slide 3\]/);
    assert.deepEqual(out.result?.resume, { cliSessionId: 'thread-42' });
  });

  test('turn.failed rejects', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'turn-failed';
    const out = await run(codexProvider);
    assert.match(out.error?.message ?? '', /stream disconnected before completion/);
  });

  test('an error event without a completed turn rejects', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'error';
    const out = await run(codexProvider);
    assert.match(out.error?.message ?? '', /401 Unauthorized/);
    assert.match(out.error?.message ?? '', /codex login/);
  });

  test('an error event followed by a completed turn is not fatal', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'error-recovered';
    const out = await run(codexProvider);
    assert.ifError(out.error);
    assert.equal(out.result?.text, '최종 답변입니다.');
  });

  test('a stream that ends without turn.completed still delivers the last message', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'no-turn-completed';
    const out = await run(codexProvider);
    assert.ifError(out.error);
    assert.deepEqual(out.deltas, ['끝 이벤트 없는 답변']);
    assert.equal(out.result?.text, '끝 이벤트 없는 답변');
  });

  test('non-zero exit rejects with the stderr tail', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'exit1';
    const out = await run(codexProvider);
    assert.match(out.error?.message ?? '', /fatal config error/);
  });

  test('a new conversation without a thread id is an error', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'no-thread';
    const out = await run(codexProvider);
    assert.match(out.error?.message ?? '', /thread id/);
  });

  test('abort kills the child and rejects with AbortError', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'hang';
    const out = await run(codexProvider, {}, undefined, (_t, controller) => controller.abort());
    assert.equal(out.error?.name, 'AbortError');
    assert.deepEqual(out.deltas, [], 'an unconfirmed message is never streamed as the answer');
    assert.equal(out.statuses[0], '부분');
    assertDead(record().pid);
  });

  test('ephemeral: --ephemeral on a new conversation; extraReadDirs become read roots of the profile', FAKE_CLI, async () => {
    const out = await run(codexProvider, { ephemeral: true, extraReadDirs: ['/library/other-lecture'] });
    assert.ifError(out.error);
    assert.deepEqual(record().argv, [
      'exec',
      '--json',
      '--skip-git-repo-check',
      '--ephemeral',
      '-C',
      workDir,
      ...codexConfined(workDir, '/library/other-lecture'),
      ...CODEX_HARDENING,
      '-i',
      sheetPng,
      '-i',
      slidePng,
    ]);
    assert.deepEqual(out.result?.resume, { cliSessionId: 'thread-new-1' });
  });

  test('ephemeral runs do not need a thread id', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'no-thread';
    const out = await run(codexProvider, { ephemeral: true });
    assert.ifError(out.error);
    assert.deepEqual(out.result?.resume, {});
    assert.equal(out.result?.text, '최종 답변입니다.');
  });

  test('CodexStreamState: a lone message is the answer; a preamble is shown once as status', () => {
    const deltas: string[] = [];
    const statuses: string[] = [];
    const state = new CodexStreamState((t) => deltas.push(t), (t) => statuses.push(t));
    state.handle({ type: 'item.completed', item: { type: 'agent_message', text: "I'll check the requested file." } });
    state.handle({ type: 'item.started', item: { type: 'command_execution', command: 'cat ../l6/DIGEST.md' } });
    state.handle({ type: 'item.started', item: { type: 'reasoning' } });
    assert.deepEqual(deltas, []);
    assert.deepEqual(statuses, ["I'll check the requested file.", '명령 실행 중: cat ../l6/DIGEST.md', '생각하는 중…']);
    // No later message: the preamble turns out to be the answer after all.
    state.handle({ type: 'turn.completed' });
    assert.deepEqual(deltas, ["I'll check the requested file."]);
    assert.equal(state.text, "I'll check the requested file.");

    const long = new CodexStreamState(() => {}, (t) => statuses.push(t));
    long.handle({ type: 'item.completed', item: { type: 'agent_message', text: `${'가'.repeat(300)}\n둘째 줄` } });
    long.handle({ type: 'item.completed', item: { type: 'agent_message', text: '답' } });
    assert.equal(statuses[statuses.length - 1], `${'가'.repeat(200)}…`);
  });

  test('codexArgs / codexPrompt helpers', () => {
    assert.deepEqual(codexArgs({ cwd: '/d', model: '', images: [] }), [
      'exec',
      '--json',
      '--skip-git-repo-check',
      '-C',
      '/d',
      ...codexConfined('/d'),
      ...CODEX_HARDENING,
    ]);
    assert.ok(
      !codexArgs({ cwd: '/d', model: '', images: [], threadId: 't', ephemeral: true }).includes('--ephemeral'),
      '--ephemeral is only passed when starting a conversation',
    );
    const { prompt, images } = codexPrompt([{ type: 'text', text: 'only text' }], null);
    assert.equal(prompt, 'only text');
    assert.deepEqual(images, []);
  });

  test('detect reports the version and the models / effort levels of the model catalog', FAKE_CLI, async () => {
    assert.deepEqual(await codexProvider.detect(), {
      available: true,
      version: 'codex-cli 9.9.9',
      models: FAKE_CODEX_MODELS,
      efforts: FAKE_CODEX_EFFORTS.map((id) => ({
        id,
        label: { low: '낮음', medium: '보통', high: '높음', xhigh: '매우 높음', max: '최대', ultra: '울트라' }[id],
        description: `${id} reasoning`,
      })),
    });
    process.env.CODEX_BIN = path.join(workDir, 'missing-codex');
    const missing = await codexProvider.detect();
    assert.equal(missing.available, false);
    assert.equal(missing.models, undefined, 'no catalog is read without a CLI');
  });

  test("detect: the config default names config.toml's model and takes that model's levels", FAKE_CLI, async () => {
    const home = process.env.CODEX_HOME!;
    fs.mkdirSync(home, { recursive: true });
    const config = path.join(home, 'config.toml');
    fs.writeFileSync(config, 'model = "gpt-fake-hidden"\nmodel_reasoning_effort = "medium"\n');
    let found = await codexProvider.detect();
    assert.deepEqual(found.models?.[0], { id: '', label: 'Codex 설정 기본값 (GPT-Fake-Hidden)', efforts: ['minimal'] });
    assert.ok(!found.models?.some((m) => m.id === 'gpt-fake-hidden'), 'hidden models are not listed');
    assert.deepEqual(found.efforts?.map((e) => e.id), ['minimal', ...FAKE_CODEX_EFFORTS]);
    assert.equal(found.efforts?.[0].label, '최소');

    // A model the catalog does not know is named as it is written.
    fs.writeFileSync(config, "model = 'my-model' # comment\n");
    found = await codexProvider.detect();
    assert.deepEqual(found.models?.[0], { id: '', label: 'Codex 설정 기본값 (my-model)', efforts: ['low', 'medium', 'high'] });
  });

  test('effort: -c model_reasoning_effort="<level>" after -m, on new and resumed conversations', FAKE_CLI, async () => {
    const fresh = await run(codexProvider, { model: 'gpt-fake-big', effort: 'ultra' });
    assert.ifError(fresh.error);
    let argv = record().argv;
    const at = argv.indexOf('-m');
    assert.deepEqual(argv.slice(at, at + 4), ['-m', 'gpt-fake-big', '-c', 'model_reasoning_effort="ultra"']);
    assert.equal(argv[at + 4], '-i', 'the images follow');

    const resumed = await run(codexProvider, { resume: { cliSessionId: 'thread-42' }, effort: 'high' });
    assert.ifError(resumed.error);
    argv = record().argv;
    assert.deepEqual(argv.slice(0, 3), ['exec', 'resume', 'thread-42']);
    assert.ok(!argv.includes('-m'));
    const effort = argv.indexOf('model_reasoning_effort="high"');
    assert.ok(effort > 0 && argv[effort - 1] === '-c');

    const plain = await run(codexProvider, { effort: '' });
    assert.ifError(plain.error);
    assert.ok(!record().argv.some((a) => a.startsWith('model_reasoning_effort')));
  });

  test('allowTools: false also disables the shell and the other tools; tutoring keeps the shell', () => {
    const digest = codexArgs({ cwd: '/d', model: '', images: [], allowTools: false, ephemeral: true });
    for (const feature of [...CODEX_DISABLED_INTEGRATIONS, ...CODEX_DISABLED_TOOLS]) {
      const at = digest.indexOf(`features.${feature}=false`);
      assert.ok(at > 0 && digest[at - 1] === '-c', feature);
    }
    for (const feature of ['shell_tool', 'unified_exec', 'view_image']) assert.ok(CODEX_DISABLED_TOOLS.includes(feature));
    for (const feature of ['plugins', 'apps', 'computer_use']) assert.ok(CODEX_DISABLED_INTEGRATIONS.includes(feature));
    const tutor = codexArgs({ cwd: '/d', model: '', images: [], threadId: 't-1' });
    assert.ok(!tutor.includes('features.shell_tool=false'));
    assert.ok(tutor.includes('features.plugins=false'));
  });

  test('read confinement: the profile lists :minimal, cwd and the other lectures (absolute, deduplicated), never with --sandbox', () => {
    const args = codexArgs({
      cwd: '/lib/doc',
      model: '',
      images: [],
      readDirs: ['/lib/l5', '/lib/l5/', 'relative/dir', '/lib/doc', ''],
    });
    assert.ok(!args.includes('--sandbox'), 'the --sandbox flag would override the profile');
    const at = args.indexOf(`default_permissions="${CODEX_PERMISSION_PROFILE}"`);
    assert.ok(at > 0 && args[at - 1] === '-c');
    assert.equal(args[at + 1], '-c');
    assert.equal(
      args[at + 2],
      `permissions.${CODEX_PERMISSION_PROFILE}.filesystem={":minimal"="read","/lib/doc"="read","/lib/l5"="read"}`,
    );
    // Kept as the fallback for a CLI without permission profiles; no escalation either way.
    for (const override of ['sandbox_mode="read-only"', 'approval_policy="never"', 'approvals_reviewer="user"', 'project_root_markers=[]']) {
      const i = args.indexOf(override);
      assert.ok(i > 0 && args[i - 1] === '-c', override);
    }
    // The digest (no tools) is confined the same way.
    const digest = codexArgs({ cwd: '/lib/doc', model: '', images: [], allowTools: false, ephemeral: true });
    assert.ok(digest.includes(`permissions.${CODEX_PERMISSION_PROFILE}.filesystem={":minimal"="read","/lib/doc"="read"}`));
  });

  test('EASY_STUDY_CODEX_CONFINE=0: the legacy read-only sandbox without the profile, still without escalation', FAKE_CLI, async () => {
    assert.equal(codexConfinementEnabled(), process.platform !== 'win32');
    for (const off of ['0', 'off', 'false']) {
      process.env.EASY_STUDY_CODEX_CONFINE = off;
      assert.equal(codexConfinementEnabled(), false, off);
    }
    process.env.EASY_STUDY_CODEX_CONFINE = '0';
    const fresh = await run(codexProvider, { extraReadDirs: ['/library/other-lecture'] });
    assert.ifError(fresh.error);
    assert.deepEqual(record().argv, [
      'exec',
      '--json',
      '--skip-git-repo-check',
      '--sandbox',
      'read-only',
      '-C',
      workDir,
      ...CODEX_NO_ESCALATION,
      ...CODEX_HARDENING,
      '-i',
      sheetPng,
      '-i',
      slidePng,
    ]);
    const resumed = await run(codexProvider, { resume: { cliSessionId: 'thread-7' }, parts: [{ type: 'text', text: 'Q' }] });
    assert.ifError(resumed.error);
    assert.deepEqual(record().argv, [
      'exec',
      'resume',
      'thread-7',
      '-',
      '--json',
      '--skip-git-repo-check',
      '-c',
      'sandbox_mode="read-only"',
      ...CODEX_NO_ESCALATION,
      ...CODEX_HARDENING,
    ]);
  });

  test('tomlString / codexReadRootsToml write valid TOML basic strings for any path', () => {
    // For these escapes a TOML basic string is also a JSON string, so JSON.parse checks the round trip.
    for (const text of ['/a/b', 'with "quotes"', 'back\\slash', 'tab\tnew\nline', '\u0000\u001f\u007f', '/강의/자료 1', '😀 emoji']) {
      const toml = tomlString(text);
      assert.equal(JSON.parse(toml), text, text);
      assert.doesNotMatch(toml, /[\u0000-\u001f\u007f]/, 'no raw control characters');
    }
    assert.equal(tomlString('bad \ud800 surrogate'), '"bad \ufffd surrogate"');
    assert.equal(codexReadRootsToml(['/lib/a"b']), '{":minimal"="read","/lib/a\\"b"="read"}');
    assert.equal(codexReadRootsToml([]), '{":minimal"="read"}');
  });

  test('codexExecutable: the real path of the CLI (PATH lookup like the OS, symlinks resolved)', FAKE_CLI, async () => {
    const real = fs.realpathSync(FAKE_CODEX);
    const binDir = path.join(workDir, 'bin');
    const shadowDir = path.join(workDir, 'shadow');
    fs.mkdirSync(binDir);
    fs.mkdirSync(shadowDir);
    fs.symlinkSync(FAKE_CODEX, path.join(binDir, 'codex'));
    fs.writeFileSync(path.join(shadowDir, 'codex'), 'not executable');
    fs.chmodSync(path.join(shadowDir, 'codex'), 0o644);
    fs.mkdirSync(path.join(shadowDir, 'codex-dir-only'));
    const savedPath = process.env.PATH;
    try {
      process.env.PATH = [shadowDir, binDir, savedPath].join(path.delimiter);
      assert.equal(await codexExecutable('codex'), real, 'skips a non-executable file earlier on PATH');
      assert.equal(await codexExecutable('codex-dir-only'), 'codex-dir-only', 'a directory is not an executable');
      assert.equal(await codexExecutable('no-such-codex-here'), 'no-such-codex-here');
      assert.equal(await codexExecutable(path.join(binDir, 'codex')), real);
      assert.equal(await codexExecutable(path.join(workDir, 'missing', 'codex')), path.join(workDir, 'missing', 'codex'));
    } finally {
      process.env.PATH = savedPath;
    }
  });

  test('the CLI is spawned by its real path, not through a symlink (Codex re-executes itself inside the sandbox)', FAKE_CLI, async () => {
    const link = path.join(workDir, 'codex-link');
    fs.symlinkSync(FAKE_CODEX, link);
    process.env.CODEX_BIN = link;
    const out = await run(codexProvider);
    assert.ifError(out.error);
    assert.equal(record().script, fs.realpathSync(FAKE_CODEX));
  });

  test('a session that cannot start under the permissions profile says how to turn the confinement off', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'sandbox-init-failed';
    const confined = await run(codexProvider);
    assert.ok(confined.error instanceof ProviderError);
    assert.equal(providerErrorKind(confined.error), 'other');
    assert.ok(confined.error.message.includes(confinementHint()), confined.error.message);
    assert.match(confined.error.message, /EASY_STUDY_CODEX_CONFINE=0/);
    assert.match(confined.error.message, /failed to load AGENTS\.md/);
    process.env.EASY_STUDY_CODEX_CONFINE = '0';
    const legacy = await run(codexProvider);
    assert.ok(legacy.error);
    assert.ok(!legacy.error.message.includes(confinementHint()));
    // Ordinary failures of a confined run get no such hint.
    delete process.env.EASY_STUDY_CODEX_CONFINE;
    process.env.FAKE_CLI_MODE = 'exit1';
    const other = await run(codexProvider);
    assert.ok(other.error && !other.error.message.includes(confinementHint()));
  });

  test("the MCP servers of the user's config.toml are disabled by name", FAKE_CLI, async () => {
    const home = process.env.CODEX_HOME!;
    fs.mkdirSync(home, { recursive: true });
    fs.writeFileSync(
      path.join(home, 'config.toml'),
      'model = "gpt-5"\n\n[mcp_servers.node_repl]\ncommand = "node"\n\n[mcp_servers.node_repl.env]\nA = "1"\n\n[mcp_servers."computer-use"]\ncommand = "x"\n',
    );
    const out = await run(codexProvider, { allowTools: false, ephemeral: true });
    assert.ifError(out.error);
    const argv = record().argv;
    for (const override of ['mcp_servers.node_repl.enabled=false', 'mcp_servers.computer-use.enabled=false', 'features.shell_tool=false']) {
      const at = argv.indexOf(override);
      assert.ok(at > 0 && argv[at - 1] === '-c', override);
    }
    assert.equal(argv.filter((a) => a.startsWith('mcp_servers.')).length, 2);
  });

  test('codexMcpServerNames: tables, [mcp_servers] keys and dotted keys; not strings, comments or other tables', () => {
    const toml = [
      'mcp_servers.root_one.command = "a"',
      'notes = """',
      '[mcp_servers.inside_string]',
      '"""',
      '[mcp_servers]',
      'inline = { command = "b" }',
      '"quoted".command = "c"',
      '[mcp_servers.table-one]',
      'command = "d"',
      '[mcp_servers.table-one.env]',
      'KEY = "v"',
      '[profiles.p]',
      'mcp_servers = 1',
      '# [mcp_servers.commented]',
      '[mcp_servers."has.dot"]',
      '[[mcp_servers.array]]',
    ].join('\n');
    assert.deepEqual(codexMcpServerNames(toml).sort(), ['inline', 'quoted', 'root_one', 'table-one']);
    assert.deepEqual(codexMcpServerNames(''), []);
  });

  test('a resume that silently starts a new thread is resume_invalid, and nothing is streamed', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'resume-new-thread';
    const out = await run(codexProvider, { resume: { cliSessionId: 'thread-old' } });
    assert.ok(out.error instanceof ProviderError);
    assert.equal(providerErrorKind(out.error), 'resume_invalid');
    assert.match(out.error.message, /thread-old/);
    assert.deepEqual(out.deltas, []);
    // A new conversation may report any thread id.
    const fresh = await run(codexProvider);
    assert.ifError(fresh.error);
    assert.deepEqual(fresh.result?.resume, { cliSessionId: 'thread-new-1' });
  });

  test('a missing thread, context overflow, login and model errors are classified', FAKE_CLI, async () => {
    const failure = async (mode: string, resume: string | null) => {
      process.env.FAKE_CLI_MODE = mode;
      const out = await run(codexProvider, { resume: resume ? { cliSessionId: resume } : null });
      return { kind: providerErrorKind(out.error), message: out.error?.message ?? '' };
    };
    let f = await failure('resume-missing', 'thread-gone');
    assert.equal(f.kind, 'resume_invalid');
    assert.match(f.message, /thread not found: thread-gone/);
    assert.equal((await failure('resume-missing', null)).kind, 'other', 'only a resumed call can lose its thread');
    f = await failure('context-overflow', 'thread-1');
    assert.equal(f.kind, 'context_overflow');
    assert.match(f.message, /ran out of room/);
    f = await failure('error', 'thread-1');
    assert.equal(f.kind, 'auth');
    assert.match(f.message, /codex login/);
    assert.equal((await failure('model-unsupported', null)).kind, 'model_unavailable');
    assert.equal((await failure('turn-failed', 'thread-1')).kind, 'other');
  });

  test('classifyCodexFailure', () => {
    assert.equal(classifyCodexFailure('no rollout found for thread id 0199', true), 'resume_invalid');
    assert.equal(classifyCodexFailure('No saved session found with ID 0199.', true), 'resume_invalid');
    assert.equal(classifyCodexFailure('stream error: context_length_exceeded', false), 'context_overflow');
    assert.equal(classifyCodexFailure('Your access token could not be refreshed. Please log out and sign in again.', false), 'auth');
    assert.equal(classifyCodexFailure('This model requires a newer version of Codex.', false), 'model_unavailable');
    assert.equal(classifyCodexFailure('stream disconnected before completion', true), 'other');
  });

  /** Usage of the fake's successful turn (tests/fixtures/fake-codex.mjs TURN_USAGE). */
  const CODEX_TURN: TokenUsage = { input: 8_595, cachedInput: 3_072, output: 520, reasoning: 128 };

  test("token usage: a new thread's comes with turn.completed; a resumed thread's (maybe the thread's total) only from its rollout", FAKE_CLI, async () => {
    const usages: TokenUsage[] = [];
    const out = await run(codexProvider, { onUsage: (u) => usages.push(u), onLimits: () => assert.fail('no limits without a rollout') });
    assert.ifError(out.error);
    assert.deepEqual(usages, [CODEX_TURN]);
    assert.deepEqual(out.result?.usage, CODEX_TURN);
    assert.equal(out.result?.limits, undefined);

    usages.length = 0;
    const resumed = await run(codexProvider, { resume: { cliSessionId: 'thread-123' }, onUsage: (u) => usages.push(u) });
    assert.ifError(resumed.error);
    assert.deepEqual(usages, [], 'turn.completed of a resumed thread is not reported');
    assert.equal(resumed.result?.usage, undefined);
  });

  test("with the thread's rollout: the turn's own usage and the plan's limits (not a model bucket's), resumed turns too", FAKE_CLI, async () => {
    process.env.FAKE_CODEX_ROLLOUT = '1';
    const usages: TokenUsage[] = [];
    const limits: UsageLimits[] = [];
    const collect = { onUsage: (u: TokenUsage) => usages.push(u), onLimits: (l: UsageLimits) => limits.push(l) };
    const first = await run(codexProvider, collect);
    assert.ifError(first.error);
    const threadId = first.result?.resume.cliSessionId ?? '';
    assert.ok(uuidV7Time(threadId), 'a UUIDv7 thread id');
    const file = await findCodexRollout(threadId, process.env.CODEX_HOME);
    assert.ok(file && file.startsWith(path.join(process.env.CODEX_HOME ?? '', 'sessions')));
    assert.deepEqual(usages, [CODEX_TURN], 'the rollout says the same as turn.completed: reported once');
    assert.equal(limits.length, 1);
    assert.deepEqual(
      limits[0].windows.map((w) => [w.minutes, w.usedPercent, w.label]),
      [
        [300, 12, undefined],
        [10_080, 9, undefined],
      ],
    );

    usages.length = 0;
    limits.length = 0;
    const second = await run(codexProvider, { resume: { cliSessionId: threadId }, ...collect });
    assert.ifError(second.error);
    assert.deepEqual(usages, [CODEX_TURN], "the turn's usage, not the thread's running total");
    assert.deepEqual(second.result?.usage, CODEX_TURN);
    assert.equal(limits.length, 1);
    assert.equal(second.result?.limits?.status, 'ok');

    process.env.FAKE_CODEX_RATE_LIMITS = JSON.stringify({
      limit_id: 'codex',
      primary: { used_percent: 100, window_minutes: 10080, resets_at: 1791049157 },
      secondary: null,
      rate_limit_reached_type: 'rate_limit_reached',
    });
    const reached = await run(codexProvider, { resume: { cliSessionId: threadId } });
    assert.deepEqual(reached.result?.limits?.windows, [{ minutes: 10_080, usedPercent: 100, resetsAt: '2026-10-03T17:39:17.000Z' }]);
    assert.equal(reached.result?.limits?.status, 'reached');
  });

  test("a resumed run that recorded nothing never reports the previous turn's usage, however soon it starts", FAKE_CLI, async () => {
    process.env.FAKE_CODEX_ROLLOUT = '1';
    const first = await run(codexProvider);
    assert.ifError(first.error);
    // Right after the priming turn (milliseconds after its records), the question fails before any model response.
    process.env.FAKE_CLI_MODE = 'turn-failed';
    const usages: TokenUsage[] = [];
    const limits: UsageLimits[] = [];
    const failed = await run(codexProvider, {
      resume: first.result?.resume ?? null,
      onUsage: (u) => usages.push(u),
      onLimits: (l) => limits.push(l),
    });
    assert.match(failed.error?.message ?? '', /stream disconnected/);
    assert.deepEqual(usages, []);
    assert.deepEqual(limits, []);
  });

  test('a stopped run reports the usage of the model calls it finished (from the rollout)', FAKE_CLI, async () => {
    process.env.FAKE_CODEX_ROLLOUT = '1';
    const first = await run(codexProvider);
    assert.ifError(first.error);
    const threadId = first.result?.resume.cliSessionId ?? '';
    const file = (await findCodexRollout(threadId, process.env.CODEX_HOME)) ?? '';
    process.env.FAKE_CLI_MODE = 'hang';
    const usages: TokenUsage[] = [];
    const call = { input_tokens: 40_000, cached_input_tokens: 30_000, output_tokens: 300, reasoning_output_tokens: 0 };
    const stopped = await run(codexProvider, { resume: { cliSessionId: threadId }, onUsage: (u) => usages.push(u) }, undefined, (_t, controller) => {
      // The running turn's first model call has finished: Codex records it.
      const entry = { timestamp: new Date().toISOString(), type: 'token_usage_record', payload: { thread_id: threadId, turn_token_usage: call } };
      fs.appendFileSync(file, `${JSON.stringify(entry)}\n`);
      controller.abort();
    });
    assert.equal(stopped.error?.name, 'AbortError');
    assert.deepEqual(usages, [{ input: 40_000, cachedInput: 30_000, output: 300 }]);
  });

  test('ephemeral runs report the usage of turn.completed and neither write nor read a rollout', FAKE_CLI, async () => {
    process.env.FAKE_CODEX_ROLLOUT = '1';
    const out = await run(codexProvider, { ephemeral: true });
    assert.ifError(out.error);
    assert.deepEqual(out.result?.usage, CODEX_TURN);
    assert.equal(out.result?.limits, undefined);
    assert.equal(fs.existsSync(path.join(process.env.CODEX_HOME ?? '', 'sessions')), false);
  });
});

describe('agy provider', () => {
  /** The --settings of a call that may read `dirs` (see the top of server/providers/agy.ts). */
  function settings(...dirs: string[]) {
    return {
      agentMode: '',
      toolPermission: 'request-review',
      permissions: { allow: dirs.map((dir) => `read_file(${dir})`), deny: ['write_file(*)', 'command(*)', 'mcp(*)', 'read_url(*)', 'execute_url(*)'] },
    };
  }
  /** The argv with its --settings JSON parsed. */
  function argvOf(rec: { argv: string[] }): Array<string | object> {
    return rec.argv.map((arg, i) => (rec.argv[i - 1] === '--settings' ? JSON.parse(arg) : arg));
  }
  const HEAD = ['--input-format', 'stream-json', '--output-format', 'stream-json', '--disable-slash-commands', '--settings'];
  /** The steps' usage of a successful fake run, summed (tokens as agyUsage reads them: cache and thinking are parts). */
  const STEP_2: TokenUsage = { input: 10302, cachedInput: 8192, output: 582, reasoning: 120 };
  const RUN: TokenUsage = { input: 20720, cachedInput: 18432, output: 589, reasoning: 120 };

  beforeEach(() => {
    process.env.AGY_BIN = FAKE_AGY;
    clearAgyModelsCache();
  });

  test('new conversation: exact argv (writes, commands, MCP, URLs denied), instructions + image files on stdin, streamed steps', FAKE_CLI, async () => {
    process.env.CLAUDECODE = '1';
    setServerSecrets();
    const out = await run(agyProvider, { model: 'gemini-fake-high' });
    assert.ifError(out.error);

    const rec = record();
    assert.deepEqual(argvOf(rec), [...HEAD, settings(workDir), '--model', 'gemini-fake-high']);
    assert.deepEqual(AGY_DENIED_ACTIONS, ['write_file', 'command', 'mcp', 'read_url', 'execute_url']);
    assert.equal(rec.env?.CLAUDECODE, null);
    assertNoServerSecrets(rec.env);

    assert.ok(rec.stdin.endsWith('\n'));
    const lines = rec.stdin.trim().split('\n');
    assert.equal(lines.length, 1);
    const line = JSON.parse(lines[0]);
    assert.deepEqual(Object.keys(line), ['event', 'message']);
    assert.equal(line.event, 'user');
    assert.equal(line.message.content, agyPrompt(parts(), 'SYSTEM PROMPT'));
    const prompt: string = line.message.content;
    assert.ok(prompt.startsWith('<instructions>\nSYSTEM PROMPT\n</instructions>\n\n(2 images belong to this message.'));
    assert.match(prompt, /even where the instructions say not to read files/);
    assert.ok(prompt.includes(`Overview image: slides 1–4\n\n[Image #1: Slides 1–4 overview — file ${sheetPng}]\n\n`));
    assert.ok(prompt.includes(`[Image #2: Slide 3 — file ${slidePng}]`));
    assert.ok(prompt.endsWith("Student's question (about slide 3):\n이게 뭐야?"));

    // The first step's DONE repeats its text, the second's adds the last piece; steps are joined with a blank line.
    assert.deepEqual(out.deltas, ['슬라이드를 ', '확인할게요.', '\n\n최종 ', '답변입니다.']);
    assert.equal(out.result?.text, '슬라이드를 확인할게요.\n\n최종 답변입니다.');
    assert.equal(out.result?.text, out.deltas.join(''));
    assert.deepEqual(out.statuses, ['파일 읽는 중: slides/003.png', '명령 실행 중: rm -rf slides', '경고: denied by permissions.deny command(*)']);
    assert.deepEqual(out.result?.resume, { cliSessionId: 'conv-new-1' });
  });

  test('resume: --conversation <id>, no instructions, no --model for the default; the same id comes back', FAKE_CLI, async () => {
    const out = await run(agyProvider, { resume: { cliSessionId: 'conv-123' } });
    assert.ifError(out.error);
    const rec = record();
    assert.deepEqual(argvOf(rec), [...HEAD, settings(workDir), '--conversation', 'conv-123']);
    const prompt: string = JSON.parse(rec.stdin).message.content;
    assert.ok(prompt.startsWith('(2 images belong to this message.'), 'no instructions on a resumed conversation');
    assert.doesNotMatch(prompt, /SYSTEM PROMPT/);
    assert.deepEqual(out.result?.resume, { cliSessionId: 'conv-123' });
  });

  test('a question that starts with "/" stays plain text (--disable-slash-commands)', FAKE_CLI, async () => {
    const out = await run(agyProvider, { parts: [{ type: 'text', text: '/usage 가 뭐야?' }], resume: { cliSessionId: 'conv-1' } });
    assert.ifError(out.error);
    assert.equal(JSON.parse(record().stdin).message.content, '/usage 가 뭐야?');
  });

  test('extraReadDirs: added to the workspace and readable (existing ones, once); a call without tools reads the document only', FAKE_CLI, async () => {
    const other = path.join(workDir, 'other-lecture');
    fs.mkdirSync(other);
    const out = await run(agyProvider, { extraReadDirs: [other, other, path.join(workDir, 'gone'), ''] });
    assert.ifError(out.error);
    assert.deepEqual(argvOf(record()), [...HEAD, settings(workDir, other), '--add-dir', other]);

    const digest = await run(agyProvider, { extraReadDirs: [other], allowTools: false, ephemeral: true });
    assert.ifError(digest.error);
    assert.deepEqual(argvOf(record()), [...HEAD, settings(workDir)]);
    // agy has no ephemeral runs: the conversation it reported is handed back anyway.
    assert.deepEqual(digest.result?.resume, { cliSessionId: 'conv-new-1' });
  });

  test('agyArgs: a path a permission rule cannot hold gets no rule; agyPrompt without images has no image note', () => {
    const args = agyArgs({ model: '', readDirs: ['/lib/a', '/lib/b (copy)', 'relative', '/lib/a'], addDirs: ['/lib/b (copy)'] });
    assert.deepEqual(JSON.parse(args[6]).permissions.allow, ['read_file(/lib/a)']);
    assert.deepEqual(args.slice(7), ['--add-dir', '/lib/b (copy)']);
    assert.equal(agyPrompt([{ type: 'text', text: 'Q' }], null), 'Q');
    assert.equal(agyPrompt([{ type: 'text', text: 'Q' }], 'S'), '<instructions>\nS\n</instructions>\n\nQ');
    assert.match(agyPrompt([{ type: 'image', path: '/x/1.png', detail: 'high', label: 'Slide 1' }], null), /^\(One image belongs to this message\./);
  });

  test('falls back to result.response when nothing was streamed', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'no-deltas';
    const out = await run(agyProvider);
    assert.ifError(out.error);
    assert.equal(out.result?.text, '최종 답변');
    assert.deepEqual(out.deltas, ['최종 답변']);
  });

  test('failures are classified: lost conversation, size, model, login; a crash and a missing result reject', FAKE_CLI, async () => {
    const cases: Array<[string, Partial<ProviderRunInput>, string, RegExp]> = [
      ['resume-missing', { resume: { cliSessionId: 'conv-gone' } }, 'resume_invalid', /conversation conv-gone not found/],
      ['context-overflow', {}, 'context_overflow', /exceeds the maximum number of tokens/],
      ['model-unknown', { model: 'gemini-nope' }, 'model_unavailable', /gemini-nope.*not recognized/],
      ['auth-error', {}, 'auth', /authentication required[\s\S]*agy login --status/],
      ['exit1', {}, 'other', /exit code 1[\s\S]*fatal: something went badly wrong/],
      ['no-result', {}, 'other', /결과 없이 종료/],
    ];
    for (const [mode, overrides, kind, message] of cases) {
      process.env.FAKE_CLI_MODE = mode;
      const out = await run(agyProvider, overrides);
      assert.ok(out.error, mode);
      assert.equal(providerErrorKind(out.error), kind, mode);
      assert.match(out.error.message, message, mode);
    }
  });

  test('a resume that silently starts another conversation is resume_invalid, and nothing is streamed', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'resume-new-conversation';
    const out = await run(agyProvider, { resume: { cliSessionId: 'conv-old' } });
    assert.ok(out.error instanceof ProviderError);
    assert.equal(out.error.kind, 'resume_invalid');
    assert.match(out.error.message, /conv-old.*conv-new-1/);
    assert.deepEqual(out.deltas, []);
  });

  test('abort kills the child and rejects with AbortError', FAKE_CLI, async () => {
    process.env.FAKE_CLI_MODE = 'hang';
    const out = await run(agyProvider, {}, (_t, controller) => controller.abort());
    assert.equal(out.error?.name, 'AbortError');
    assert.deepEqual(out.deltas, ['부분 답변']);
    assertDead(record().pid);
  });

  test("token usage: the steps' usage, live; a result's usage only for a new conversation (a resumed one's counts the whole conversation)", FAKE_CLI, async () => {
    const reported: TokenUsage[] = [];
    const out = await run(agyProvider, { onUsage: (usage) => reported.push(usage) });
    assert.ifError(out.error);
    assert.deepEqual(reported, [STEP_2, RUN]);
    assert.deepEqual(out.result?.usage, RUN);

    const resumed: TokenUsage[] = [];
    const again = await run(agyProvider, { resume: { cliSessionId: 'conv-1' }, onUsage: (usage) => resumed.push(usage) });
    assert.deepEqual(again.result?.usage, RUN, 'the steps, not the conversation-wide result');
    assert.deepEqual(resumed, [STEP_2, RUN]);

    process.env.FAKE_CLI_MODE = 'result-usage-only';
    const fromResult: TokenUsage[] = [];
    const fresh = await run(agyProvider, { onUsage: (usage) => fromResult.push(usage) });
    assert.deepEqual(fresh.result?.usage, RUN);
    assert.deepEqual(fromResult, [RUN]);
    const unknown: TokenUsage[] = [];
    const old = await run(agyProvider, { resume: { cliSessionId: 'conv-1' }, onUsage: (usage) => unknown.push(usage) });
    assert.ifError(old.error);
    assert.equal(old.result?.usage, undefined);
    assert.deepEqual(unknown, []);
  });

  test('AgyStreamState: DONE updates, steps and tools; doneRemainder; tool status lines', () => {
    const deltas: string[] = [];
    const statuses: string[] = [];
    const state = new AgyStreamState('/lib/doc', (t) => deltas.push(t), (t) => statuses.push(t));
    const step = (fields: Record<string, unknown>) => state.handle({ event: 'step_update', step_update: fields });
    state.handle({ event: 'init', conversation_id: 'c1', init: { cwd: '/lib/doc' } });
    step({ step_index: 0, state: 'DONE', step_type: 'agent_response', text_delta: 'Whole answer.\n' });
    step({ step_index: 1, state: 'ACTIVE', step_type: 'planner_thinking' });
    step({ step_index: 2, state: 'ACTIVE', step_type: 'agent_response', text_delta: ' Second' });
    step({ step_index: 2, state: 'DONE', step_type: 'agent_response', text_delta: 'Second' });
    step({ step_index: 3, state: 'ACTIVE', step_type: 'tool', tool_name: 'grep_search', tool_info: { parameters: { Query: 'TCP' } } });
    step({ step_index: 3, state: 'ACTIVE', step_type: 'tool', tool_name: 'grep_search', tool_info: { parameters: { Query: 'TCP' } } });
    step({ step_index: 4, state: 'DONE', step_type: 'checkpoint' });
    state.handle({ event: 'result', result: { conversation_id: 'c1', status: 'SUCCESS', response: 'Second', error: { message: 'x' } } });
    assert.deepEqual(deltas, ['Whole answer.\n', '\n Second']);
    assert.equal(state.text, 'Whole answer.\n\n Second');
    assert.deepEqual(statuses, ['생각하는 중…', '텍스트 검색 중: TCP']);
    assert.equal(state.conversationId, 'c1');
    assert.equal(state.result?.error, 'x');

    assert.equal(doneRemainder('', 'all'), 'all');
    assert.equal(doneRemainder('Hello ', 'Hello world'), 'world');
    assert.equal(doneRemainder(' Hello', 'Hello world'), ' world');
    assert.equal(doneRemainder('Hello ', 'world'), 'world');
    assert.equal(doneRemainder('Hello', ''), '');

    assert.equal(agyToolStatus('view_file', { AbsolutePath: '/lib/doc/slides/012.png' }, '/lib/doc'), '파일 읽는 중: slides/012.png');
    assert.equal(agyToolStatus('view_file', { AbsolutePath: '/lib/other/DIGEST.md' }, '/lib/doc'), '파일 읽는 중: ../other/DIGEST.md');
    assert.equal(agyToolStatus('list_dir', { DirectoryPath: '/lib/doc/slides' }, '/lib/doc'), '파일 찾는 중: /lib/doc/slides');
    assert.equal(agyToolStatus('run_command', { CommandLine: 'ls' }, '/lib/doc'), '명령 실행 중: ls');
    assert.equal(agyToolStatus('search_web', {}, '/lib/doc'), '웹 검색 중…');
    assert.equal(agyToolStatus('', {}, '/lib/doc'), '도구 사용 중: 알 수 없음');
  });

  test('classifyAgyFailure: a missing conversation only means a lost one when resuming', () => {
    assert.equal(classifyAgyFailure('conversation abc not found', true), 'resume_invalid');
    assert.equal(classifyAgyFailure('conversation abc not found', false), 'other');
    assert.equal(classifyAgyFailure('Error: authentication required', false), 'auth');
    assert.equal(classifyAgyFailure('The input token count (2000000) exceeds the maximum number of tokens allowed', false), 'context_overflow');
    assert.equal(classifyAgyFailure('invalid model selection (--model x)', true), 'model_unavailable');
    assert.equal(classifyAgyFailure('stream disconnected', false), 'other');
  });

  test('detect: the version, signed in, and the models of `agy models` after the CLI default', FAKE_CLI, async () => {
    const log = path.join(workDir, 'models.log');
    process.env.FAKE_AGY_MODELS_LOG = log;
    assert.deepEqual(await agyProvider.detect(), {
      available: true,
      version: '9.9.9',
      models: [
        { id: '', label: 'agy 기본값' },
        { id: 'gemini-fake-high', label: 'Gemini Fake (High)' },
        { id: 'gemini-fake-low', label: 'Gemini Fake (Low)' },
        { id: 'claude-fake-thinking', label: 'Claude Fake (Thinking)' },
      ],
    });
    await agyProvider.detect();
    assert.equal(fs.readFileSync(log, 'utf8').trim().split('\n').length, 1, '`agy models` is read once per CLI');
  });

  test('detect: signed out → unavailable with how to sign in, and the models are never listed', FAKE_CLI, async () => {
    const log = path.join(workDir, 'models.log');
    process.env.FAKE_AGY_MODELS_LOG = log;
    process.env.FAKE_AGY_LOGIN = 'out';
    const out = await agyProvider.detect();
    assert.equal(out.available, false);
    assert.equal(out.version, '9.9.9');
    assert.match(out.reason ?? '', /로그인되어 있지 않습니다[\s\S]*agy login/);
    assert.equal(fs.existsSync(log), false);
    // Signed out, but another sign-in is set up: not known to be unusable.
    process.env.AGY_ADC_AUTH = 'true';
    assert.equal((await agyProvider.detect()).available, true);
    delete process.env.AGY_ADC_AUTH;
    process.env.GEMINI_API_KEY = 'k';
    assert.equal(await agyLoginStatus(FAKE_AGY), 'unknown');
  });

  test('detect: a CLI without `login --status` is available with the default model only; a missing CLI is not', FAKE_CLI, async () => {
    process.env.FAKE_AGY_LOGIN = 'old';
    assert.deepEqual(await agyProvider.detect(), { available: true, version: '9.9.9', models: [{ id: '', label: 'agy 기본값' }] });
    process.env.AGY_BIN = path.join(workDir, 'missing-agy');
    const missing = await agyProvider.detect();
    assert.equal(missing.available, false);
    assert.match(missing.reason ?? '', /agy CLI를 찾을 수 없습니다[\s\S]*antigravity\.google\/cli\/install/);
  });

  test('agyModels: a failed or timed-out read is not cached; a list is, per CLI and version', FAKE_CLI, async () => {
    const log = path.join(workDir, 'models.log');
    process.env.FAKE_AGY_MODELS_LOG = log;
    process.env.FAKE_AGY_MODELS = 'fail';
    assert.equal(await agyModels(FAKE_AGY, '9.9.9'), null);
    process.env.FAKE_AGY_MODELS = 'hang';
    assert.equal(await agyModels(FAKE_AGY, '9.9.9', 300), null);
    delete process.env.FAKE_AGY_MODELS;
    assert.equal((await agyModels(FAKE_AGY, '9.9.9'))?.length, 3);
    assert.equal((await agyModels(FAKE_AGY, '9.9.9'))?.length, 3);
    assert.equal(fs.readFileSync(log, 'utf8').trim().split('\n').length, 3);
    await agyModels(FAKE_AGY, '9.9.10');
    assert.equal(fs.readFileSync(log, 'utf8').trim().split('\n').length, 4, 'another version is read again');
  });

  test('parseAgyModels: "slug  Display Name" lines; headers, colors, bad names and duplicates skipped', () => {
    assert.deepEqual(
      parseAgyModels('\x1b[1mSLUG              NAME\x1b[0m\ngemini-4-neon-high    Gemini 4 Neon (High)\r\n  gemini-3.8-flash-high\n-x   Evil\n\ngemini-4-neon-high  Again\n'),
      [
        { id: 'gemini-4-neon-high', label: 'Gemini 4 Neon (High)' },
        { id: 'gemini-3.8-flash-high', label: 'gemini-3.8-flash-high' },
      ],
    );
    assert.equal(parseAgyModels(''), null);
    assert.equal(parseAgyModels('No models available for your account.'), null, 'a sentence is not a list');
  });
});

// ---------------------------------------------------------------------------
// Mock HTTP server for the API providers
// ---------------------------------------------------------------------------

interface CapturedRequest {
  method: string;
  url: string;
  headers: http.IncomingHttpHeaders;
  body: any;
}

type MockHandler = (req: CapturedRequest, res: http.ServerResponse) => void;

let server: http.Server;
let baseUrl = '';
let handler: MockHandler = (_req, res) => res.writeHead(500).end();
const requests: CapturedRequest[] = [];
const openSockets = new Set<import('node:net').Socket>();

before(async () => {
  server = http.createServer((req, res) => {
    let raw = '';
    req.setEncoding('utf8');
    req.on('data', (c) => (raw += c));
    req.on('end', () => {
      const captured: CapturedRequest = {
        method: req.method ?? '',
        url: req.url ?? '',
        headers: req.headers,
        body: raw ? JSON.parse(raw) : null,
      };
      requests.push(captured);
      handler(captured, res);
    });
  });
  server.on('connection', (s) => {
    openSockets.add(s);
    s.on('close', () => openSockets.delete(s));
  });
  await new Promise<void>((resolve) => server.listen(0, '127.0.0.1', resolve));
  baseUrl = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
});

after(async () => {
  for (const s of openSockets) s.destroy();
  await new Promise<void>((resolve) => server.close(() => resolve()));
});

beforeEach(() => {
  requests.length = 0;
});

function sse(res: http.ServerResponse, events: Array<[string, unknown]>, keepOpen = false): void {
  res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
  for (const [event, data] of events) res.write(`event: ${event}\ndata: ${JSON.stringify(data)}\n\n`);
  if (!keepOpen) res.end();
}

// ---------------------------------------------------------------------------
// anthropic-api
// ---------------------------------------------------------------------------

function anthropicEvents(stopReason = 'end_turn', text = ['안녕', '하세요']): Array<[string, unknown]> {
  return [
    [
      'message_start',
      {
        type: 'message_start',
        message: {
          id: 'msg_1',
          type: 'message',
          role: 'assistant',
          model: 'claude-opus-5',
          content: [],
          stop_reason: null,
          stop_sequence: null,
          usage: { input_tokens: 10, cache_creation_input_tokens: 2000, cache_read_input_tokens: 30000, output_tokens: 1 },
        },
      },
    ],
    ['content_block_start', { type: 'content_block_start', index: 0, content_block: { type: 'thinking', thinking: '', signature: '' } }],
    ['content_block_stop', { type: 'content_block_stop', index: 0 }],
    ['content_block_start', { type: 'content_block_start', index: 1, content_block: { type: 'text', text: '' } }],
    ...text.map((t): [string, unknown] => [
      'content_block_delta',
      { type: 'content_block_delta', index: 1, delta: { type: 'text_delta', text: t } },
    ]),
    ['content_block_stop', { type: 'content_block_stop', index: 1 }],
    [
      'message_delta',
      {
        type: 'message_delta',
        delta: { stop_reason: stopReason, stop_sequence: null, stop_details: stopReason === 'refusal' ? { type: 'refusal', category: 'cyber', explanation: null } : null },
        usage: { output_tokens: 5, output_tokens_details: { thinking_tokens: 3 } },
      },
    ],
    ['message_stop', { type: 'message_stop' }],
  ];
}

describe('anthropic-api provider', () => {
  beforeEach(() => {
    process.env.ANTHROPIC_API_KEY = 'test-key';
    process.env.ANTHROPIC_BASE_URL = baseUrl;
  });

  test('streams a turn: request shape (history, base64 images, cache breakpoints, fallbacks)', async () => {
    handler = (_req, res) => sse(res, anthropicEvents());
    const history: ProviderRunInput['history'] = [
      { role: 'user', parts: [{ type: 'text', text: 'deck' }, { type: 'image', path: sheetPng, detail: 'low', label: 'Slides 1–4 overview' }] },
      { role: 'assistant', parts: [{ type: 'text', text: '개요' }] },
    ];
    const out = await run(anthropicApiProvider, { history, resume: {} });
    assert.ifError(out.error);

    assert.equal(requests.length, 1);
    const req = requests[0];
    assert.equal(req.method, 'POST');
    assert.match(req.url, /^\/v1\/messages/);
    assert.equal(req.headers['x-api-key'], 'test-key');
    assert.match(String(req.headers['anthropic-beta']), /server-side-fallback-2026-07-01/);

    const body = req.body;
    assert.equal(body.model, 'claude-opus-5');
    assert.equal(body.stream, true);
    assert.equal(body.system, 'SYSTEM PROMPT');
    assert.equal(body.max_tokens, 64000);
    assert.equal(body.fallbacks, 'default');
    assert.equal(body.betas, undefined, 'betas travel as a header, not in the body');
    assert.deepEqual(
      body.messages.map((m: any) => m.role),
      ['user', 'assistant', 'user'],
    );
    const [first, second, current] = body.messages;
    assert.deepEqual(first.content[1], {
      type: 'image',
      source: await inline(sheetPng),
      cache_control: { type: 'ephemeral' },
    });
    assert.equal(first.content[1].source.media_type, 'image/jpeg', 'images are re-encoded as JPEG');
    assert.equal(first.content[0].cache_control, undefined);
    assert.deepEqual(second.content, [{ type: 'text', text: '개요' }]);
    assert.equal(current.content.length, 5);
    assert.deepEqual(current.content[3].source, await inline(slidePng));
    assert.deepEqual(current.content[4], {
      type: 'text',
      text: "Student's question (about slide 3):\n이게 뭐야?",
      cache_control: { type: 'ephemeral' },
    });
    assert.equal(
      body.messages.flatMap((m: any) => m.content).filter((b: any) => b.cache_control).length,
      2,
      'exactly two cache breakpoints',
    );

    assert.deepEqual(out.deltas, ['안녕', '하세요']);
    assert.equal(out.result?.text, '안녕하세요');
    assert.deepEqual(out.result?.resume, {});
    assert.deepEqual(out.statuses, ['생각하는 중…']);
  });

  test('token usage: live from message_start / message_delta, then the final message (cache counted in the input)', async () => {
    handler = (_req, res) => sse(res, anthropicEvents());
    const usages: TokenUsage[] = [];
    const out = await run(anthropicApiProvider, { onUsage: (u) => usages.push(u) });
    assert.ifError(out.error);
    const input = { input: 32_010, cachedInput: 30_000, cacheWrite: 2_000 };
    const total = { ...input, output: 5, reasoning: 3 };
    assert.deepEqual(usages, [{ ...input, output: 1 }, total, total]);
    assert.deepEqual(out.result?.usage, total);
    assert.equal(out.result?.limits, undefined, 'API keys have no subscription limits');
  });

  test('first turn has a single breakpoint; non-Opus models get no fallbacks', async () => {
    const params = await buildAnthropicRequest({ systemPrompt: 's', parts: parts(), history: [], model: 'claude-haiku-4-5' });
    assert.equal(params.messages.length, 1);
    const content = params.messages[0].content as any[];
    assert.deepEqual(content.map((b) => Boolean(b.cache_control)), [false, false, false, false, true]);
    assert.equal(params.fallbacks, undefined);
    assert.equal(params.betas, undefined);
  });

  test('a refusal rejects', async () => {
    handler = (_req, res) => sse(res, anthropicEvents('refusal', ['부분']));
    const out = await run(anthropicApiProvider);
    assert.match(out.error?.message ?? '', /거절/);
  });

  test('HTTP errors become readable errors', async () => {
    handler = (_req, res) => {
      res.writeHead(401, { 'content-type': 'application/json' });
      res.end(JSON.stringify({ type: 'error', error: { type: 'authentication_error', message: 'invalid x-api-key' } }));
    };
    const out = await run(anthropicApiProvider);
    assert.match(out.error?.message ?? '', /ANTHROPIC_API_KEY/);
    assert.notEqual(out.error?.name, 'AbortError');
  });

  test('abort rejects with AbortError', async () => {
    handler = (_req, res) => sse(res, anthropicEvents().slice(0, 5), true);
    const out = await run(anthropicApiProvider, {}, (_t, controller) => controller.abort());
    assert.equal(out.error?.name, 'AbortError');
  });

  test('unavailable without an API key', async () => {
    delete process.env.ANTHROPIC_API_KEY;
    const detected = await anthropicApiProvider.detect();
    assert.equal(detected.available, false);
    assert.match(detected.reason ?? '', /ANTHROPIC_API_KEY/);
    const out = await run(anthropicApiProvider);
    assert.match(out.error?.message ?? '', /ANTHROPIC_API_KEY/);
  });

  test('a server-side fallback keeps the partial answer, which the fallback model continues', () => {
    const deltas: string[] = [];
    const statuses: string[] = [];
    const state = new AnthropicStreamState((t) => deltas.push(t), (t) => statuses.push(t));
    const events: any[] = [
      { type: 'content_block_start', index: 0, content_block: { type: 'text', text: '' } },
      { type: 'content_block_delta', index: 0, delta: { type: 'text_delta', text: 'First half of the explanation, ' } },
      { type: 'content_block_stop', index: 0 },
      { type: 'content_block_start', index: 1, content_block: { type: 'fallback', from: { model: 'claude-opus-5' }, to: { model: 'claude-opus-4-8' } } },
      { type: 'content_block_stop', index: 1 },
      { type: 'content_block_start', index: 2, content_block: { type: 'text', text: '' } },
      { type: 'content_block_delta', index: 2, delta: { type: 'text_delta', text: 'second half.' } },
      { type: 'content_block_stop', index: 2 },
      // A later text block of the same model is still a new paragraph.
      { type: 'content_block_start', index: 3, content_block: { type: 'text', text: '' } },
      { type: 'content_block_delta', index: 3, delta: { type: 'text_delta', text: 'P.S.' } },
    ];
    for (const event of events) state.handle(event);
    assert.equal(state.text, 'First half of the explanation, second half.\n\nP.S.');
    assert.equal(deltas.join(''), state.text, 'the saved text equals what was streamed');
    assert.deepEqual(statuses, ['다른 모델이 이어서 답변하는 중…']);
  });

  test('API errors are classified: 413 / prompt too long → context_overflow, unknown model, login', async () => {
    const respond = (status: number, type: string, message: string) => {
      handler = (_req, res) => {
        res.writeHead(status, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ type: 'error', error: { type, message } }));
      };
    };
    const history: ProviderRunInput['history'] = [
      { role: 'user', parts: [{ type: 'text', text: 'deck' }] },
      { role: 'assistant', parts: [{ type: 'text', text: '개요' }] },
    ];
    const failure = async () => {
      const out = await run(anthropicApiProvider, { history, resume: {} });
      return { kind: providerErrorKind(out.error), message: out.error?.message ?? '' };
    };
    respond(413, 'request_too_large', 'Request exceeds the maximum allowed number of bytes.');
    assert.equal((await failure()).kind, 'context_overflow');
    respond(400, 'invalid_request_error', 'prompt is too long: 212000 tokens > 200000 maximum');
    const f = await failure();
    assert.equal(f.kind, 'context_overflow');
    assert.match(f.message, /prompt is too long/);
    respond(404, 'not_found_error', 'model: claude-nope');
    assert.equal((await failure()).kind, 'model_unavailable');
    respond(401, 'authentication_error', 'invalid x-api-key');
    assert.equal((await failure()).kind, 'auth');
    respond(400, 'invalid_request_error', 'messages: roles must alternate between "user" and "assistant"');
    assert.equal((await failure()).kind, 'other');
    assert.equal(classifyAnthropicError(400, 'input length and `max_tokens` exceed context limit'), 'context_overflow');
    assert.equal(classifyAnthropicError(403, 'Access to this model requires an access grant'), 'model_unavailable');
  });

  test('a continued conversation too large for the model fails before calling the API', async () => {
    handler = (_req, res) => sse(res, anthropicEvents());
    const history: ProviderRunInput['history'] = [
      { role: 'user', parts: [{ type: 'text', text: 'x'.repeat(700_000) }] }, // ~200K tokens
      { role: 'assistant', parts: [{ type: 'text', text: '개요' }] },
    ];
    const out = await run(anthropicApiProvider, { history, resume: {}, model: 'claude-haiku-4-5' });
    assert.equal(providerErrorKind(out.error), 'context_overflow');
    assert.match(out.error?.message ?? '', /200K/);
    assert.equal(requests.length, 0, 'nothing was sent');
    // The same conversation fits a model with a 1M-token window.
    const ok = await run(anthropicApiProvider, { history, resume: {}, model: 'claude-opus-5' });
    assert.ifError(ok.error);
    assert.equal(requests.length, 1);
  });

  test('checkAnthropicRequest: bytes are always checked, the token estimate only for a continued conversation', () => {
    const params = (content: any[], model = 'claude-haiku-4-5') =>
      ({ model, max_tokens: 10, system: 's', messages: [{ role: 'user', content }] }) as any;
    const text = (n: number) => [{ type: 'text', text: 'x'.repeat(n) }];
    const isOverflow = (err: unknown) => providerErrorKind(err) === 'context_overflow';
    assert.doesNotThrow(() => checkAnthropicRequest(params(text(10)), true));
    assert.doesNotThrow(() => checkAnthropicRequest(params(text(700_000)), false), 'a first turn is left to the API');
    assert.throws(() => checkAnthropicRequest(params(text(700_000)), true), isOverflow);
    assert.doesNotThrow(() => checkAnthropicRequest(params(text(700_000), 'claude-sonnet-5'), true));
    const images = (n: number) => Array.from({ length: n }, () => ({ type: 'image', source: { type: 'base64', media_type: 'image/jpeg', data: 'AA' } }));
    assert.doesNotThrow(() => checkAnthropicRequest(params(images(90)), true));
    assert.throws(() => checkAnthropicRequest(params(images(120)), true), isOverflow);
    assert.throws(
      () => checkAnthropicRequest(params(text(MAX_REQUEST_BYTES + 1), 'claude-opus-5'), false),
      (err: Error) => isOverflow(err) && /32 MB/.test(err.message),
    );
    assert.equal(anthropicContextWindow('claude-haiku-4-5'), 200_000);
    assert.equal(anthropicContextWindow('claude-opus-5'), 1_000_000);
    assert.equal(anthropicContextWindow('claude-opus-4-8'), 1_000_000);
    assert.equal(anthropicContextWindow('some-gateway-model'), 200_000);
  });

  test('stop_reason model_context_window_exceeded: context_overflow without an answer, else the partial answer', async () => {
    const history: ProviderRunInput['history'] = [
      { role: 'user', parts: [{ type: 'text', text: 'deck' }] },
      { role: 'assistant', parts: [{ type: 'text', text: '개요' }] },
    ];
    handler = (_req, res) => sse(res, anthropicEvents('model_context_window_exceeded', []));
    const empty = await run(anthropicApiProvider, { history, resume: {} });
    assert.equal(providerErrorKind(empty.error), 'context_overflow');
    handler = (_req, res) => sse(res, anthropicEvents('model_context_window_exceeded', ['부분']));
    const partial = await run(anthropicApiProvider, { history, resume: {} });
    assert.ifError(partial.error);
    assert.equal(partial.result?.text, '부분');
    assert.ok(partial.statuses.some((s) => /컨텍스트/.test(s)));
  });
});

// ---------------------------------------------------------------------------
// openai-api
// ---------------------------------------------------------------------------

function openaiEvents(id = 'resp_2'): Array<[string, unknown]> {
  const response = { id, object: 'response', status: 'in_progress', output: [] };
  return [
    ['response.created', { type: 'response.created', sequence_number: 0, response }],
    [
      'response.output_item.added',
      { type: 'response.output_item.added', sequence_number: 1, output_index: 0, item: { type: 'reasoning', id: 'rs_1', summary: [] } },
    ],
    [
      'response.output_text.delta',
      { type: 'response.output_text.delta', sequence_number: 2, item_id: 'msg_1', output_index: 1, content_index: 0, delta: 'Hel', logprobs: [] },
    ],
    [
      'response.output_text.delta',
      { type: 'response.output_text.delta', sequence_number: 3, item_id: 'msg_1', output_index: 1, content_index: 0, delta: 'lo', logprobs: [] },
    ],
    [
      'response.completed',
      {
        type: 'response.completed',
        sequence_number: 4,
        response: {
          ...response,
          status: 'completed',
          usage: {
            input_tokens: 1200,
            input_tokens_details: { cached_tokens: 1024 },
            output_tokens: 300,
            output_tokens_details: { reasoning_tokens: 200 },
            total_tokens: 1500,
          },
        },
      },
    ],
  ];
}

describe('openai-api provider', () => {
  beforeEach(() => {
    process.env.OPENAI_API_KEY = 'test-key';
    process.env.OPENAI_BASE_URL = `${baseUrl}/v1`;
  });

  test('streams a turn: request shape and previous_response_id continuation', async () => {
    handler = (_req, res) => sse(res, openaiEvents());
    const out = await run(openaiApiProvider, { resume: { previousResponseId: 'resp_1' } });
    assert.ifError(out.error);

    assert.equal(requests.length, 1);
    const req = requests[0];
    assert.equal(req.url, '/v1/responses');
    assert.equal(req.headers.authorization, 'Bearer test-key');
    const body = req.body;
    assert.equal(body.model, 'gpt-5');
    assert.equal(body.instructions, 'SYSTEM PROMPT');
    assert.equal(body.previous_response_id, 'resp_1');
    assert.equal(body.store, true);
    assert.equal(body.stream, true);
    assert.equal(body.input.length, 1);
    assert.equal(body.input[0].role, 'user');
    assert.deepEqual(body.input[0].content[0], { type: 'input_text', text: 'Overview image: slides 1–4' });
    const sheet = await inline(sheetPng);
    assert.deepEqual(body.input[0].content[1], {
      type: 'input_image',
      image_url: `data:image/jpeg;base64,${sheet.data}`,
      detail: 'low',
    });
    assert.equal(body.input[0].content[3].detail, 'high');

    assert.deepEqual(out.deltas, ['Hel', 'lo']);
    assert.equal(out.result?.text, 'Hello');
    assert.deepEqual(out.result?.resume, { previousResponseId: 'resp_2' });
    assert.deepEqual(out.statuses, ['생각하는 중…']);
    // Cached and reasoning tokens are parts of the input and output counts.
    assert.deepEqual(out.result?.usage, { input: 1200, cachedInput: 1024, output: 300, reasoning: 200 });
  });

  test('a new conversation has no previous_response_id; OPENAI_MODEL sets the default model', async () => {
    process.env.OPENAI_MODEL = 'gpt-test';
    const params = await buildOpenAIRequest({ systemPrompt: 's', parts: parts(), resume: null, model: '' });
    assert.equal(params.previous_response_id, undefined);
    assert.equal(params.model, 'gpt-test');
    assert.equal(params.store, true);
    assert.equal(openaiApiProvider.defaultModel, 'gpt-test');
  });

  test('ephemeral runs are not stored; extraReadDirs is ignored', async () => {
    handler = (_req, res) => sse(res, openaiEvents('resp_9'));
    const out = await run(openaiApiProvider, { ephemeral: true, extraReadDirs: ['/library/other'] });
    assert.ifError(out.error);
    assert.equal(requests[0].body.store, false);
    assert.equal(JSON.stringify(requests[0].body).includes('/library/other'), false);
    assert.deepEqual(out.result?.resume, { previousResponseId: 'resp_9' });
  });

  test('response.failed rejects', async () => {
    handler = (_req, res) =>
      sse(res, [
        openaiEvents()[0],
        ['response.failed', { type: 'response.failed', sequence_number: 1, response: { id: 'resp_2', status: 'failed', error: { code: 'server_error', message: 'model exploded' } } }],
      ]);
    const out = await run(openaiApiProvider);
    assert.match(out.error?.message ?? '', /model exploded/);
  });

  test('an error event rejects', async () => {
    handler = (_req, res) => sse(res, [openaiEvents()[0], ['error', { type: 'error', sequence_number: 1, code: 'boom', message: 'stream broke', param: null }]]);
    const out = await run(openaiApiProvider);
    assert.match(out.error?.message ?? '', /stream broke/);
  });

  test('abort rejects with AbortError', async () => {
    handler = (_req, res) => sse(res, openaiEvents().slice(0, 3), true);
    const out = await run(openaiApiProvider, {}, (_t, controller) => controller.abort());
    assert.equal(out.error?.name, 'AbortError');
  });

  test('an expired previous_response_id is resume_invalid (400 or 404); overflow, model and login errors', async () => {
    const respond = (status: number, error: Record<string, unknown>) => {
      handler = (_req, res) => {
        res.writeHead(status, { 'content-type': 'application/json' });
        res.end(JSON.stringify({ error: { type: 'invalid_request_error', param: null, code: null, ...error } }));
      };
    };
    const failure = async (resume: string | null) => {
      const out = await run(openaiApiProvider, { resume: resume ? { previousResponseId: resume } : null });
      assert.ok(out.error instanceof ProviderError, String(out.error));
      return { kind: providerErrorKind(out.error), message: out.error.message };
    };
    respond(400, { message: "Previous response with id 'resp_1' not found.", param: 'previous_response_id', code: 'previous_response_not_found' });
    let f = await failure('resp_1');
    assert.equal(f.kind, 'resume_invalid');
    assert.match(f.message, /만료/);
    respond(404, { message: "Previous response with id 'resp_1' not found." });
    assert.equal((await failure('resp_1')).kind, 'resume_invalid');
    respond(400, {
      message: 'Your input exceeds the context window of this model. Please adjust your input and try again.',
      param: 'input',
      code: 'context_length_exceeded',
    });
    assert.equal((await failure('resp_1')).kind, 'context_overflow');
    respond(404, { message: 'The model `gpt-nope` does not exist or you do not have access to it.', code: 'model_not_found' });
    f = await failure(null);
    assert.equal(f.kind, 'model_unavailable');
    respond(401, { message: 'Incorrect API key provided.', code: 'invalid_api_key' });
    f = await failure(null);
    assert.equal(f.kind, 'auth');
    assert.match(f.message, /OPENAI_API_KEY/);
    respond(400, { message: 'Invalid value for temperature.' });
    assert.equal((await failure(null)).kind, 'other');
  });

  test('a response.failed event with context_length_exceeded is context_overflow', async () => {
    handler = (_req, res) =>
      sse(res, [
        openaiEvents()[0],
        [
          'response.failed',
          {
            type: 'response.failed',
            sequence_number: 1,
            response: { id: 'resp_2', status: 'failed', error: { code: 'context_length_exceeded', message: 'Input too long.' } },
          },
        ],
      ]);
    const out = await run(openaiApiProvider, { resume: { previousResponseId: 'resp_1' } });
    assert.equal(providerErrorKind(out.error), 'context_overflow');
  });

  test('classifyOpenAIError: a previous-response error only means a lost conversation when continuing one', () => {
    const lost = { status: 404, message: "Previous response with id 'resp_1' not found." };
    assert.equal(classifyOpenAIError(lost, true), 'resume_invalid');
    assert.notEqual(classifyOpenAIError(lost, false), 'resume_invalid');
    assert.equal(classifyOpenAIError({ status: 413, message: 'Request Entity Too Large' }, true), 'context_overflow');
    assert.equal(classifyOpenAIError({ status: 429, message: 'Rate limit reached' }, true), 'other');
  });
});

// ---------------------------------------------------------------------------
// registry
// ---------------------------------------------------------------------------

describe('codex model catalog', () => {
  const model = (slug: string, efforts: string[], extra: Partial<CodexCatalogModel> = {}): CodexCatalogModel => ({
    slug,
    displayName: slug.toUpperCase(),
    description: '',
    visible: true,
    priority: 1,
    efforts: efforts.map((id) => ({ id, description: `${id}!` })),
    ...extra,
  });

  beforeEach(() => {
    clearCodexCatalogCache();
  });

  test('parseCodexCatalog: models with their levels; bad names, bad levels and duplicates are skipped', () => {
    assert.equal(parseCodexCatalog('nope'), null);
    assert.equal(parseCodexCatalog('{"data": []}'), null);
    assert.equal(parseCodexCatalog('null'), null);
    assert.deepEqual(parseCodexCatalog('{"models": []}'), []);
    const parsed = parseCodexCatalog(
      JSON.stringify({
        models: [
          {
            slug: 'gpt-a',
            display_name: ' GPT A ',
            description: 'A\nmodel',
            visibility: 'list',
            priority: 3,
            supported_reasoning_levels: [
              { effort: 'low', description: 'Fast' },
              { effort: 'low', description: 'again' },
              { effort: 'Bad Level' },
              { effort: 'high' },
              'x',
            ],
          },
          { slug: 'gpt-b', visibility: 'hide' },
          { slug: '-x' },
          { slug: 'with space' },
          { display_name: 'no slug' },
          'junk',
        ],
      }),
    );
    assert.deepEqual(parsed, [
      {
        slug: 'gpt-a',
        displayName: 'GPT A',
        description: 'A model',
        visible: true,
        priority: 3,
        efforts: [
          { id: 'low', description: 'Fast' },
          { id: 'high', description: '' },
        ],
      },
      { slug: 'gpt-b', displayName: 'gpt-b', description: '', visible: false, priority: Number.POSITIVE_INFINITY, efforts: [] },
    ]);
  });

  test('codexModelChoices: default first, listed models by priority, levels weakest first (unknown ones last)', () => {
    const catalog = [
      model('b', ['high', 'low', 'turbo'], { priority: 2, description: 'B!' }),
      model('a', ['medium', 'low'], { priority: 1 }),
      model('hidden', ['minimal', 'low'], { visible: false, priority: 0 }),
    ];
    const choices = codexModelChoices(catalog, null);
    assert.deepEqual(choices.models, [
      { id: '', label: 'Codex 설정 기본값', efforts: ['low'] },
      { id: 'a', label: 'A', efforts: ['medium', 'low'] },
      { id: 'b', label: 'B', description: 'B!', efforts: ['high', 'low', 'turbo'] },
    ]);
    assert.deepEqual(
      choices.efforts.map((e) => [e.id, e.label, e.description]),
      [
        ['low', '낮음', 'low!'],
        ['medium', '보통', 'medium!'],
        ['high', '높음', 'high!'],
        ['turbo', 'turbo', 'turbo!'],
      ],
    );
    // The config's model (hidden or not) sets the default's levels, and adds its own.
    const hidden = codexModelChoices(catalog, 'hidden');
    assert.deepEqual(hidden.models[0], { id: '', label: 'Codex 설정 기본값 (HIDDEN)', efforts: ['minimal', 'low'] });
    assert.equal(hidden.efforts[0].id, 'minimal');
    // No catalog (an old CLI): the default only, no levels.
    assert.deepEqual(codexModelChoices(null, 'gpt-x'), { models: [{ id: '', label: 'Codex 설정 기본값 (gpt-x)' }], efforts: [] });
    assert.deepEqual(codexModelChoices([], null), { models: [{ id: '', label: 'Codex 설정 기본값' }], efforts: [] });
  });

  test("codexConfigModel: the root table's model; none when a profile is selected", () => {
    assert.equal(codexConfigModel(''), null);
    assert.equal(codexConfigModel('model = "gpt-5.5"\nmodel_reasoning_effort = "high"\n'), 'gpt-5.5');
    assert.equal(codexConfigModel("# c\r\nmodel='o3'   # comment\r\n"), 'o3');
    assert.equal(codexConfigModel('model_reasoning_effort = "high"\n'), null);
    assert.equal(codexConfigModel('[profiles.x]\nmodel = "gpt-x"\n'), null, 'not in the root table');
    assert.equal(codexConfigModel('model = "gpt-5"\n[tui]\nmodel = "other"\n'), 'gpt-5');
    assert.equal(codexConfigModel('profile = "work"\nmodel = "gpt-5"\n'), null);
    assert.equal(codexConfigModel('model = ""\n'), null);
  });

  test('loadCodexCatalog: live, else --bundled, else null (old CLI, garbage)', FAKE_CLI, async () => {
    const log = path.join(workDir, 'catalog.log');
    process.env.FAKE_CODEX_CATALOG_LOG = log;
    const calls = () => (fs.existsSync(log) ? fs.readFileSync(log, 'utf8').trim().split('\n').map((l) => JSON.parse(l)) : []);

    assert.deepEqual((await loadCodexCatalog(FAKE_CODEX))?.map((m) => m.slug), ['gpt-fake-big', 'gpt-fake-hidden', 'gpt-fake-small']);
    assert.deepEqual(calls(), [['debug', 'models']]);

    process.env.FAKE_CODEX_CATALOG = 'live-fails';
    assert.deepEqual((await loadCodexCatalog(FAKE_CODEX))?.map((m) => m.slug), ['gpt-fake-bundled']);
    assert.deepEqual(calls().slice(1), [['debug', 'models'], ['debug', 'models', '--bundled']]);

    process.env.FAKE_CODEX_CATALOG = 'live-hangs';
    const started = Date.now();
    assert.deepEqual((await loadCodexCatalog(FAKE_CODEX, { liveMs: 400 }))?.map((m) => m.slug), ['gpt-fake-bundled']);
    assert.ok(Date.now() - started < 3_000, 'a slow live read is given up');

    for (const mode of ['unsupported', 'garbage']) {
      process.env.FAKE_CODEX_CATALOG = mode;
      assert.equal(await loadCodexCatalog(FAKE_CODEX), null, mode);
    }
    assert.equal(await loadCodexCatalog(path.join(workDir, 'no-codex')), null);

    // Detection of a CLI without a catalog: available, the config default only, no levels.
    process.env.CODEX_BIN = FAKE_CODEX;
    process.env.FAKE_CODEX_CATALOG = 'unsupported';
    assert.deepEqual(await codexProvider.detect(), {
      available: true,
      version: 'codex-cli 9.9.9',
      models: [{ id: '', label: 'Codex 설정 기본값' }],
      efforts: [],
    });
  });

  test('codexCatalog: read once per CLI and version, re-read in the background once stale', FAKE_CLI, async () => {
    const log = path.join(workDir, 'catalog.log');
    process.env.FAKE_CODEX_CATALOG_LOG = log;
    const count = () => (fs.existsSync(log) ? fs.readFileSync(log, 'utf8').trim().split('\n').length : 0);

    const [first, concurrent] = await Promise.all([codexCatalog(FAKE_CODEX, 'v1'), codexCatalog(FAKE_CODEX, 'v1')]);
    assert.equal(count(), 1, 'concurrent callers share one read');
    assert.equal(first, concurrent);
    assert.equal(await codexCatalog(FAKE_CODEX, 'v1'), first);
    assert.equal(count(), 1);

    // Stale: the old catalog is returned at once while it is re-read; a failed re-read keeps it.
    process.env.FAKE_CODEX_CATALOG = 'unsupported';
    const now = Date.now();
    const clock = mock.method(Date, 'now', () => now + CODEX_CATALOG_TTL_MS + 1);
    try {
      assert.equal(await codexCatalog(FAKE_CODEX, 'v1'), first);
      for (let i = 0; i < 100 && count() < 3; i++) await new Promise((resolve) => setTimeout(resolve, 20));
      assert.equal(count(), 3, 'live + bundled re-read');
      await new Promise((resolve) => setTimeout(resolve, 20));
      assert.equal(await codexCatalog(FAKE_CODEX, 'v1'), first);
    } finally {
      clock.mock.restore();
    }

    // Another version (an updated CLI) is read again.
    process.env.FAKE_CODEX_CATALOG = 'live-fails';
    assert.deepEqual((await codexCatalog(FAKE_CODEX, 'v2'))?.map((m) => m.slug), ['gpt-fake-bundled']);
  });
});

describe('provider registry', () => {
  test('lists the five providers and their availability (never throws)', FAKE_CLI, async () => {
    process.env.CLAUDE_BIN = FAKE_CLAUDE;
    process.env.CODEX_BIN = path.join(workDir, 'no-codex-here');
    process.env.AGY_BIN = FAKE_AGY;
    clearAgyModelsCache();
    process.env.OPENAI_API_KEY = 'k';
    clearProviderInfoCache();

    assert.deepEqual(listProviders().map((p) => p.id), ['claude-code', 'codex', 'agy', 'anthropic-api', 'openai-api']);
    assert.equal(getProvider('agy'), agyProvider);
    assert.equal(getProvider('codex'), codexProvider);
    assert.equal(getProvider('nope' as any), undefined);

    const infos = await providerInfos();
    const byId = Object.fromEntries(infos.map((i) => [i.id, i]));
    assert.equal(byId['claude-code'].available, true);
    assert.equal(byId['claude-code'].version, '9.9.9 (Claude Code fake)');
    assert.equal(byId['claude-code'].kind, 'cli');
    assert.equal(byId['codex'].available, false);
    assert.match(byId['codex'].reason ?? '', /codex/);
    assert.equal(byId['anthropic-api'].available, false);
    assert.equal(byId['openai-api'].available, true);
    assert.equal(byId['anthropic-api'].defaultModel, 'claude-opus-5');
    assert.ok(byId['claude-code'].models.some((m) => m.id === 'sonnet'));
    assert.deepEqual(byId['claude-code'].efforts, CLAUDE_EFFORTS);
    assert.deepEqual(byId['claude-code'].models.find((m) => m.id === 'haiku')?.efforts, []);
    // Codex without a CLI: the static default only; API providers offer no effort levels.
    assert.deepEqual(byId['codex'].models, [{ id: '', label: 'Codex 설정 기본값' }]);
    // agy: its models (the slugs name the effort level), no effort choice.
    assert.equal(byId['agy'].available, true);
    assert.equal(byId['agy'].kind, 'cli');
    assert.deepEqual(byId['agy'].models.map((m) => m.id), ['', 'gemini-fake-high', 'gemini-fake-low', 'claude-fake-thinking']);
    for (const id of ['codex', 'agy', 'anthropic-api', 'openai-api']) assert.equal(byId[id].efforts, undefined, id);

    // Cached: a changed environment is not re-detected within the TTL.
    delete process.env.OPENAI_API_KEY;
    const again = await providerInfos();
    assert.equal(again.find((i) => i.id === 'openai-api')?.available, true);
    clearProviderInfoCache();
    const fresh = await providerInfos();
    assert.equal(fresh.find((i) => i.id === 'openai-api')?.available, false);
    clearProviderInfoCache();
  });

  test("the Codex models and effort levels are the catalog's (copies)", FAKE_CLI, async () => {
    process.env.CLAUDE_BIN = FAKE_CLAUDE;
    process.env.CODEX_BIN = FAKE_CODEX;
    clearCodexCatalogCache();
    clearProviderInfoCache();
    const codex = (await providerInfos()).find((i) => i.id === 'codex')!;
    assert.equal(codex.available, true);
    assert.deepEqual(codex.models, FAKE_CODEX_MODELS);
    assert.deepEqual(codex.efforts?.map((e) => e.id), FAKE_CODEX_EFFORTS);
    codex.models[2].efforts?.push('mutated');
    codex.efforts![0].label = 'mutated';
    const again = (await providerInfos()).find((i) => i.id === 'codex')!;
    assert.deepEqual(again.models, FAKE_CODEX_MODELS);
    assert.equal(again.efforts?.[0].label, '낮음');
    clearProviderInfoCache();
  });
});

describe('attachments in provider requests (DESIGN §21)', () => {
  let attachDir = '';
  before(() => {
    attachDir = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'easy-study-attach-provider-')), 'doc-abc123', 'attachments');
    fs.mkdirSync(attachDir, { recursive: true });
  });
  after(() => fs.rmSync(path.dirname(path.dirname(attachDir)), { recursive: true, force: true }));

  test('loadInlineImage sends an attachment as stored, with its own media type (never re-encoded)', async () => {
    clearInlineImageCache();
    // Larger than the inline limits on purpose: re-encoding would have made a downscaled JPEG of it.
    const wide = await sharp({ create: { width: 2000, height: 20, channels: 3, background: '#224466' } }).png().toBuffer();
    const pngFile = path.join(attachDir, 'att-00000000000000a1.png');
    const jpgFile = path.join(attachDir, 'att-00000000000000b2.jpg');
    fs.writeFileSync(pngFile, wide);
    fs.writeFileSync(jpgFile, 'stored jpeg bytes');
    assert.deepEqual(await loadInlineImage(pngFile), { mediaType: 'image/png', data: wide.toString('base64') });
    assert.deepEqual(await loadInlineImage(jpgFile), { mediaType: 'image/jpeg', data: Buffer.from('stored jpeg bytes').toString('base64') });
    await assert.rejects(loadInlineImage(path.join(attachDir, 'att-00000000000000ff.png')), /읽을 수 없습니다/);
  });

  test('anthropic-api: attachments are image blocks, and the preflight counts each of them', async () => {
    const pngFile = path.join(attachDir, 'att-00000000000000a1.png');
    const jpgFile = path.join(attachDir, 'att-00000000000000b2.jpg');
    const text: Part = { type: 'text', text: 'The student attached 2 images to this question:' };
    const withAttachments = await buildAnthropicRequest({
      systemPrompt: 's',
      parts: [
        text,
        { type: 'image', path: pngFile, detail: 'high', label: 'Attachment 1: the region of slide 3 the student selected' },
        { type: 'image', path: jpgFile, detail: 'high', label: 'Attachment 2: an image from the student' },
      ],
      history: [],
      model: 'claude-haiku-4-5',
    });
    const blocks = withAttachments.messages[0].content as any[];
    assert.deepEqual(
      blocks.filter((b) => b.type === 'image').map((b) => b.source.media_type),
      ['image/png', 'image/jpeg'],
    );
    const without = await buildAnthropicRequest({ systemPrompt: 's', parts: [text], history: [], model: 'claude-haiku-4-5' });
    assert.equal(estimateAnthropicInputTokens(withAttachments) - estimateAnthropicInputTokens(without), 2 * 1_600);
  });
});
