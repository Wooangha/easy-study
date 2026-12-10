// The HTTP API as a contract between the server and its clients (DESIGN §30). The native desktop UI is a second client
// written in another language, so what it relies on is written down here and checked:
//
// 1. Every /api route is classified in tests/contract/routes.json: "native" (the native UI calls it), "web" (only the
//    web client does; it goes away with it), "shell" (the desktop shell or the Linux CLI), "debug". A new route fails
//    this test until it is classified, and so does a classified route that no longer exists.
// 2. tests/contract/fixtures/<name>.json are answers of the server, with what changes from run to run (ids, times,
//    paths, the version) replaced by placeholders. The native client's tests decode them, so a changed answer shows up
//    as a changed fixture in the diff. `UPDATE_CONTRACT=1 node --test tests/contract.test.ts` rewrites them.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import type { AddressInfo } from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { after, before, describe, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import express from 'express';
import sharp from 'sharp';
import { encodeInkPoints } from '../shared/ink.ts';
import { ANNOTATION_CLIENT_HEADER, DECK_REV_HEADER, SLIDE_PT_HEIGHT } from '../shared/types.ts';
import type { Attachment, ProviderId, ProviderInfo, Session, StreamEvent, TokenUsage, UsageLimits } from '../shared/types.ts';
import { defaultChatDeps } from '../server/chat.ts';
import type { ChatDeps } from '../server/chat.ts';
import { defaultContextSettings } from '../server/context.ts';
import { runTextWorker } from '../server/imageWorker.ts';
import { createApiRouter } from '../server/index.ts';
import { docPaths } from '../server/library.ts';
import type { StoredDocMeta } from '../server/library.ts';
import { stopMathWorker } from '../server/mathWorker.ts';
import { TEXT_ENGINE, TEXT_ENGINE_FILE, slideFileName, textFileName } from '../server/pageNames.ts';
import { ProviderError } from '../server/providers/types.ts';
import type { Provider, ProviderRunInput, ProviderRunResult } from '../server/providers/types.ts';
import { deckPdf } from './pdfFixtures.ts';

const CONTRACT_DIR = path.join(path.dirname(fileURLToPath(import.meta.url)), 'contract');
const ROUTES_FILE = path.join(CONTRACT_DIR, 'routes.json');
const FIXTURES_DIR = path.join(CONTRACT_DIR, 'fixtures');
const UPDATE = process.env.UPDATE_CONTRACT === '1';
const ROUTE_CLASSES = ['native', 'web', 'shell', 'debug'] as const;

// ---------------------------------------------------------------------------
// The routes of the API router
// ---------------------------------------------------------------------------

interface RouterInfo {
  routes: string[];
  mounts: Array<{ prefix: string; handler: unknown }>;
}

/**
 * "METHOD /api/path" of every route createApiRouter() registers (the desktop-only and debug routes included). Express
 * keeps no path strings in its layers, so express.Router is wrapped while the router is built and records them.
 */
function apiRoutes(): string[] {
  const original = express.Router;
  const infos = new Map<unknown, RouterInfo>();
  const wrapped = function (this: unknown, ...args: Parameters<typeof express.Router>) {
    const router = original.apply(this, args);
    const info: RouterInfo = { routes: [], mounts: [] };
    infos.set(router, info);
    for (const method of ['get', 'post', 'put', 'patch', 'delete'] as const) {
      const register = router[method].bind(router) as (...a: unknown[]) => unknown;
      (router as unknown as Record<string, unknown>)[method] = (route: unknown, ...handlers: unknown[]) => {
        assert.equal(typeof route, 'string', `${method} with a non-string path`);
        info.routes.push(`${method.toUpperCase()} ${route as string}`);
        return register(route, ...handlers);
      };
    }
    const use = router.use.bind(router) as (...a: unknown[]) => unknown;
    (router as unknown as Record<string, unknown>).use = (...a: unknown[]) => {
      const prefix = typeof a[0] === 'string' ? (a[0] as string) : '';
      for (const handler of typeof a[0] === 'string' ? a.slice(1) : a) info.mounts.push({ prefix, handler });
      return use(...a);
    };
    return router;
  } as typeof express.Router;

  const ink = process.env.EASY_STUDY_INK_DEBUG;
  (express as { Router: typeof express.Router }).Router = wrapped;
  process.env.EASY_STUDY_INK_DEBUG = '1';
  let api: unknown;
  try {
    api = createApiRouter({ desktop: true, providerInfos: async () => [] });
  } finally {
    (express as { Router: typeof express.Router }).Router = original;
    if (ink === undefined) delete process.env.EASY_STUDY_INK_DEBUG;
    else process.env.EASY_STUDY_INK_DEBUG = ink;
  }
  const out = new Set<string>();
  const walk = (router: unknown, prefix: string) => {
    const info = infos.get(router)!;
    for (const route of info.routes) {
      const [method, p] = route.split(' ');
      out.add(`${method} ${prefix}${p === '/' && prefix ? '' : p}`);
    }
    for (const mount of info.mounts) if (infos.has(mount.handler)) walk(mount.handler, prefix + mount.prefix);
  };
  walk(api, '/api');
  return [...out].sort();
}

describe('routes', () => {
  test('every /api route is classified in tests/contract/routes.json, and every classified route exists', async () => {
    const routes = apiRoutes();
    assert.ok(routes.includes('GET /api/health') && routes.includes('POST /api/math'), routes.join('\n'));
    let classified: Record<string, string> = {};
    try {
      classified = JSON.parse(await fs.readFile(ROUTES_FILE, 'utf8')) as Record<string, string>;
    } catch (err) {
      if (!UPDATE) throw err;
    }
    if (UPDATE) {
      // New routes start as "native" (the safe guess: the native UI replaces the web client); fix the class by hand.
      const next = Object.fromEntries(routes.map((r) => [r, classified[r] ?? 'native']));
      await fs.mkdir(CONTRACT_DIR, { recursive: true });
      await fs.writeFile(ROUTES_FILE, `${JSON.stringify(next, null, 2)}\n`);
      classified = next;
    }
    const missing = routes.filter((r) => !(r in classified));
    const stale = Object.keys(classified).filter((r) => !routes.includes(r));
    assert.deepEqual(missing, [], `unclassified routes (add them to ${path.relative(process.cwd(), ROUTES_FILE)}):\n${missing.join('\n')}`);
    assert.deepEqual(stale, [], `classified routes that no longer exist:\n${stale.join('\n')}`);
    for (const [route, cls] of Object.entries(classified)) {
      assert.ok((ROUTE_CLASSES as readonly string[]).includes(cls), `${route}: unknown class ${cls}`);
    }
    assert.deepEqual(Object.keys(classified), [...Object.keys(classified)].sort(), 'routes.json is kept sorted');
  });
});

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

let tmpRoot = '';
let server: ReturnType<express.Express['listen']> | null = null;
let base = '';

/** When this run started: a time from then on is the server's clock (every time a test writes itself is older). */
const RUN_START = Date.now();
const ISO_TIME = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/;
/** The server's randomUUID(): the ids of chat messages. */
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
/** What a turn's wall time (ChatMessage.durationMs) is written as. */
const DURATION_MS = 1234;
/** Ids the server made, and their placeholders: alias(), and `<message-N>` for each message id in the order first seen. */
const aliases = new Map<string, string>();
let messageIds = 0;

function alias(id: string, placeholder: string): void {
  aliases.set(id, placeholder);
}

/** Placeholders for what changes from run to run. */
function normalize(value: unknown): unknown {
  if (typeof value === 'string') {
    if (!aliases.has(value) && UUID.test(value)) alias(value, `<message-${++messageIds}>`);
    return aliases.get(value) ?? value;
  }
  if (Array.isArray(value)) return value.map(normalize);
  if (value && typeof value === 'object') {
    return Object.fromEntries(
      Object.entries(value).map(([k, v]) => {
        if (k === 'libraryDir' && typeof v === 'string') return [k, '<libraryDir>'];
        if (k === 'version' && typeof v === 'string') return [k, '<version>'];
        // The server's clock (annotation items, slide documents, the applied ops of a PATCH); `createdAt` is the client's.
        if (k === 'updatedAt' && typeof v === 'string') return [k, '<updatedAt>'];
        // The server's clock in the chat answers (sessions, messages, attachments, LLM switches): `<createdAt>`, `<at>`.
        if (typeof v === 'string' && ISO_TIME.test(v) && Date.parse(v) >= RUN_START) return [k, `<${k}>`];
        if (k === 'markdownPath' && typeof v === 'string') return [k, '<markdownPath>'];
        if (k === 'durationMs' && typeof v === 'number') return [k, DURATION_MS];
        return [k, normalize(v)];
      }),
    );
  }
  return value;
}

async function fixture(name: string, value: unknown): Promise<void> {
  const file = path.join(FIXTURES_DIR, `${name}.json`);
  const text = `${JSON.stringify(normalize(value), null, 2)}\n`;
  if (UPDATE) {
    await fs.mkdir(FIXTURES_DIR, { recursive: true });
    await fs.writeFile(file, text);
    return;
  }
  const stored = await fs.readFile(file, 'utf8').catch(() => null);
  assert.ok(stored !== null, `fixture ${name}.json is missing: run UPDATE_CONTRACT=1 node --test tests/contract.test.ts`);
  assert.equal(text, stored, `the answer changed from fixture ${name}.json (if on purpose: UPDATE_CONTRACT=1, and update the native client)`);
}

function call(method: string, route: string, body?: unknown, headers: Record<string, string> = {}): Promise<{ status: number; json: unknown }> {
  return callAt(base, method, route, body, headers);
}

/** `call` to the server at `origin`. */
async function callAt(origin: string, method: string, route: string, body?: unknown, headers: Record<string, string> = {}): Promise<{ status: number; json: unknown }> {
  const res = await fetch(`${origin}${route}`, {
    method,
    headers: body === undefined ? headers : { 'Content-Type': 'application/json', ...headers },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  return { status: res.status, json: await res.json() };
}

/** A ready lecture in the temporary library: doc.json and its texts by the current engine; `pdf` = its source.pdf. */
async function makeDoc(docId: string, pageCount: number, pdf?: Buffer): Promise<void> {
  const paths = docPaths(docId);
  await fs.mkdir(paths.textDir, { recursive: true });
  await fs.mkdir(paths.slidesDir, { recursive: true });
  const meta: StoredDocMeta = {
    id: docId,
    title: `Deck ${docId}`,
    fileName: `${docId}.pdf`,
    pageCount,
    aspectRatio: 16 / 9,
    status: 'ready',
    progress: pageCount,
    createdAt: new Date().toISOString(),
  };
  await fs.writeFile(paths.docJson, JSON.stringify(meta));
  for (let n = 1; n <= pageCount; n++) await fs.writeFile(path.join(paths.textDir, textFileName(n, pageCount)), `Slide ${n} text`);
  await fs.writeFile(path.join(paths.textDir, TEXT_ENGINE_FILE), `${TEXT_ENGINE}\n`);
  if (pdf) await fs.writeFile(paths.sourcePdf, pdf);
}

async function waitFor<T>(find: () => T | undefined, what: string, timeoutMs = 5_000): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const found = find();
    if (found !== undefined) return found;
    if (Date.now() > deadline) throw new Error(`${what}: not in time`);
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
}

/**
 * GET …/annotations/events read in the background. `subscribed` once the `retry:` line came: the server writes it and
 * adds the subscriber in one step, so a write after that reaches the stream.
 */
function openEvents(route: string) {
  const controller = new AbortController();
  const stream = { frames: [] as Array<{ event: string; data: unknown }>, subscribed: false, error: null as Error | null };
  const done = (async () => {
    const res = await fetch(`${base}${route}`, { signal: controller.signal });
    if (res.status !== 200 || !res.body) throw new Error(`events: HTTP ${res.status}`);
    const reader = res.body.getReader();
    const decoder = new TextDecoder();
    let buffer = '';
    for (;;) {
      const { value, done: finished } = await reader.read();
      if (finished) break;
      buffer += decoder.decode(value, { stream: true });
      let cut: number;
      while ((cut = buffer.indexOf('\n\n')) >= 0) {
        const raw = buffer.slice(0, cut);
        buffer = buffer.slice(cut + 2);
        if (/^retry: /m.test(raw)) stream.subscribed = true;
        const event = /^event: (.+)$/m.exec(raw)?.[1];
        const data = /^data: (.+)$/m.exec(raw)?.[1];
        if (event && data) stream.frames.push({ event, data: JSON.parse(data) as unknown });
      }
    }
  })().catch((err: unknown) => {
    if (!controller.signal.aborted) stream.error = err as Error;
  });
  /** What `find` sees in the stream so far (a failed stream throws). */
  const seen = <T>(find: () => T | undefined) => () => {
    if (stream.error) throw stream.error;
    return find();
  };
  return {
    subscribed: () => waitFor(seen(() => stream.subscribed || undefined), 'events: subscribed'),
    frame: (event: string) => waitFor(seen(() => stream.frames.find((frame) => frame.event === event)?.data), `events: ${event}`),
    close: async () => {
      controller.abort();
      await done;
    },
  };
}

describe('fixtures', () => {
  before(async () => {
    tmpRoot = await fs.mkdtemp(path.join(os.tmpdir(), 'easy-study-contract-'));
    process.env.EASY_STUDY_LIBRARY = tmpRoot;
    process.env.EASY_STUDY_AUTO_DIGEST = '0';
    const app = express();
    app.use('/api', createApiRouter({ providerInfos: async () => [] }));
    server = await new Promise<ReturnType<express.Express['listen']>>((resolve) => {
      const s = app.listen(0, '127.0.0.1', () => resolve(s));
    });
    base = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  });

  after(async () => {
    stopMathWorker();
    await new Promise<void>((resolve) => (server ? server.close(() => resolve()) : resolve()));
    await fs.rm(tmpRoot, { recursive: true, force: true });
  });

  test('GET /api/health', async () => {
    const { status, json } = await call('GET', '/api/health');
    assert.equal(status, 200);
    await fixture('health', json);
  });

  test('POST /api/math', async () => {
    const { status, json } = await call('POST', '/api/math', {
      items: [{ tex: 'x^2' }, { tex: '\\frac{1}{2}', display: true }, { tex: '\\frac{1}{2' }],
    });
    assert.equal(status, 200);
    await fixture('math', json);
  });

  test('an error answer', async () => {
    const { status, json } = await call('POST', '/api/math', { items: [] });
    assert.equal(status, 400);
    await fixture('error', json);
  });

  test('GET /api/docs (empty library)', async () => {
    const { status, json } = await call('GET', '/api/docs');
    assert.equal(status, 200);
    await fixture('docs-empty', json);
  });

  // Slide annotations (DESIGN §25): a lecture of 3 slides without a PDF (its text layouts will never exist), and one
  // whose source.pdf the real PDF worker extracted (the text layout of its slide 1).
  describe('slide annotations', () => {
    const DOC = 'contract-deck-aaa111';
    const PDF_DOC = 'contract-pdf-bbb222';
    const OTHER_DOC = 'other-deck-ccc333';
    const RECORDING = '20260929-100000-abcd';
    const CREATED = '2026-09-29T10:00:00.000Z';
    const slide = (n: number) => `/api/docs/${DOC}/annotations/${n}`;
    const an = (n: number) => `an-${n.toString(16).padStart(12, '0')}`;
    const marker = (n: number) => ({ sessionId: '20260929-100000-abcd', messageId: `m${n}`, attachmentId: `att-${String(n).padStart(16, '0')}` });
    const INK_RECT = { x: 0.6, y: 0.62, w: 0.12, h: 0.05 };
    const ink = [
      { x: 0.6025, y: 0.64, p: 0.5 },
      { x: 0.65, y: 0.665, p: 0.7 },
      { x: 0.7175, y: 0.6325, p: 0.35 },
    ];
    // One item of every type; the text box and the memo with every optional field (the memo stamped by a recording,
    // with a link of each kind).
    const items = [
      { id: an(1), type: 'highlight', color: 'yellow', createdAt: CREATED, rect: { x: 0.1, y: 0.2, w: 0.5, h: 0.028 } },
      {
        id: an(2),
        type: 'textHighlight',
        color: 'green',
        createdAt: CREATED,
        rects: [
          { x: 0.1, y: 0.3, w: 0.42, h: 0.05 },
          { x: 0.1, y: 0.36, w: 0.2, h: 0.05 },
        ],
        chars: [0, 12],
        engine: TEXT_ENGINE,
        text: 'Slide 2 text',
      },
      { id: an(3), type: 'rect', color: 'pink', createdAt: CREATED, rect: { x: 0.05, y: 0.5, w: 0.3, h: 0.2 } },
      { id: an(4), type: 'ellipse', color: 'blue', createdAt: CREATED, rect: { x: 0.4, y: 0.5, w: 0.15, h: 0.15 } },
      {
        id: an(5),
        type: 'text',
        color: 'blue',
        createdAt: CREATED,
        rect: { x: 0.6, y: 0.1, w: 0.3, h: 0.06 },
        text: '텍스트 상자\n두 줄',
        size: 16 / SLIDE_PT_HEIGHT,
        font: 'serif',
        bold: true,
        autoWidth: true,
      },
      {
        id: an(6),
        type: 'memo',
        color: 'yellow',
        createdAt: CREATED,
        recordedAt: { rid: RECORDING, t: 12.5 },
        at: { x: 0.7, y: 0.3 },
        text: '이게 왜 이렇게 되지?',
        tags: ['시험', '중요'],
        collapsed: false,
        tutor: true,
        links: [
          { kind: 'slide', slide: 3 },
          { kind: 'doc', docId: OTHER_DOC, slide: 2 },
          { kind: 'doc', docId: OTHER_DOC },
          { kind: 'recording', rid: RECORDING, t: 12.5 },
        ],
        size: 12 / SLIDE_PT_HEIGHT,
      },
      { id: an(7), type: 'ink', color: 'black', createdAt: CREATED, rect: INK_RECT, width: 0.0032, pts: encodeInkPoints(ink, INK_RECT) },
    ];

    before(async () => {
      await makeDoc(DOC, 3);
      // Slide 1 says "Slide 1" (deckPdf) and has a second line of three words.
      await makeDoc(PDF_DOC, 1, deckPdf(1, { draw: () => 'BT /F1 24 Tf 60 300 Td (Words on lines) Tj ET' }));
    });

    test('PATCH, GET …/annotations/:slide (every item type, hidden markers), the SSE `slide` event, the 409', async () => {
      const added = await call('PATCH', slide(2), {
        baseRev: 0,
        ops: [
          ...items.map((item) => ({ op: 'add', item })),
          { op: 'add', item: { id: an(8), type: 'rect', color: 'green', createdAt: CREATED, rect: { x: 0.2, y: 0.8, w: 0.1, h: 0.1 } } },
          { op: 'hideMarker', key: marker(1) },
          { op: 'hideMarker', key: marker(2) },
        ],
      });
      assert.equal(added.status, 200, JSON.stringify(added.json));
      const { status, json } = await call('GET', slide(2));
      assert.equal(status, 200);
      assert.deepEqual(json, added.json);
      await fixture('annotations-slide', json);

      // A second client writes; the first one's stream gets the ops as the server applied them.
      const events = openEvents(`/api/docs/${DOC}/annotations/events?client=contract-reader`);
      try {
        await events.subscribed();
        const patched = await call(
          'PATCH',
          slide(2),
          {
            baseRev: 1,
            ops: [
              { op: 'update', id: an(5), patch: { size: 24 / SLIDE_PT_HEIGHT, bold: null } },
              { op: 'update', id: an(6), patch: { text: '고친 메모', collapsed: true } },
              { op: 'remove', id: an(8) },
              { op: 'unhideMarker', key: marker(2) },
            ],
          },
          { [ANNOTATION_CLIENT_HEADER]: 'contract-writer' },
        );
        assert.equal(patched.status, 200, JSON.stringify(patched.json));
        await fixture('annotations-patch', patched.json);
        const event = await events.frame('slide');
        assert.equal((event as { rev: number }).rev, 2);
        await fixture('annotation-event-slide', event);
      } finally {
        await events.close();
      }

      const stale = await call('PATCH', slide(2), { baseRev: 1, ops: [{ op: 'remove', id: an(1) }] });
      assert.equal(stale.status, 409);
      assert.equal((stale.json as { current: { rev: number } }).current.rev, 2);
      await fixture('annotations-conflict', stale.json);
    });

    test('GET /api/docs/:id/annotations and GET /api/annotations/tags', async () => {
      // A memo on another slide (no recording, hidden from the tutor), so a tag counts twice.
      const memo = { id: an(9), type: 'memo', color: 'pink', createdAt: '2026-09-29T10:05:00.000Z', at: { x: 0.1, y: 0.1 }, text: '첫 줄\n둘째 줄\n셋째 줄', tags: ['시험'], collapsed: false, tutor: false, links: [] };
      assert.equal((await call('PATCH', slide(1), { baseRev: 0, ops: [{ op: 'add', item: memo }] })).status, 200);
      const summary = await call('GET', `/api/docs/${DOC}/annotations`);
      assert.equal(summary.status, 200);
      await fixture('annotations-summary', summary.json);
      const tags = await call('GET', '/api/annotations/tags');
      assert.equal(tags.status, 200);
      await fixture('annotations-tags', tags.json);
    });

    test('GET /api/docs/:id/annotations/removed (빠진 슬라이드)', async () => {
      // What a new version that dropped slide 2 of rev 1 leaves: its document with removedAt, and its old thumbnail.
      const current = await call('GET', slide(2));
      const dir = path.join(docPaths(DOC).annotationsDir, 'removed', 'r1');
      await fs.mkdir(dir, { recursive: true });
      await fs.writeFile(path.join(dir, '2.json'), JSON.stringify({ ...(current.json as object), removedAt: '2026-09-30T09:00:00.000Z' }));
      await fs.writeFile(path.join(dir, '2.webp'), 'not really a webp');
      const removed = await call('GET', `/api/docs/${DOC}/annotations/removed`);
      assert.equal(removed.status, 200, JSON.stringify(removed.json));
      await fixture('annotations-removed', removed.json);
    });

    test('GET /api/docs/:id/text-layout/:slide (missing, and as the PDF worker wrote it)', async () => {
      const missing = await call('GET', `/api/docs/${DOC}/text-layout/1`);
      assert.equal(missing.status, 404);
      assert.equal((missing.json as { pending: boolean }).pending, false);
      await fixture('text-layout-missing', missing.json);

      await runTextWorker({ kind: 'text', docDir: docPaths(PDF_DOC).dir, pageCount: 1 }).done;
      const layout = await call('GET', `/api/docs/${PDF_DOC}/text-layout/1`);
      assert.equal(layout.status, 200, JSON.stringify(layout.json));
      await fixture('text-layout', layout.json);
    });
  });

  // Chat (DESIGN §5, §21, §23): sessions, the SSE turns, the notes and the attachments of a question, on a server of
  // its own whose providers are fakes (no model is ever called; EASY_STUDY_AUTO_DIGEST=0 keeps the digest off). A
  // lecture of 3 slides with its PDF (the text inside a region) and slide images (the region's crop).
  describe('chat', () => {
    const DOC = 'contract-chat-ddd444';
    /** A lecture whose turn fails after it started (the SSE `error` event). */
    const BROKEN_DOC = 'contract-chat-eee555';
    const CREATED = '2026-09-29T11:00:00.000Z';
    const MEMO = 'an-0000000000a1';
    const INK = 'an-0000000000a2';
    const INK_RECT = { x: 0.1, y: 0.22, w: 0.2, h: 0.05 };
    const REGION = { x: 0.05, y: 0.1, w: 0.5, h: 0.25 };
    // An answer with Markdown, inline and display math and a code block.
    const ANSWER = [
      '**라운드 로빈**의 평균 대기 시간은 $\\bar{W} = \\frac{1}{n}\\sum_{i=1}^{n} W_i$ 입니다.',
      '',
      '$$',
      'W_i = T_i^{\\mathrm{end}} - A_i - B_i',
      '$$',
      '',
      '```python',
      'def average_wait(waits):',
      '    return sum(waits) / len(waits)',
      '```',
    ].join('\n');
    const PRIME_USAGE: TokenUsage = { input: 41_000, cacheWrite: 39_000, output: 900 };
    const QUESTION_USAGE: TokenUsage = { input: 47_213, cachedInput: 41_000, output: 820, reasoning: 120 };
    // usedPercent with a fraction: the native client's round trip writes an f64 back as 12.0, another JSON number than 12.
    const LIMITS: UsageLimits = {
      at: '2026-09-29T00:00:00.000Z',
      status: 'warning',
      windows: [
        { minutes: 300, usedPercent: 81.5, resetsAt: '2026-09-29T02:00:00.000Z', binding: true },
        { minutes: 10_080, usedPercent: 9.25, resetsAt: '2026-10-02T00:00:00.000Z' },
        { minutes: 10_080, usedPercent: 3.5, label: 'Opus' },
      ],
    };
    const INFOS: ProviderInfo[] = [
      {
        id: 'claude-code',
        label: 'Claude Code',
        kind: 'cli',
        available: true,
        models: [
          { id: '', label: 'CLI 기본값' },
          { id: 'sonnet', label: 'Sonnet' },
        ],
        defaultModel: '',
        efforts: [
          { id: 'low', label: '낮음' },
          { id: 'high', label: '높음' },
        ],
      },
      {
        id: 'codex',
        label: 'Codex',
        kind: 'cli',
        available: true,
        models: [{ id: 'gpt-5.5', label: 'GPT-5.5' }],
        defaultModel: 'gpt-5.5',
        efforts: [
          { id: 'medium', label: '보통' },
          { id: 'high', label: '높음' },
        ],
      },
      { id: 'anthropic-api', label: 'Anthropic API', kind: 'api', available: true, models: [], defaultModel: 'claude-sonnet' },
      { id: 'openai-api', label: 'OpenAI API', kind: 'api', available: false, reason: 'OPENAI_API_KEY가 없습니다', models: [], defaultModel: '' },
    ];

    type Script = (input: ProviderRunInput) => Promise<ProviderRunResult>;
    /** A fake LLM: a turn runs its `script`, which each test sets. */
    const fakeProvider = (id: ProviderId, kind: Provider['kind']) => {
      const provider: Provider & { script: Script } = {
        id,
        label: `Fake ${id}`,
        kind,
        models: [{ id: '', label: 'default' }],
        defaultModel: '',
        maxImagesPerConversation: 90,
        script: () => Promise.reject(new Error('no script')),
        detect: async () => ({ available: true }),
        run: (input) => provider.script(input),
      };
      return provider;
    };
    const claude = fakeProvider('claude-code', 'cli');
    const codex = fakeProvider('codex', 'cli');
    const anthropic = fakeProvider('anthropic-api', 'api');
    /** Streams `text` in two parts around a status line, with the usage reported live (a first count, then the call's) and `limits`. */
    const answer =
      (text: string, usage?: TokenUsage, limits?: UsageLimits): Script =>
      async (input) => {
        if (usage) input.onUsage?.({ ...usage, output: 1 });
        const half = Math.ceil(text.length / 2);
        input.onDelta(text.slice(0, half));
        input.onStatus('슬라이드 2 이미지를 읽는 중');
        input.onDelta(text.slice(half));
        if (usage) input.onUsage?.(usage);
        if (limits) input.onLimits?.(limits);
        return { text, resume: { cliSessionId: 'fake-cli-session' } };
      };
    const deps: ChatDeps = {
      ...defaultChatDeps(),
      getProvider: (id) => [claude, codex, anthropic].find((provider) => provider.id === id),
      checkProvider: async () => ({ available: true }),
      // The defaults, whatever the environment of the run says.
      contextSettings: () => defaultContextSettings({}),
      // No CLI budget: a turn never waits for a slot (nor says so).
      cliSlot: undefined,
      // Only stateless (anthropic-api) sessions record their answers here: such a turn fails after it started.
      appendHistory: () => {
        throw new Error('대화 기록을 저장하지 못했습니다');
      },
    };

    let chatServer: ReturnType<express.Express['listen']> | null = null;
    let origin = '';
    let sessionId = '';
    let imageId = '';
    let regionId = '';
    const chat = (method: string, route: string, body?: unknown, headers?: Record<string, string>) => callAt(origin, method, route, body, headers);
    const sessionRoute = () => `/api/docs/${DOC}/sessions/${sessionId}`;

    /** A turn's SSE answer, read as it streams: its events (each frame's `event:` is its event's `type`). */
    async function turn(route: string, body: unknown, deckRev = 0) {
      const res = await fetch(`${origin}${route}`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', [DECK_REV_HEADER]: String(deckRev) },
        body: JSON.stringify(body),
      });
      if (res.status !== 200 || !res.body) assert.fail(`HTTP ${res.status}: ${await res.text()}`);
      assert.equal(res.headers.get('content-type'), 'text/event-stream');
      const reader = res.body.getReader();
      const decoder = new TextDecoder();
      const events: StreamEvent[] = [];
      let buffer = '';
      /** Reads until `enough` (or the end of the stream). */
      const read = async (enough: () => boolean = () => false) => {
        while (!enough()) {
          const { value, done } = await reader.read();
          if (done) break;
          buffer += decoder.decode(value, { stream: true });
          let cut: number;
          while ((cut = buffer.indexOf('\n\n')) >= 0) {
            const raw = buffer.slice(0, cut);
            buffer = buffer.slice(cut + 2);
            const event = /^event: (.+)$/m.exec(raw)?.[1];
            const data = /^data: (.+)$/m.exec(raw)?.[1];
            if (!event || !data) continue; // `: ping`
            const parsed = JSON.parse(data) as StreamEvent;
            assert.equal(parsed.type, event);
            events.push(parsed);
          }
        }
        return events;
      };
      return { events, read };
    }

    const types = (events: StreamEvent[]) => events.map((event) => event.type);
    const last = <T extends StreamEvent['type']>(events: StreamEvent[], type: T) => {
      const event = events.at(-1);
      assert.equal(event?.type, type);
      return event as Extract<StreamEvent, { type: T }>;
    };

    before(async () => {
      await makeDoc(DOC, 3, deckPdf(3));
      await makeDoc(BROKEN_DOC, 3);
      for (let n = 1; n <= 3; n++) {
        await sharp({ create: { width: 960, height: 540, channels: 3, background: { r: 250, g: 250, b: 245 } } })
          .png()
          .toFile(path.join(docPaths(DOC).slidesDir, slideFileName(n, 3)));
      }
      const app = express();
      app.use('/api', createApiRouter({ providerInfos: async () => INFOS, chatDeps: deps }));
      chatServer = await new Promise<ReturnType<express.Express['listen']>>((resolve) => {
        const s = app.listen(0, '127.0.0.1', () => resolve(s));
      });
      origin = `http://127.0.0.1:${(chatServer.address() as AddressInfo).port}`;
    });

    after(async () => {
      await new Promise<void>((resolve) => (chatServer ? chatServer.close(() => resolve()) : resolve()));
    });

    test('POST …/attachments (an image), POST …/regions (from a 필기, with its 펜 stroke), DELETE …/attachments/:id', async () => {
      // The memo the region is made from, and a 펜 stroke inside the region (drawn into its crop).
      const ink = [
        { x: 0.11, y: 0.23, p: 0.5 },
        { x: 0.2, y: 0.26, p: 0.6 },
        { x: 0.29, y: 0.24, p: 0.4 },
      ];
      const items = [
        { id: MEMO, type: 'memo', color: 'yellow', createdAt: CREATED, at: { x: 0.7, y: 0.3 }, text: '시간 할당량은 어떻게 정하지?', tags: [], collapsed: false, tutor: true, links: [] },
        { id: INK, type: 'ink', color: 'red', createdAt: CREATED, rect: INK_RECT, width: 0.0032, pts: encodeInkPoints(ink, INK_RECT) },
      ];
      const patched = await chat('PATCH', `/api/docs/${DOC}/annotations/2`, { baseRev: 0, ops: items.map((item) => ({ op: 'add', item })) });
      assert.equal(patched.status, 200, JSON.stringify(patched.json));

      // An image as the composer sends it: the raw bytes, X-Filename URI-encoded.
      const png = await sharp({ create: { width: 60, height: 40, channels: 3, background: { r: 30, g: 90, b: 160 } } }).png().toBuffer();
      const upload = (name?: string) =>
        fetch(`${origin}/api/docs/${DOC}/attachments`, {
          method: 'POST',
          headers: { 'Content-Type': 'image/png', ...(name ? { 'X-Filename': encodeURIComponent(name) } : {}) },
          body: png,
        });
      const uploaded = await upload('칠판 사진.png');
      const image = (await uploaded.json()) as Attachment;
      assert.equal(uploaded.status, 201, JSON.stringify(image));
      imageId = image.id;
      alias(imageId, '<image-attachment>');
      await fixture('attachment-image', image);
      // Its stored image (binary: no fixture).
      const stored = await fetch(`${origin}/api/docs/${DOC}/attachments/${imageId}`);
      assert.equal(stored.status, 200);
      assert.match(stored.headers.get('content-type') ?? '', /^image\/(jpeg|png)$/);
      await stored.arrayBuffer();

      const region = await chat('POST', `/api/docs/${DOC}/regions`, { slide: 2, rect: REGION, annotationId: MEMO }, { [DECK_REV_HEADER]: '0' });
      assert.equal(region.status, 201, JSON.stringify(region.json));
      const made = region.json as Attachment;
      assert.equal(made.annotation?.type, 'memo');
      assert.equal(made.inked, true);
      assert.ok(made.text, 'the PDF text inside the region');
      regionId = made.id;
      alias(regionId, '<region-attachment>');
      await fixture('attachment-region', made);
      // A region for another deck than the lecture's: 409 { error, deckRev } (as chat-deck-changed).
      const stale = await chat('POST', `/api/docs/${DOC}/regions`, { slide: 2, rect: REGION }, { [DECK_REV_HEADER]: '3' });
      assert.equal(stale.status, 409);
      assert.equal((stale.json as { deckRev: number }).deckRev, 0);

      // An attachment no message uses goes (204).
      const spare = (await (await upload()).json()) as Attachment;
      assert.equal((await fetch(`${origin}/api/docs/${DOC}/attachments/${spare.id}`, { method: 'DELETE' })).status, 204);
    });

    test('POST …/sessions (and a provider it refuses)', async () => {
      const refused = await chat('POST', `/api/docs/${DOC}/sessions`, { provider: 'openai-api' });
      assert.equal(refused.status, 400);
      await fixture('session-create-refused', refused.json);

      const created = await chat('POST', `/api/docs/${DOC}/sessions`, { provider: 'claude-code', model: 'sonnet', effort: 'high', title: '라운드 로빈 질문' });
      assert.equal(created.status, 201, JSON.stringify(created.json));
      sessionId = (created.json as Session).id;
      alias(sessionId, '<session>');
      await fixture('session-created', created.json);
    });

    test('POST …/prime and …/messages: the SSE turns (start, usage, delta, status, done)', async () => {
      claude.script = answer('강의 자료를 모두 읽었습니다. 궁금한 것을 물어보세요.', PRIME_USAGE);
      const prime = await (await turn(`${sessionRoute()}/prime`, { slide: 2 })).read();
      assert.deepEqual(types(prime), ['start', 'usage', 'delta', 'status', 'delta', 'usage', 'done']);
      assert.equal(last(prime, 'done').assistantMessage.status, 'complete');
      await fixture('chat-prime', prime);

      // With both attachments, and the memo of slide 2 for the tutor.
      claude.script = answer(ANSWER, QUESTION_USAGE, LIMITS);
      const question = await (await turn(`${sessionRoute()}/messages`, { text: '평균 대기 시간은 어떻게 구하나요?', slide: 2, neighbors: 1, attachments: [imageId, regionId] })).read();
      assert.deepEqual(types(question), ['start', 'usage', 'delta', 'status', 'delta', 'usage', 'usage', 'done']);
      const done = last(question, 'done');
      assert.equal(done.assistantMessage.text, ANSWER);
      assert.deepEqual(done.assistantMessage.usage, QUESTION_USAGE);
      assert.equal((done.session as Session).messages.length, 4, '`done` carries the session with its messages');
      const start = question[0] as Extract<StreamEvent, { type: 'start' }>;
      assert.equal(start.userMessage.context?.attachments, 2);
      assert.equal(start.userMessage.context?.memos, 1);
      await fixture('chat-question', question);
    });

    test('refused turns: 409 for another deck, 400, an attachment in use', async () => {
      // The slide numbers are of another deck than the lecture's (DECK_REV_HEADER): nothing is stored.
      const stale = await chat('POST', `${sessionRoute()}/messages`, { text: '다른 덱의 질문', slide: 2 }, { [DECK_REV_HEADER]: '7' });
      assert.equal(stale.status, 409);
      await fixture('chat-deck-changed', stale.json);
      const empty = await chat('POST', `${sessionRoute()}/messages`, { text: '  ', slide: 2 });
      assert.equal(empty.status, 400);
      await fixture('chat-refused', empty.json);
      const inUse = await chat('DELETE', `/api/docs/${DOC}/attachments/${imageId}`);
      assert.equal(inUse.status, 409);
      await fixture('attachment-in-use', inUse.json);
    });

    test('409 while answering (a second question, a LLM switch), POST …/abort', async () => {
      claude.script = (input) => {
        input.onDelta('지금까지 쓴 ');
        return new Promise((_resolve, reject) => {
          const stop = () => reject(Object.assign(new Error('aborted'), { name: 'AbortError' }));
          if (input.signal.aborted) stop();
          else input.signal.addEventListener('abort', stop, { once: true });
        });
      };
      const running = await turn(`${sessionRoute()}/messages`, { text: '라운드 로빈과 FCFS를 비교해 줘', slide: 3 });
      await running.read(() => running.events.some((event) => event.type === 'delta'));

      const busy = await chat('POST', `${sessionRoute()}/messages`, { text: '하나 더', slide: 3 });
      assert.equal(busy.status, 409);
      await fixture('chat-busy', busy.json);
      const switching = await chat('PATCH', sessionRoute(), { provider: 'codex' });
      assert.equal(switching.status, 409);
      await fixture('session-update-busy', switching.json);

      assert.equal((await fetch(`${origin}${sessionRoute()}/abort`, { method: 'POST' })).status, 204);
      const aborted = await running.read();
      assert.deepEqual(types(aborted), ['start', 'delta', 'done']);
      assert.equal(last(aborted, 'done').assistantMessage.status, 'aborted');
      await fixture('chat-aborted', aborted);
    });

    test('a failed turn, a turn retried in a new provider conversation, GET …/sessions/:sid', async () => {
      claude.script = async (input) => {
        input.onDelta('답을 쓰다가 ');
        throw new Error('Fake CLI가 종료 코드 1로 끝났습니다');
      };
      const failed = await (await turn(`${sessionRoute()}/messages`, { text: '선점형인가요?', slide: 1, memos: false })).read();
      assert.deepEqual(types(failed), ['start', 'delta', 'done']);
      assert.equal(last(failed, 'done').assistantMessage.status, 'error');
      await fixture('chat-failed', failed);

      // The provider lost the conversation: the turn is retried in a new one (the server's status line, and
      // context.recoveredFrom on the stored question).
      claude.script = async (input) => {
        if (input.resume !== null) throw new ProviderError('No conversation found with session ID fake-cli-session', 'resume_invalid');
        return answer('새 대화에서 다시 답합니다: 네, 선점형입니다.')(input);
      };
      const recovered = await (await turn(`${sessionRoute()}/messages`, { text: '선점형인가요?', slide: 1 })).read();
      assert.deepEqual(types(recovered), ['start', 'status', 'delta', 'status', 'delta', 'done']);

      const session = await chat('GET', sessionRoute());
      assert.equal(session.status, 200);
      const messages = (session.json as Session).messages;
      assert.deepEqual(
        messages.filter((m) => m.role === 'assistant').map((m) => m.status),
        ['complete', 'complete', 'aborted', 'error', 'complete'],
      );
      assert.equal(messages.at(-2)?.context?.recoveredFrom, 'resume_invalid');
      await fixture('session', session.json);
    });

    test('PATCH …/sessions/:sid (another LLM), GET …/sessions, GET …/notes', async () => {
      const same = await chat('PATCH', sessionRoute(), { provider: 'claude-code', model: 'sonnet', effort: 'high' });
      assert.equal(same.status, 200);
      assert.equal((same.json as Session).switches, undefined);
      const switched = await chat('PATCH', sessionRoute(), { provider: 'codex', model: 'gpt-5.5', effort: 'medium' });
      assert.equal(switched.status, 200, JSON.stringify(switched.json));
      assert.equal((switched.json as Session).switches?.length, 1);

      codex.script = answer('Codex가 이어서 답합니다.', { input: 9_000, output: 300 });
      const next = await (await turn(`${sessionRoute()}/messages`, { text: '지금까지 내용을 정리해 줘', slide: 2 })).read();
      assert.equal((next[0] as Extract<StreamEvent, { type: 'start' }>).userMessage.context?.switched, true);

      const list = await chat('GET', `/api/docs/${DOC}/sessions`);
      assert.equal(list.status, 200);
      await fixture('sessions', list.json);
      const notes = await chat('GET', `/api/docs/${DOC}/notes`);
      assert.equal(notes.status, 200);
      await fixture('notes', notes.json);
    });

    test('a turn that fails after it started (the SSE `error` event), DELETE …/sessions/:sid', async () => {
      const created = await chat('POST', `/api/docs/${BROKEN_DOC}/sessions`, { provider: 'anthropic-api', title: '기록하지 못하는 대화' });
      assert.equal(created.status, 201, JSON.stringify(created.json));
      const id = (created.json as Session).id;
      alias(id, '<broken-session>');
      anthropic.script = answer('답은 다 썼지만 기록하지 못합니다.');
      const events = await (await turn(`/api/docs/${BROKEN_DOC}/sessions/${id}/messages`, { text: '마지막 질문', slide: 1 })).read();
      assert.deepEqual(types(events), ['start', 'delta', 'status', 'delta', 'error']);
      await fixture('chat-error-event', events);

      assert.equal((await fetch(`${origin}/api/docs/${BROKEN_DOC}/sessions/${id}`, { method: 'DELETE' })).status, 204);
      assert.equal((await chat('GET', `/api/docs/${BROKEN_DOC}/sessions/${id}`)).status, 404);
    });
  });
});
