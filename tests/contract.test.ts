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
import { createApiRouter } from '../server/index.ts';
import { stopMathWorker } from '../server/mathWorker.ts';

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

async function call(method: string, route: string, body?: unknown): Promise<{ status: number; json: unknown }> {
  const res = await fetch(`${base}${route}`, {
    method,
    headers: body === undefined ? {} : { 'Content-Type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  return { status: res.status, json: await res.json() };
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
});
