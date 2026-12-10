// Spike stand-in for the planned POST /api/math: TeX -> self-contained SVG (currentColor) + size in ex + vertical-align.
import { mathjax } from 'mathjax-full/js/mathjax.js';
import { TeX } from 'mathjax-full/js/input/tex.js';
import { SVG } from 'mathjax-full/js/output/svg.js';
import { liteAdaptor } from 'mathjax-full/js/adaptors/liteAdaptor.js';
import { RegisterHTMLHandler } from 'mathjax-full/js/handlers/html.js';
import { AllPackages } from 'mathjax-full/js/input/tex/AllPackages.js';
import fs from 'node:fs';

const adaptor = liteAdaptor();
RegisterHTMLHandler(adaptor);
const doc = mathjax.document('', { InputJax: new TeX({ packages: AllPackages }), OutputJax: new SVG({ fontCache: 'none' }) });
const items = JSON.parse(fs.readFileSync(0, 'utf8'));
const out = items.map(({ tex, display }) => {
  const node = doc.convert(tex, { display });
  const svg = adaptor.firstChild(node);
  const style = adaptor.getAttribute(svg, 'style') || '';
  const valign = Number((/vertical-align:\s*(-?[\d.]+)ex/.exec(style) || [0, 0])[1]);
  const widthEx = parseFloat(adaptor.getAttribute(svg, 'width'));
  const heightEx = parseFloat(adaptor.getAttribute(svg, 'height'));
  const error = adaptor.outerHTML(node).includes('data-mjx-error') || undefined;
  return { tex, display, svg: adaptor.outerHTML(svg), widthEx, heightEx, valignEx: valign, error };
});
process.stdout.write(JSON.stringify(out));
