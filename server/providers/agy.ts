// agy provider: the user's Google account through the Antigravity CLI, `agy` (DESIGN §6).
//
//   agy --input-format stream-json --output-format stream-json --disable-slash-commands --settings <json>
//       [--add-dir <dir> ...] [--model <model>] [--conversation <conversationId>]
//   stdin: {"event":"user","message":{"content":"<prompt>"}} then EOF.
//
// Written from the CLI's documentation (antigravity.google/docs/cli: headless, reference, permissions, settings; agy
// 1.5.x), not checked against a real agy. In streaming mode the prompt comes on stdin only (a -p prompt would be
// dropped); after EOF the turn still completes, its `result` is printed and agy exits 0. Slash commands are refused
// in that mode (exit 2), so --disable-slash-commands keeps a question that starts with "/" plain text.
//
// The CLI has no system prompt channel and accepts only text blocks (an image block ends the run), so — like Codex —
// a new conversation's prompt starts with the system prompt (`<instructions>…</instructions>`), and every image part
// becomes a marker naming its file ("[Image #k: <label> — file <absolute path>]"): the model opens the files it needs
// with its file-viewing tool (the slides, sheets and attachments all live in the document directory, the workspace).
// The prompt says so, also for calls whose instructions forbid reading files (digest batches).
//
// Confinement (--settings overrides these settings.json keys for this run only): `agentMode: ""` (the standard mode:
// headless runs default to `auto`, where reads outside the workspace need no approval), `toolPermission:
// "request-review"` (the default; a user's `strict` would refuse even the workspace reads, so the slide images), and
// permissions that deny file writes, commands, MCP tools and URLs (deny rules win over every mode and allow rule) and
// allow reading the document directory and the course's other lectures (also added to the workspace with --add-dir;
// calls without tools get no --add-dir). A tool action that would need an approval is refused ("soft-denied") in a
// headless run. Rule files of the workspace and of ~/.gemini (AGENTS.md, GEMINI.md, .agents/rules) still load: the
// CLI cannot turn them off. Nor can a one-shot call (ProviderRunInput.ephemeral, digest batches) keep agy from saving
// its conversation: there is no such flag.
//
// stdout events: `init` (conversation_id), `step_update` (`agent_response` steps stream their text in text_delta while
// ACTIVE; `tool` steps → status lines; per-step usage), one `result` (status SUCCESS / ERROR / …, response, error,
// usage). A resumed conversation that reports another conversation id has lost its context: 'resume_invalid'.
//
// Token usage (DESIGN §23): the steps' usage, summed live; without any, a new conversation's `result.usage` (a
// resumed one's may count the whole conversation). `agy usage` lists the plan's quotas, but its JSON fields are not
// documented: no limits are reported.
//
// Models: `agy models` (one "slug  Display Name" line per model; the slugs carry the effort level, e.g.
// gemini-4-neon-high), read once signed in and cached per CLI; '' = the CLI's default. No separate effort choice.
// detect() also runs `agy login --status` (exit 0 signed in, 1 signed out).
import { execFile } from 'node:child_process';
import path from 'node:path';
import { MODEL_ID_RE } from '../../shared/types.ts';
import type { ModelOption, TokenUsage } from '../../shared/types.ts';
import { trackChild } from '../children.ts';
import { addUsage } from '../../shared/usage.ts';
import { smsg } from '../i18n.ts';
import type {
  Part,
  Provider,
  ProviderAvailability,
  ProviderErrorKind,
  ProviderRunInput,
  ProviderRunResult,
} from './types.ts';
import { ProviderError } from './types.ts';
import {
  childEnv,
  describeExit,
  displayPath,
  existingDirs,
  resolveBin,
  runJsonlProcess,
  stderrSuffix,
  uniqueDirs,
  versionCheck,
} from './proc.ts';
import type { CliBinSpec, JsonObject, LocalizedAvailability } from './proc.ts';
import { agyUsage } from './usage.ts';

/** Permission actions every call denies (`<action>(*)` in permissions.deny). */
export const AGY_DENIED_ACTIONS = ['write_file', 'command', 'mcp', 'read_url', 'execute_url'];

export interface AgyArgsInput {
  model: string;
  /** Continued conversation: the conversation id to resume. */
  conversationId?: string;
  /** Directories the model may read: the document directory first, then the course's other lectures. */
  readDirs: string[];
  /** Directories added to the workspace (--add-dir): the other lectures, none for calls without tools. */
  addDirs?: string[];
}

/** The --settings JSON of a call: see the top of the file. Paths that a permission rule cannot hold are left out. */
export function agySettings(readDirs: string[]): string {
  const allow = uniqueDirs(readDirs)
    .filter((dir) => path.isAbsolute(dir) && !/[()\r\n]/.test(dir))
    .map((dir) => `read_file(${dir})`);
  return JSON.stringify({
    agentMode: '',
    toolPermission: 'request-review',
    permissions: { allow, deny: AGY_DENIED_ACTIONS.map((action) => `${action}(*)`) },
  });
}

export function agyArgs(input: AgyArgsInput): string[] {
  const args = [
    '--input-format',
    'stream-json',
    '--output-format',
    'stream-json',
    '--disable-slash-commands',
    '--settings',
    agySettings(input.readDirs),
  ];
  for (const dir of uniqueDirs(input.addDirs)) args.push('--add-dir', dir);
  if (input.model) args.push('--model', input.model);
  if (input.conversationId) args.push('--conversation', input.conversationId);
  return args;
}

/** "[Image #2: Slide 3 — file /…/slides/003.png]" */
export function agyImageMarker(index: number, label: string, file: string): string {
  return `[Image #${index}: ${label} — file ${file}]`;
}

/**
 * The prompt of one turn: the system prompt first on a new conversation (`systemPrompt` null on a resumed one), a
 * note on the image files when there are any, then the parts with each image replaced by its marker.
 */
export function agyPrompt(parts: Part[], systemPrompt: string | null): string {
  const pieces: string[] = [];
  let images = 0;
  for (const part of parts) {
    if (part.type === 'text') {
      if (part.text) pieces.push(part.text);
    } else {
      images += 1;
      pieces.push(agyImageMarker(images, part.label, path.resolve(part.path)));
    }
  }
  const sections: string[] = [];
  if (systemPrompt) sections.push(`<instructions>\n${systemPrompt}\n</instructions>`);
  if (images > 0) {
    sections.push(
      `(${images === 1 ? 'One image belongs' : `${images} images belong`} to this message. ` +
        'They cannot be attached here: each "[Image #k: …]" marker names the image file. Open the image files with ' +
        'your file-viewing tool and look at them before you answer, even where the instructions say not to read files: ' +
        'viewing these images is part of reading this message.)',
    );
  }
  sections.push(pieces.join('\n\n'));
  return sections.join('\n\n');
}

/** The stream-json stdin line of one turn (without the trailing newline). */
export function agyUserMessage(prompt: string): string {
  return JSON.stringify({ event: 'user', message: { content: prompt } });
}

export interface AgyResultEvent {
  /** SUCCESS, ERROR, CANCELED, INTERRUPTED, … ('' when missing). */
  status: string;
  response: string;
  error: string;
  /** The run's usage as `result` reports it (cumulative over the run's session). */
  usage?: TokenUsage;
}

/** Max characters of a tool command shown in a status line. */
const STATUS_COMMAND_CHARS = 100;

/**
 * Stateful interpreter of `agy --output-format stream-json` events. The text of `agent_response` steps is forwarded as
 * it streams; separate steps are joined with a blank line. A step's DONE update may repeat the text streamed while it
 * was ACTIVE: only what is new is forwarded. Tool steps become status lines (once per step).
 */
export class AgyStreamState {
  text = '';
  sawDelta = false;
  conversationId: string | undefined;
  result: AgyResultEvent | null = null;
  /** Tokens of the run so far: the sum of the steps' usage (undefined until a step reported any). */
  usage: TokenUsage | undefined;

  private readonly cwd: string;
  private readonly onDelta: (text: string) => void;
  private readonly onStatus: (text: string) => void;
  private readonly onUsage: ((usage: TokenUsage) => void) | undefined;
  /** Conversation being resumed (undefined for a new one). */
  private readonly resumed: string | undefined;
  /** Text streamed per agent_response step. */
  private readonly stepText = new Map<number, string>();
  private readonly stepUsage = new Map<number, TokenUsage>();
  private readonly toolShown = new Set<number>();
  private lastTextStep: number | null = null;

  constructor(
    cwd: string,
    onDelta: (text: string) => void,
    onStatus: (text: string) => void,
    onUsage?: (usage: TokenUsage) => void,
    resumedConversation?: string,
  ) {
    this.cwd = cwd;
    this.onDelta = onDelta;
    this.onStatus = onStatus;
    this.onUsage = onUsage;
    this.resumed = resumedConversation;
  }

  /** Throws a ProviderError('resume_invalid') when a resumed run reports another conversation (see the top of the file). */
  handle(event: JsonObject): void {
    switch (event.event) {
      case 'init':
        this.conversation(event.conversation_id ?? asObject(event.init).conversation_id);
        break;
      case 'step_update':
        this.step(asObject(event.step_update));
        break;
      case 'result': {
        const r = asObject(event.result);
        this.conversation(r.conversation_id);
        const error = typeof r.error === 'string' ? r.error : messageOf(asObject(r.error));
        this.result = {
          status: typeof r.status === 'string' ? r.status : '',
          response: typeof r.response === 'string' ? r.response : '',
          error,
        };
        const usage = agyUsage(r.usage);
        if (usage) this.result.usage = usage;
        break;
      }
      default:
        break;
    }
  }

  private conversation(value: unknown): void {
    if (typeof value !== 'string' || !value) return;
    if (this.resumed && value !== this.resumed) {
      throw new ProviderError(smsg().chat.providers.agy.conversationReplaced(this.resumed, value), 'resume_invalid');
    }
    this.conversationId = value;
  }

  private step(s: JsonObject): void {
    this.conversation(s.conversation_id);
    const index = typeof s.step_index === 'number' ? s.step_index : -1;
    const usage = agyUsage(s.usage);
    if (usage) {
      this.stepUsage.set(index, usage);
      let sum: TokenUsage | undefined;
      for (const step of this.stepUsage.values()) sum = addUsage(sum, step);
      this.usage = sum;
      if (sum) this.onUsage?.(sum);
    }
    const type = typeof s.step_type === 'string' ? s.step_type : '';
    if (type === 'agent_response') {
      this.agentText(index, s.state === 'DONE', typeof s.text_delta === 'string' ? s.text_delta : '');
    } else if (type === 'tool') {
      const info = asObject(s.tool_info);
      if (!this.toolShown.has(index)) {
        this.toolShown.add(index);
        const name = typeof s.tool_name === 'string' && s.tool_name ? s.tool_name : String(info.name ?? '');
        this.onStatus(agyToolStatus(name, asObject(info.parameters), this.cwd));
      }
      const error = messageOf(asObject(info.error));
      if (error && s.state === 'DONE') this.onStatus(smsg().chat.providers.warning(clip(error, 120)));
    } else if (/think|reason|plan/i.test(type)) {
      this.onStatus(smsg().chat.providers.thinking);
    }
  }

  private agentText(index: number, done: boolean, delta: string): void {
    const streamed = this.stepText.get(index) ?? '';
    let chunk = done ? doneRemainder(streamed, delta) : delta;
    if (!chunk) return;
    this.stepText.set(index, streamed + chunk);
    if (this.lastTextStep !== null && this.lastTextStep !== index && this.text) chunk = blockSeparator(this.text) + chunk;
    this.lastTextStep = index;
    this.text += chunk;
    this.sawDelta = true;
    this.onDelta(chunk);
  }
}

/**
 * What a DONE update adds to the text a step streamed while ACTIVE: its text_delta is either the whole text again
 * (whitespace at the ends may differ) or the last piece.
 */
export function doneRemainder(streamed: string, delta: string): string {
  if (!streamed || !delta) return delta;
  if (delta.startsWith(streamed)) return delta.slice(streamed.length);
  const before = streamed.trim();
  const whole = delta.trim();
  if (before && whole.startsWith(before)) return whole.slice(before.length);
  return delta;
}

/** Status line for a tool step, e.g. "파일 읽는 중: slides/012.png" (in the language of the turn). */
export function agyToolStatus(name: string, params: JsonObject, cwd: string): string {
  const m = smsg().chat.providers;
  const pick = (...keys: string[]): string => {
    for (const key of keys) {
      const value = params[key];
      if (typeof value === 'string' && value) return value;
    }
    return '';
  };
  if (/view_file|read_file|view_content/i.test(name)) {
    return m.readingFile(displayPath(pick('AbsolutePath', 'FilePath', 'file_path', 'path', 'Path'), cwd));
  }
  if (/list_dir|find_by_name|glob/i.test(name)) {
    return m.findingFiles(pick('Pattern', 'pattern', 'DirectoryPath', 'SearchDirectory', 'path') || '*');
  }
  if (/grep|search_files|codebase_search/i.test(name)) return m.searchingText(pick('Query', 'query', 'pattern', 'Pattern'));
  if (/run_command|shell/i.test(name)) return m.runningCommand(clip(pick('CommandLine', 'command', 'Command'), STATUS_COMMAND_CHARS));
  if (/web|url/i.test(name)) return m.searchingWeb;
  return m.usingTool(name || m.unknownTool);
}

function blockSeparator(previous: string): string {
  if (previous.endsWith('\n\n')) return '';
  return previous.endsWith('\n') ? '\n' : '\n\n';
}

function asObject(value: unknown): JsonObject {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? (value as JsonObject) : {};
}

function messageOf(obj: JsonObject): string {
  return typeof obj.message === 'string' ? obj.message : '';
}

function clip(text: string, max: number): string {
  const oneLine = text.replace(/\s+/g, ' ').trim();
  return oneLine.length > max ? `${oneLine.slice(0, max)}…` : oneLine;
}

/** The agy executable (AGY_BIN overrides it). Its installers put a native binary on PATH (agy.exe on Windows). */
export const AGY_BIN_SPEC: CliBinSpec = {
  name: 'agy',
  envVar: 'AGY_BIN',
  npmShimTargets: () => [],
};

/** How to install agy: the official install script (PowerShell on Windows). */
export function agyInstallHint(platform: NodeJS.Platform = process.platform): string {
  const m = smsg().chat.providers.agy;
  return platform === 'win32' ? m.installHintWindows : m.installHint;
}

/**
 * Kind of an agy failure from its messages (result error, stderr). `resumed` = the call passed --conversation, so a
 * conversation that cannot be found is gone.
 */
export function classifyAgyFailure(text: string, resumed: boolean): ProviderErrorKind {
  if (
    resumed &&
    /conversation .{0,80}(?:not found|does not exist|doesn't exist|unknown)|(?:unknown|invalid|no such) conversation|no conversation found|failed to (?:load|resume) conversation/i.test(
      text,
    )
  ) {
    return 'resume_invalid';
  }
  if (
    /context window|context length|too many tokens|input token count .{0,40}exceeds|exceeds the maximum number of tokens|prompt is too long|request (?:is )?too large/i.test(
      text,
    )
  ) {
    return 'context_overflow';
  }
  if (/invalid model selection|not recognized as a known model|unknown model|model .{0,80}(?:not (?:found|available|supported)|does not exist)/i.test(text)) {
    return 'model_unavailable';
  }
  if (/authentication required|not (?:logged|signed) in|agy login|unauthenticated|unauthori[sz]ed|\b401\b|invalid (?:api key|credentials)|token (?:has )?expired/i.test(text)) {
    return 'auth';
  }
  return 'other';
}

/** The hint of a failure kind, on its own line ('' for kinds without one). */
function kindHint(kind: ProviderErrorKind): string {
  const m = smsg().chat.providers.agy;
  const hint =
    kind === 'resume_invalid'
      ? m.resumeInvalid
      : kind === 'context_overflow'
        ? m.contextOverflow
        : kind === 'model_unavailable'
          ? m.modelUnavailable
          : kind === 'auth'
            ? m.loginHint
            : '';
  return hint ? `\n${hint}` : '';
}

/** ProviderError for a failed run: `base` + a hint for its kind + the stderr tail. */
function agyFailure(base: string, evidence: string, resumed: boolean, stderrTail: string): ProviderError {
  const kind = classifyAgyFailure(evidence, resumed);
  return new ProviderError(`${base}${kindHint(kind)}${stderrSuffix(stderrTail)}`, kind);
}

async function runAgy(input: ProviderRunInput): Promise<ProviderRunResult> {
  const conversationId = input.resume?.cliSessionId || undefined;
  const resumed = conversationId !== undefined;
  const addDirs = input.allowTools !== false ? await existingDirs(input.extraReadDirs) : [];
  const args = agyArgs({ model: input.model, conversationId, readDirs: [input.cwd, ...addDirs], addDirs });
  const stdin = `${agyUserMessage(agyPrompt(input.parts, resumed ? null : input.systemPrompt))}\n`;

  const state = new AgyStreamState(input.cwd, input.onDelta, input.onStatus, input.onUsage, conversationId);
  const proc = await runJsonlProcess({
    bin: await resolveBin(AGY_BIN_SPEC),
    args,
    cwd: input.cwd,
    stdin,
    signal: input.signal,
    onEvent: (event) => state.handle(event),
  });

  const m = smsg().chat.providers.agy;
  const result = state.result;
  // The run's tokens: the steps' (see the top of the file), else a new conversation's result.
  let usage = state.usage;
  if (!usage && result?.usage && !resumed) {
    usage = result.usage;
    input.onUsage?.(usage);
  }
  if (result && result.status !== 'SUCCESS') {
    const message = result.error || result.status || 'unknown error';
    throw agyFailure(m.error(message), `${message}\n${proc.stderrTail}`, resumed, proc.stderrTail);
  }
  if (proc.code !== 0) {
    throw agyFailure(m.crashed(describeExit(proc.code, proc.signal)), proc.stderrTail, resumed, proc.stderrTail);
  }
  if (!result) throw new Error(`${m.noResult}${stderrSuffix(proc.stderrTail)}`);

  let text = state.text;
  if (!state.sawDelta && result.response) {
    // Nothing was streamed: deliver the response in one piece.
    text = result.response;
    input.onDelta(text);
  }
  const id = state.conversationId ?? conversationId;
  const out: ProviderRunResult = { text, resume: id ? { cliSessionId: id } : {} };
  if (usage) out.usage = usage;
  return out;
}

// ---------------------------------------------------------------------------
// Detection: version, sign-in, models
// ---------------------------------------------------------------------------

/** Timeouts of `agy login --status` and `agy models` (it may ask the account's service). */
export const AGY_LOGIN_TIMEOUT_MS = 5_000;
export const AGY_MODELS_TIMEOUT_MS = 4_000;
/** How long a read model list is used before it is read again (in the background). */
export const AGY_MODELS_TTL_MS = 30 * 60_000;
const MAX_MODELS = 100;

interface CommandOutcome {
  /** Exit code; null = it could not run or did not finish in time. */
  code: number | null;
  output: string;
}

function runQuiet(bin: string, args: string[], timeoutMs: number): Promise<CommandOutcome> {
  return new Promise((resolve) => {
    try {
      const child = execFile(
        bin,
        args,
        { timeout: timeoutMs, env: childEnv(), windowsHide: true, maxBuffer: 1024 * 1024 },
        (err, stdout, stderr) => {
          const output = `${String(stdout)}\n${String(stderr)}`;
          if (!err) resolve({ code: 0, output });
          else {
            const e = err as NodeJS.ErrnoException & { code?: unknown; killed?: boolean; signal?: string | null };
            resolve({ code: typeof e.code === 'number' && !e.killed && !e.signal ? e.code : null, output });
          }
        },
      );
      child.stdin?.end();
      trackChild(child);
    } catch {
      resolve({ code: null, output: '' });
    }
  });
}

export type AgyLogin = 'signed-in' | 'signed-out' | 'unknown';

/**
 * `agy login --status`: exit 0 signed in, 1 signed out. Anything else (a CLI without the flag, a timeout) is 'unknown',
 * and so is a signed-out CLI that authenticates otherwise (AGY_ADC_AUTH, a GEMINI_API_KEY).
 */
export async function agyLoginStatus(bin: string, timeoutMs = AGY_LOGIN_TIMEOUT_MS): Promise<AgyLogin> {
  const { code, output } = await runQuiet(bin, ['login', '--status'], timeoutMs);
  if (code === 0) return 'signed-in';
  if (code !== 1 || /unknown (?:flag|command|option|shorthand)|unrecognized|invalid (?:flag|option)|usage:/i.test(output)) return 'unknown';
  const adc = process.env.AGY_ADC_AUTH?.trim().toLowerCase();
  if (adc === 'true' || adc === '1' || process.env.GEMINI_API_KEY?.trim()) return 'unknown';
  return 'signed-out';
}

/** The models of `agy models` output ("slug   Display Name" per line); null when there are none. */
export function parseAgyModels(text: string): ModelOption[] | null {
  const out: ModelOption[] = [];
  const seen = new Set<string>();
  for (const raw of text.replace(/\x1b\[[0-9;]*[A-Za-z]/g, '').split(/\r?\n/)) {
    const m = /^\s*(\S+)(?:\s{2,}|\t+)(.*\S)?\s*$|^\s*(\S+)\s*$/.exec(raw);
    if (!m) continue;
    const slug = m[1] ?? m[3];
    if (!MODEL_ID_RE.test(slug) || /^(?:slug|model|id|name)s?$/i.test(slug) || seen.has(slug)) continue;
    seen.add(slug);
    const name = (m[2] ?? '').trim();
    out.push({ id: slug, label: name && name.length <= 80 ? name : slug });
    if (out.length >= MAX_MODELS) break;
  }
  return out.length > 0 ? out : null;
}

interface ModelsCache {
  /** CLI path + version. */
  key: string;
  bin: string;
  /** When `models` was read (0 = never read successfully). */
  at: number;
  models: ModelOption[] | null;
  loading: Promise<ModelOption[] | null> | null;
}

let modelsCache: ModelsCache | null = null;

/** Forget the cached model list (tests). */
export function clearAgyModelsCache(): void {
  modelsCache = null;
}

/**
 * The models of the CLI at `bin` (`version` = its --version line): read once and cached for AGY_MODELS_TTL_MS, then
 * re-read in the background (the old list is served meanwhile). A failed read is not cached: the next call tries again.
 */
export function agyModels(bin: string, version: string | undefined, timeoutMs = AGY_MODELS_TIMEOUT_MS): Promise<ModelOption[] | null> {
  const key = `${bin}\n${version ?? ''}`;
  if (modelsCache?.key !== key) modelsCache = { key, bin, at: 0, models: null, loading: null };
  const entry = modelsCache;
  if (entry.at === 0) return entry.loading ?? reloadModels(entry, timeoutMs);
  if (Date.now() - entry.at >= AGY_MODELS_TTL_MS && !entry.loading) void reloadModels(entry, timeoutMs);
  return Promise.resolve(entry.models);
}

function reloadModels(entry: ModelsCache, timeoutMs: number): Promise<ModelOption[] | null> {
  entry.loading = runQuiet(entry.bin, ['models'], timeoutMs)
    .then(({ code, output }) => {
      const models = code === 0 ? parseAgyModels(output) : null;
      if (models) {
        entry.models = models;
        entry.at = Date.now();
      }
      return entry.models;
    })
    .finally(() => {
      entry.loading = null;
    });
  return entry.loading;
}

/** The model options: '' (the CLI's default) first, then the models of `agy models` (copies). */
export function agyModelChoices(models: ModelOption[] | null): ModelOption[] {
  return [{ id: '', label: smsg().chat.providers.agyDefaultModel }, ...(models ?? []).map((model) => ({ ...model }))];
}

/**
 * `agy --version`, then (installed) `agy login --status` and, signed in, `agy models`: once for every language (the
 * texts are worded when the result is). A signed-out CLI is unavailable, with how to sign in.
 */
async function probeAgy(): Promise<LocalizedAvailability> {
  const bin = await resolveBin(AGY_BIN_SPEC);
  const version = await versionCheck({ bin, displayName: 'agy', installHint: () => agyInstallHint() });
  const found = version();
  if (!found.available) return version;
  const login = await agyLoginStatus(bin);
  if (login === 'signed-out') {
    return () => ({ ...version(), available: false, reason: smsg().chat.providers.agy.notLoggedIn });
  }
  // Never before sign-in: listing the account's models could start a login.
  const models = login === 'signed-in' ? await agyModels(bin, found.version) : null;
  return () => ({ ...version(), models: agyModelChoices(models) });
}

export const agyProvider: Provider = {
  id: 'agy',
  // Texts in the request's language (DESIGN §27).
  get label(): string {
    return smsg().chat.providers.label.agy;
  },
  kind: 'cli',
  // Until detect() has read `agy models`.
  get models(): ModelOption[] {
    return agyModelChoices(null);
  },
  defaultModel: '',
  // Images are files the model opens, not part of the request; the ones it opened stay in its conversation.
  maxImagesPerConversation: 90,
  async detect(): Promise<ProviderAvailability> {
    return (await probeAgy())();
  },
  probe: probeAgy,
  run: runAgy,
};
