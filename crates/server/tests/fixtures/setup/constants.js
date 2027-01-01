// What a bot does to the game constants, each tick after printing what Game setup made of the last tick's: overwritten,
// deleted, changed inside, made read-only, given a setter of its own, and deleted under a setter on Object.prototype.
var sets = [], inherited = [], held = {};
module.exports.loop = function () {
    var keys = Object.keys(global), own = Object.getOwnPropertyDescriptor(global, 'TOWER_HITS');
    console.log('probe', Game.time, FIND_CREEPS, global.FIND_CREEPS, TOWER_HITS, JSON.stringify(own), BODYPART_COST.move,
        held.cost === BODYPART_COST, LOOK_CREEPS, global.LOOK_CREEPS, sets.join(), inherited.join(),
        global.hasOwnProperty('TERRAIN_MASK_WALL'), keys.length, keys.indexOf('TOWER_HITS') > keys.indexOf('FIND_CREEPS'),
        keys.filter(k => /^[A-Z][A-Z0-9_]*$/.test(k)).slice(-3).join());
    sets = [];
    inherited = [];
    held.cost = BODYPART_COST;
    BODYPART_COST.move = 1;
    if (Game.time % 2) global.FIND_CREEPS = 5; else FIND_CREEPS = {not: 'a number'};
    delete global.TOWER_HITS;
    if (Game.time == 3) Object.defineProperty(global, 'LOOK_CREEPS', {value: 'mine', writable: false});
    if (Game.time == 4) {
        Object.defineProperty(global, 'COLOR_RED', {configurable: true, enumerable: true, get() { return 'red'; },
            set(v) { sets.push(v + (this === global)); }});
    }
    if (Game.time == 6) {
        Object.defineProperty(Object.prototype, 'TERRAIN_MASK_WALL', {configurable: true, get() { return 'wall'; },
            set(v) { inherited.push(v + (this === global)); }});
        delete global.TERRAIN_MASK_WALL;
    }
    if (Game.time == 9) delete Object.prototype.TERRAIN_MASK_WALL;
};
