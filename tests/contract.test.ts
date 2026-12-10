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
import { encodeInkPoints } from '../shared/ink.ts';
import { ANNOTATION_CLIENT_HEADER, SLIDE_PT_HEIGHT } from '../shared/types.ts';
import { runTextWorker } from '../server/imageWorker.ts';
import { createApiRouter } from '../server/index.ts';
import { docPaths } from '../server/library.ts';
import type { StoredDocMeta } from '../server/library.ts';
import { stopMathWorker } from '../server/mathWorker.ts';
import { TEXT_ENGINE, TEXT_ENGINE_FILE, textFileName } from '../server/pageNames.ts';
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

/** Placeholders for what changes from run to run. */
function normalize(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(normalize);
  if (value && typeof value === 'object') {
    return Object.fromEntries(
      Object.entries(value).map(([k, v]) => {
        if (k === 'libraryDir' && typeof v === 'string') return [k, '<libraryDir>'];
        if (k === 'version' && typeof v === 'string') return [k, '<version>'];
        // The server's clock (annotation items, slide documents, the applied ops of a PATCH); `createdAt` is the client's.
        if (k === 'updatedAt' && typeof v === 'string') return [k, '<updatedAt>'];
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

async function call(method: string, route: string, body?: unknown, headers: Record<string, string> = {}): Promise<{ status: number; json: unknown }> {
  const res = await fetch(`${base}${route}`, {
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
});
