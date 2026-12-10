// POST /api/math and the math worker (DESIGN §30): TeX → SVG with MathJax in a child process, one result per formula,
// TeX errors as { error }, cached by (display, TeX); GET /api/health tells the API revision and the features.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import type { AddressInfo } from 'node:net';
import os from 'node:os';
import path from 'node:path';
import { after, before, describe, test } from 'node:test';
import express from 'express';
import { API_VERSION, MATH_MAX_ITEMS, MATH_MAX_TEX_CHARS } from '../shared/types.ts';
import type { HealthResponse, MathRendered, MathResponse, MathResult } from '../shared/types.ts';
import { createApiRouter } from '../server/index.ts';
import { clearMathCache, parseMathItems, renderMath, stopMathWorker } from '../server/mathWorker.ts';

let tmpRoot = '';
let server: ReturnType<express.Express['listen']> | null = null;
let base = '';

before(async () => {
  tmpRoot = await fs.mkdtemp(path.join(os.tmpdir(), 'easy-study-math-'));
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

function rendered(result: MathResult | undefined): MathRendered {
  assert.ok(result && !('error' in result), `expected a drawn formula, got ${JSON.stringify(result)}`);
  return result;
}

async function postMath(body: unknown): Promise<Response> {
  return fetch(`${base}/api/math`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
}

describe('math worker', () => {
  test('draws inline and display formulas as SVG in currentColor, sized in ex', async () => {
    const [inline, display] = await renderMath([{ tex: 'x^2' }, { tex: '\\sum_{i=1}^{n} i = \\frac{n(n+1)}{2}', display: true }]);
    for (const r of [rendered(inline), rendered(display)]) {
      assert.match(r.svg, /^<svg xmlns="http:\/\/www\.w3\.org\/2000\/svg" /);
      assert.match(r.svg, /currentColor/);
      assert.doesNotMatch(r.svg, /style=|role=|focusable=/);
      assert.match(r.svg, new RegExp(`width="${r.widthEx}ex"`));
      assert.ok(r.widthEx > 0 && r.heightEx > 0 && r.valignEx <= 0);
    }
    // The display sum is taller than x² and reaches further below the baseline.
    assert.ok(rendered(display).heightEx > rendered(inline).heightEx);
    assert.ok(rendered(display).valignEx < rendered(inline).valignEx);
  });

  test('a TeX error answers with its message, the other formulas are drawn', async () => {
    const [bad, good, undefinedMacro] = await renderMath([{ tex: '\\frac{a}{b' }, { tex: 'a+b' }, { tex: '\\nosuchmacro x' }]);
    assert.deepEqual(bad, { error: 'Missing close brace' });
    rendered(good);
    assert.ok(undefinedMacro && 'error' in undefinedMacro && undefinedMacro.error.includes('\\nosuchmacro'));
  });

  test('a recursive macro is stopped by MathJax, not by the timeout', async () => {
    const [r] = await renderMath([{ tex: '\\def\\a{\\a}\\a' }]);
    assert.ok(r && 'error' in r && /recursive|substitution/i.test(r.error), JSON.stringify(r));
  });

  test('a numbered equation is drawn without its number (a full-width layout is not an image)', async () => {
    const [tagged, plain] = await renderMath([
      { tex: 'E = mc^2 \\tag{1}', display: true },
      { tex: 'E = mc^2', display: true },
    ]);
    assert.equal(rendered(tagged).svg, rendered(plain).svg);
  });

  test('chemistry (mhchem) and colors work; \\href (html package) does not', async () => {
    const [ce, color, href] = await renderMath([{ tex: '\\ce{H2O}' }, { tex: '\\color{red}{x}' }, { tex: '\\href{https://example.com}{x}' }]);
    rendered(ce);
    assert.match(rendered(color).svg, /fill="red"/);
    assert.ok(href && 'error' in href);
  });

  test('same formulas are answered from the cache, inline and display apart', async () => {
    clearMathCache();
    const [first] = await renderMath([{ tex: 'y_1' }]);
    stopMathWorker(); // a cached formula needs no worker
    const t = performance.now();
    const [again, display] = await renderMath([{ tex: 'y_1' }, { tex: 'y_1', display: true }]);
    assert.ok(performance.now() - t < 5_000);
    assert.equal(again, first);
    assert.notEqual(display, first);
    rendered(display);
  });

  test('duplicates in one request are drawn once and answered in place', async () => {
    const results = await renderMath([{ tex: 'z' }, { tex: 'w' }, { tex: 'z' }]);
    assert.equal(results.length, 3);
    assert.equal(results[0], results[2]);
  });

  test('the worker comes back after it was stopped', async () => {
    stopMathWorker();
    rendered((await renderMath([{ tex: '\\alpha + \\beta' }]))[0]);
  });

  test('parseMathItems accepts only a well-formed request', () => {
    assert.deepEqual(parseMathItems({ items: [{ tex: 'a' }, { tex: 'b', display: true }] }), [
      { tex: 'a', display: false },
      { tex: 'b', display: true },
    ]);
    for (const bad of [
      null,
      'x',
      {},
      { items: [] },
      { items: 'a' },
      { items: [{}] },
      { items: [{ tex: 1 }] },
      { items: [{ tex: 'a', display: 'yes' }] },
      { items: [{ tex: 'a'.repeat(MATH_MAX_TEX_CHARS + 1) }] },
      { items: Array.from({ length: MATH_MAX_ITEMS + 1 }, () => ({ tex: 'a' })) },
    ]) {
      assert.equal(parseMathItems(bad), null, JSON.stringify(bad).slice(0, 80));
    }
  });
});

describe('HTTP', () => {
  test('POST /api/math answers one result per item', async () => {
    const res = await postMath({ items: [{ tex: 'x' }, { tex: '\\frac{1}{2}', display: true }, { tex: '\\bad' }] });
    assert.equal(res.status, 200);
    const body = (await res.json()) as MathResponse;
    assert.equal(body.results.length, 3);
    rendered(body.results[0]);
    rendered(body.results[1]);
    assert.ok('error' in body.results[2]!);
  });

  test('POST /api/math refuses a malformed body with 400', async () => {
    for (const body of [{}, { items: [] }, { items: [{ tex: 3 }] }]) {
      const res = await postMath(body);
      assert.equal(res.status, 400);
      assert.equal(typeof ((await res.json()) as { error: unknown }).error, 'string');
    }
  });

  test('GET /api/health tells the API revision and the math feature', async () => {
    const res = await fetch(`${base}/api/health`);
    const body = (await res.json()) as HealthResponse;
    assert.equal(body.api, API_VERSION);
    assert.deepEqual(body.features, ['math']);
  });
});
