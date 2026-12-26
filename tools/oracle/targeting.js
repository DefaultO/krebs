// Random scenes for the official targeting.js of the strongholds (engine 4.4.3), with fixed random numbers:
//   node tools/oracle/targeting.js <seed> <n>     n scenes → one line each on stdout
//   node tools/oracle/targeting.js gen            the fixture of the unit test (400 scenes)
// Line: {rng, gameTime, hostiles, defenders, towers, dangerous, tiers, after, answer, intents, next}. `rng` seeds the
// stream behind Math.random for classify() and again for focus(); `after`/`next` are the number the stream gives after
// each of the two, so a draw too many or too few shows.
'use strict';
const fake = require('./lib/fake-driver');
const { reference, prng, writeFixture } = require('./lib/common');
const rng = require('./lib/rng');
const C = fake.driver.constants;
const targeting = require(reference('engine/src/processor/intents/invader-core/stronghold/targeting.js'));
const { bodies } = require(reference('engine/src/processor/intents/invader-core/stronghold/creeps.js'));

const BOOSTS = { attack: ['UH', 'UH2O', 'XUH2O'], ranged_attack: ['KO', 'KHO2', 'XKHO2'], heal: ['LO', 'LHO2', 'XLHO2'], tough: ['GO', 'GHO2', 'XGHO2'], work: ['ZH', 'XZH2O', 'UO'], move: ['ZO', 'XZHO2'], carry: ['KH'], claim: [] };
const TYPES = Object.keys(BOOSTS);

// Damage falls on the first parts first (or anywhere, now and then), as recalc-body leaves it.
function wound(g, body, lost) {
  if (g.chance(0.1)) { for (const p of body) p.hits = g.pick([0, 100, g.int(101)]); return; }
  for (const p of body) { const d = Math.min(p.hits, lost); p.hits -= d; lost -= d; if (!lost) break; }
}

function creep(g, id, user, x, y, body) {
  const max = 100 * body.length;
  if (g.chance(0.4)) wound(g, body, g.int(max));
  if (g.chance(0.05)) for (const p of body) if (g.chance(0.3)) p._oldHits = g.int(101);
  const hits = body.reduce((a, p) => a + p.hits, 0);
  return { _id: id, type: 'creep', name: id, room: 'W1N1', user, x, y, body, hits: g.chance(0.05) ? hits + g.int(200) - 100 : hits, hitsMax: max, fatigue: 0, store: {}, storeCapacity: 0 };
}

function hostileBody(g) {
  const body = [];
  const boosted = g.chance(0.6);
  const add = (type, n) => { const boost = boosted && BOOSTS[type].length && g.chance(0.8) ? g.pick(BOOSTS[type]) : undefined; for (let k = 0; k < n; k++) body.push({ type, hits: 100, ...(boost ? { boost } : {}) }); };
  const kind = g.int(8);
  if (kind === 0) add('attack', 1), add('move', 1 + g.int(3)); // the small decoy
  else if (kind === 1) add('tough', g.int(12)), add('heal', 5 + g.int(20)), add('move', 5 + g.int(10));
  else if (kind === 2) add('tough', g.int(12)), add('work', 5 + g.int(25)), add('move', 5 + g.int(10));
  else if (kind === 3) add('tough', g.int(12)), add('ranged_attack', 1 + g.int(20)), add('heal', g.int(12)), add('move', 1 + g.int(10));
  else if (kind === 4) add('move', 1 + g.int(5)), add('carry', g.int(5)); // harmless
  else if (kind === 5) add('tough', 1 + g.int(5)); // harmless
  else for (let n = 1 + g.int(6); n > 0; n--) add(g.pick(TYPES), 1 + g.int(12));
  return body.slice(0, 50);
}

function defenderBody(g) {
  const b = bodies[g.pick(Object.keys(bodies))];
  return b.body.map((type, k) => ({ type, hits: 100, ...(b.boosts[k] ? { boost: b.boosts[k] } : {}) }));
}

function scene(seed, i) {
  const g = prng((seed * 49979687 + i) >>> 0);
  const gameTime = 1000 + g.int(1000000);
  const [cx, cy] = [5 + g.int(40), 5 + g.int(40)];
  const spread = g.pick([1, 2, 3, 6, 20]);
  const clamp = (v) => Math.max(0, Math.min(49, v));
  const near = (r) => [clamp(cx + g.int(2 * r + 1) - r), clamp(cy + g.int(2 * r + 1) - r)];
  // hostiles stand in groups, so that healers reach their neighbours
  const groups = Array.from({ length: 1 + g.int(3) }, () => near(spread + g.int(20)));
  const hostiles = [];
  for (let k = g.chance(0.05) ? 0 : 1 + g.int(9); k > 0; k--) {
    const [gx, gy] = g.pick(groups);
    const [x, y] = [clamp(gx + g.int(3) - 1), clamp(gy + g.int(3) - 1)];
    const id = `h${k}`;
    if (g.chance(0.15)) {
      const powers = {};
      for (let n = g.int(4); n > 0; n--) powers[1 + g.int(19)] = { level: g.int(6) };
      if (g.chance(0.6)) powers[C.PWR_DISRUPT_TOWER] = { level: g.int(6) };
      const hitsMax = 1000 * (1 + g.int(26));
      hostiles.push({ _id: id, type: 'powerCreep', name: id, room: 'W1N1', user: 'u1', x, y, hits: g.chance(0.5) ? hitsMax : 1 + g.int(hitsMax), hitsMax, ...(g.chance(0.9) ? { powers } : {}), store: {}, storeCapacity: 100 });
    } else hostiles.push(creep(g, id, g.pick(['u1', 'u1', 'u2']), x, y, hostileBody(g)));
  }
  const defenders = [];
  for (let k = g.int(10); k > 0; k--) {
    const [x, y] = g.chance(0.6) && hostiles.length ? (() => { const h = g.pick(hostiles); return [clamp(h.x + g.int(9) - 4), clamp(h.y + g.int(9) - 4)]; })() : near(3);
    defenders.push(creep(g, `defender${k}`, '2', x, y, defenderBody(g)));
  }
  const towers = [];
  for (let k = g.int(7); k > 0; k--) {
    const [x, y] = near(3);
    const effects = [];
    for (const power of [C.PWR_OPERATE_TOWER, C.PWR_DISRUPT_TOWER]) if (g.chance(0.2)) effects.push({ effect: power, power, level: 1 + g.int(5), endTime: gameTime + g.int(200) - 50 });
    if (g.chance(0.5)) effects.unshift({ effect: C.EFFECT_COLLAPSE_TIMER, power: C.EFFECT_COLLAPSE_TIMER, endTime: gameTime + 1000, duration: 75000 });
    towers.push({ _id: `t${k}`, type: 'tower', room: 'W1N1', user: '2', x, y, hits: 3000, hitsMax: 3000, ...(g.chance(0.9) ? { effects } : {}), store: { energy: g.chance(0.8) ? 1000 : g.pick([0, 9, 10, 11]) }, storeCapacityResource: { energy: 1000 } });
  }
  const seedOf = rng.mix64(BigInt(seed) * 1000003n + BigInt(i));
  return { rng: `0x${seedOf.toString(16)}`, gameTime, hostiles, defenders, towers };
}

// The official answers. Math.random (fake-driver's wrapper) is replaced by the scene's stream for each call.
function play(s) {
  const copy = JSON.parse(JSON.stringify(s));
  const seedOf = BigInt(s.rng);
  const list = { list: {}, set(id, name, data) { this.list[id] = this.list[id] || {}; this.list[id][name] = data; } };
  const targets = copy.hostiles.filter(targeting.isDangerous);
  let stream = rng.stream(seedOf);
  Math.random = stream.random;
  const tiers = targeting.classify(targets, copy.towers, copy.defenders, s.gameTime);
  const after = Math.random();
  stream = rng.stream(seedOf);
  Math.random = stream.random;
  const answer = targeting.focus({ intents: list, defenders: copy.defenders, towers: copy.towers, hostiles: copy.hostiles, gameTime: s.gameTime });
  const next = Math.random();
  if (JSON.stringify({ rng: s.rng, gameTime: s.gameTime, hostiles: copy.hostiles, defenders: copy.defenders, towers: copy.towers }) !== JSON.stringify(s)) throw new Error('the official code changed the scene');
  return Object.assign({}, s, { dangerous: targets.map((o) => o._id), tiers: tiers.map((t) => t.map((o) => o._id)), after, answer, intents: list.list, next });
}

module.exports = { hostileBody, defenderBody, wound };

if (require.main === module) main(...process.argv.slice(2));

function main(mode, count) {
  if (mode === 'gen') writeFixture('oracle/targeting/cases.ndjson', Array.from({ length: 400 }, (_, i) => play(scene(1, i))));
  else for (let i = 0; i < +count; i++) process.stdout.write(JSON.stringify(play(scene(+mode, i))) + '\n');
}
