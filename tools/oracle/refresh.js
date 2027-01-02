// Plays the scenarios of oracle fixtures again with the present reference/ and writes the new results:
//   node22 tools/oracle/refresh.js <fixture.ndjson …>
// Prints for each file how many results changed, and the first difference of up to five of them.
'use strict';
const fs = require('fs');
const { runFixture, log } = require('./processor');
const diff = (a, b, at = '') => {
  if (JSON.stringify(a) === JSON.stringify(b)) return null;
  if (a && b && typeof a === 'object' && typeof b === 'object' && Array.isArray(a) === Array.isArray(b)) {
    for (const k of new Set([...Object.keys(a), ...Object.keys(b)])) { const d = diff(a[k], b[k], `${at}.${k}`); if (d) return d; }
    return `${at}: key order`;
  }
  return `${at}: ${JSON.stringify(a)} -> ${JSON.stringify(b)}`.slice(0, 260);
};
(async () => {
  for (const f of process.argv.slice(2)) {
    const lines = fs.readFileSync(f, 'utf8').split('\n').filter((l) => l.trim()).map((l) => JSON.parse(l));
    let changed = 0;
    for (const c of lines) {
      if (!c.scenario) throw new Error(`${f}: no scenario`);
      const now = await runFixture(c.scenario);
      const strip = ({ reached, ...r }) => r;
      const d = diff(strip(c.result), strip(JSON.parse(JSON.stringify(now))));
      if (d && ++changed <= 5) log(`  ${c.name}: ${d}`);
      c.result = now;
    }
    fs.writeFileSync(f, lines.map((l) => JSON.stringify(l)).join('\n') + '\n');
    log(`${f}: ${changed} of ${lines.length} results changed`);
  }
  process.exit(0);
})().catch((e) => { log(e && e.stack || e); process.exit(1); });
