// TeX → SVG for POST /api/math (DESIGN §30). The native desktop UI has no browser to run KaTeX in, so it draws each
// formula as an image the server makes with MathJax 3 (mathjax-full, SVG output with the glyph paths inline).
//
// MathJax runs in a child process of its own (like the image worker, §15: the long-lived server never holds its memory).
// Unlike the image worker it is kept while formulas keep coming — an answer streams them one by one — and stopped after
// MATH_IDLE_MS without any. Results are cached in the server by (display, TeX), TeX errors included.
//
// mathjax-full 3.2.2 is the last MathJax 3. MathJax 4 (@mathjax/src) is maintained, but it always installs a ~50 MB font
// package; the desktop bundle ships mathjax-full without its browser builds and TypeScript sources
// (desktop/scripts/pack-server.mjs).
//
// Parent side: renderMath(). Child side: the bottom of this file, run only when it is the entry module; MathJax is
// imported there, dynamically, so importing this module never loads it.
import { fork } from 'node:child_process';
import type { ChildProcess } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { MATH_MAX_ITEMS, MATH_MAX_TEX_CHARS } from '../shared/types.ts';
import type { MathRendered, MathRequestItem, MathResult } from '../shared/types.ts';
import { trackChild } from './children.ts';
import { childProcessEnv } from './config.ts';

/** The worker exits after this long without a request. */
export const MATH_IDLE_MS = 60_000;
/** A batch that takes longer stops the worker; its formulas answer with an error (not cached). */
export const MATH_TIMEOUT_MS = 20_000;
/** Formulas remembered by the server (inline ones are ~1–2 KB of SVG, display ones a few KB). */
export const MATH_CACHE_ENTRIES = 1000;

const STDERR_TAIL_CHARS = 2000;

interface Item {
  tex: string;
  display: boolean;
}

interface WorkerRequest {
  id: number;
  items: Item[];
}

interface WorkerReply {
  id: number;
  results: MathResult[];
}

/**
 * The request body's items, or null when the body is not a MathRequest (not an object, `items` not a non-empty array
 * of at most MATH_MAX_ITEMS, an item without a string `tex` of at most MATH_MAX_TEX_CHARS, `display` not a boolean).
 */
export function parseMathItems(body: unknown): MathRequestItem[] | null {
  if (!body || typeof body !== 'object') return null;
  const items = (body as { items?: unknown }).items;
  if (!Array.isArray(items) || items.length === 0 || items.length > MATH_MAX_ITEMS) return null;
  const out: MathRequestItem[] = [];
  for (const item of items) {
    if (!item || typeof item !== 'object') return null;
    const { tex, display } = item as { tex?: unknown; display?: unknown };
    if (typeof tex !== 'string' || tex.length > MATH_MAX_TEX_CHARS) return null;
    if (display !== undefined && typeof display !== 'boolean') return null;
    out.push({ tex, display: display === true });
  }
  return out;
}

// ---------------------------------------------------------------------------
// Parent side
// ---------------------------------------------------------------------------

const cache = new Map<string, MathResult>();

function cacheKey(item: Item): string {
  return `${item.display ? 'D' : 'I'}${item.tex}`;
}

function remember(key: string, result: MathResult): void {
  cache.delete(key);
  cache.set(key, result);
  while (cache.size > MATH_CACHE_ENTRIES) cache.delete(cache.keys().next().value as string);
}

function recall(key: string): MathResult | undefined {
  const result = cache.get(key);
  if (result !== undefined) remember(key, result); // most recently used last
  return result;
}

/** Forgets the cached formulas (tests). */
export function clearMathCache(): void {
  cache.clear();
}

/** Absolute path of this module: .ts in development and tests, .js in the compiled build. */
export function mathWorkerPath(): string {
  return fileURLToPath(import.meta.url);
}

interface Pending {
  resolve(answer: { results: MathResult[]; cacheable: boolean }): void;
  count: number;
}

interface Worker {
  child: ChildProcess;
  pending: Map<number, Pending>;
  idle: NodeJS.Timeout | null;
  timeout: NodeJS.Timeout | null;
  stderr: string;
}

let worker: Worker | null = null;
let nextId = 1;

function failAll(w: Worker, reason: string): void {
  const pending = [...w.pending.values()];
  w.pending.clear();
  for (const p of pending) p.resolve({ results: Array.from({ length: p.count }, () => ({ error: reason })), cacheable: false });
}

/** While a batch runs the worker keeps the server's event loop alive; idle, it does not (tests, shutdown). */
function setRef(w: Worker, busy: boolean): void {
  const channel = w.child.channel as { ref?(): void; unref?(): void } | null | undefined;
  if (busy) {
    w.child.ref();
    channel?.ref?.();
  } else {
    w.child.unref();
    channel?.unref?.();
  }
}

function startWorker(): Worker {
  // Registered until it exits: no way out of the server leaves a worker running (server/children.ts).
  const child = trackChild(
    fork(mathWorkerPath(), [], {
      execPath: process.execPath,
      // Never inherit the server's own flags (--test, --watch-path, --inspect, ...).
      execArgv: [],
      stdio: ['ignore', 'ignore', 'pipe', 'ipc'],
      serialization: 'json',
      windowsHide: true,
      env: childProcessEnv(),
    }),
  );
  const w: Worker = { child, pending: new Map(), idle: null, timeout: null, stderr: '' };
  child.stderr?.setEncoding('utf8');
  child.stderr?.on('data', (chunk: string) => {
    w.stderr = (w.stderr + chunk).slice(-STDERR_TAIL_CHARS);
  });
  child.on('message', (raw: unknown) => {
    const reply = raw as WorkerReply | null;
    const pending = reply && typeof reply.id === 'number' ? w.pending.get(reply.id) : undefined;
    if (!pending || !reply) return;
    w.pending.delete(reply.id);
    const ok = Array.isArray(reply.results) && reply.results.length === pending.count;
    pending.resolve(
      ok
        ? { results: reply.results, cacheable: true }
        : { results: Array.from({ length: pending.count }, () => ({ error: 'invalid math worker reply' })), cacheable: false },
    );
    if (w.pending.size === 0) settle(w);
  });
  const gone = (why: string) => {
    if (worker === w) worker = null;
    if (w.idle) clearTimeout(w.idle);
    if (w.timeout) clearTimeout(w.timeout);
    const detail = w.stderr.trim().split('\n').filter(Boolean).at(-1);
    failAll(w, detail ? `${why}: ${detail}` : why);
  };
  child.on('error', (err) => gone(`math worker could not run: ${err.message}`));
  child.once('exit', (code, signal) => gone(`math worker exited with ${signal ? `signal ${signal}` : `code ${code}`}`));
  return w;
}

/** No batch left: stop the batch timer, let the event loop go, and stop the worker after MATH_IDLE_MS. */
function settle(w: Worker): void {
  if (w.timeout) clearTimeout(w.timeout);
  w.timeout = null;
  setRef(w, false);
  if (w.idle) clearTimeout(w.idle);
  w.idle = setTimeout(() => {
    if (w.pending.size === 0) stopWorker(w);
  }, MATH_IDLE_MS);
  w.idle.unref();
}

function stopWorker(w: Worker): void {
  if (worker === w) worker = null;
  if (w.child.exitCode === null && w.child.signalCode === null) w.child.kill();
}

/** Stops the worker now (tests, shutdown); batches still running answer with an error. */
export function stopMathWorker(): void {
  if (worker) stopWorker(worker);
}

function runBatch(items: Item[]): Promise<{ results: MathResult[]; cacheable: boolean }> {
  const w = worker ?? (worker = startWorker());
  if (w.idle) clearTimeout(w.idle);
  w.idle = null;
  setRef(w, true);
  const id = nextId++;
  const answer = new Promise<{ results: MathResult[]; cacheable: boolean }>((resolve) => {
    w.pending.set(id, { resolve, count: items.length });
  });
  // One timer for whatever runs: the worker works through its batches in order, so the clock restarts per batch sent.
  if (w.timeout) clearTimeout(w.timeout);
  w.timeout = setTimeout(() => {
    w.timeout = null;
    failAll(w, 'math rendering timed out');
    stopWorker(w);
  }, MATH_TIMEOUT_MS);
  const request: WorkerRequest = { id, items };
  w.child.send(request, (err: Error | null) => {
    if (err) {
      failAll(w, `math worker could not be reached: ${err.message}`);
      stopWorker(w);
    }
  });
  return answer;
}

/** The formulas drawn, one result per item and in order (never rejects: what failed carries an error). */
export async function renderMath(items: readonly MathRequestItem[]): Promise<MathResult[]> {
  const list: Item[] = items.map((i) => ({ tex: i.tex, display: i.display === true }));
  const fresh = new Map<string, MathResult>();
  const missing = new Map<string, Item>();
  for (const item of list) {
    const key = cacheKey(item);
    if (fresh.has(key) || missing.has(key)) continue;
    const cached = recall(key);
    if (cached !== undefined) fresh.set(key, cached);
    else missing.set(key, item);
  }
  if (missing.size > 0) {
    const batch = [...missing.values()];
    const { results, cacheable } = await runBatch(batch);
    batch.forEach((item, i) => {
      const key = cacheKey(item);
      fresh.set(key, results[i]);
      if (cacheable) remember(key, results[i]);
    });
  }
  return list.map((item) => fresh.get(cacheKey(item))!);
}

// ---------------------------------------------------------------------------
// Child side
// ---------------------------------------------------------------------------

/** TeX packages left out: errors must surface (noerrors, noundefined), and HTML attributes or options mean nothing here. */
const EXCLUDED_PACKAGES = ['noerrors', 'noundefined', 'html', 'setoptions'];

/** `\tag{…}`, `\label{…}`, `\notag`, `\nonumber`: a numbered equation is laid out across the full width (width="100%"). */
const TAG_RE = /\\(?:tag\*?|label)\s*\{(?:[^{}]|\{[^{}]*\})*\}|\\(?:notag|nonumber)(?![a-zA-Z])/g;

type Converter = (item: Item) => MathResult;

async function loadConverter(): Promise<Converter> {
  const { mathjax } = await import('mathjax-full/js/mathjax.js');
  const { TeX } = await import('mathjax-full/js/input/tex.js');
  const { SVG } = await import('mathjax-full/js/output/svg.js');
  const { liteAdaptor } = await import('mathjax-full/js/adaptors/liteAdaptor.js');
  const { RegisterHTMLHandler } = await import('mathjax-full/js/handlers/html.js');
  const { AllPackages } = await import('mathjax-full/js/input/tex/AllPackages.js');

  const adaptor = liteAdaptor();
  RegisterHTMLHandler(adaptor);
  const tex = new TeX({
    packages: AllPackages.filter((p) => !EXCLUDED_PACKAGES.includes(p)),
    // A TeX error is reported, not drawn in red: the client shows the TeX itself.
    formatError: (_jax: unknown, err: Error) => {
      throw err;
    },
  });
  const doc = mathjax.document('', { InputJax: tex, OutputJax: new SVG({ fontCache: 'none' }) });

  const ex = (value: string | null): number | null => {
    const m = /^(-?\d+(?:\.\d+)?)ex$/.exec(value ?? '');
    return m ? Number(m[1]) : null;
  };
  const draw = (source: string, display: boolean): MathRendered | null => {
    const node = doc.convert(source, { display });
    const svg = adaptor.firstChild(node) as Parameters<typeof adaptor.getAttribute>[0];
    const widthEx = ex(adaptor.getAttribute(svg, 'width'));
    const heightEx = ex(adaptor.getAttribute(svg, 'height'));
    if (widthEx === null || heightEx === null) return null;
    const valign = /vertical-align:\s*(-?\d+(?:\.\d+)?)ex/.exec(adaptor.getAttribute(svg, 'style') ?? '');
    for (const name of ['style', 'role', 'focusable']) adaptor.removeAttribute(svg, name);
    return { svg: adaptor.outerHTML(svg), widthEx, heightEx, valignEx: valign ? Number(valign[1]) : 0 };
  };
  return ({ tex: source, display }) => {
    try {
      const drawn = draw(source, display) ?? (TAG_RE.test(source) ? draw(source.replace(TAG_RE, ''), display) : null);
      TAG_RE.lastIndex = 0;
      return drawn ?? { error: 'this formula layout is not supported' };
    } catch (err) {
      TAG_RE.lastIndex = 0;
      // MathJax's TexError is not an Error, but has a message.
      const message = err && typeof err === 'object' && 'message' in err ? String(err.message) : String(err);
      return { error: message || 'TeX error' };
    }
  };
}

function isWorkerRequest(value: unknown): value is WorkerRequest {
  if (!value || typeof value !== 'object') return false;
  const { id, items } = value as { id?: unknown; items?: unknown };
  return (
    typeof id === 'number' &&
    Array.isArray(items) &&
    items.every((i) => !!i && typeof i === 'object' && typeof (i as Item).tex === 'string' && typeof (i as Item).display === 'boolean')
  );
}

function childMain(): void {
  // The server went away (crash, kill -9): nobody wants the result any more.
  process.on('disconnect', () => process.exit(0));
  const converter = loadConverter();
  // Batches are worked through in order; MathJax itself is synchronous.
  let queue: Promise<void> = Promise.resolve();
  process.on('message', (value: unknown) => {
    if (!isWorkerRequest(value)) return;
    queue = queue.then(async () => {
      let results: MathResult[];
      try {
        const convert = await converter;
        results = value.items.map(convert);
      } catch (err) {
        const reason = `MathJax could not be loaded: ${err instanceof Error ? err.message : String(err)}`;
        results = value.items.map(() => ({ error: reason }));
      }
      const reply: WorkerReply = { id: value.id, results };
      await new Promise<void>((resolve) => process.send!(reply, () => resolve()));
    });
  });
}

if (import.meta.main && typeof process.send === 'function') {
  childMain();
}
