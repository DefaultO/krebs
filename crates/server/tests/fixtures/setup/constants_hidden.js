// A module that closes the function around it can declare names at the top level of its script, where they hide the
// global object's properties. The constants still go to the global object, and the bot's own variables stay as they are.
// `late` is a second such module, required in tick 5.
module.exports.loop = function () {
    console.log('probe', Game.time, FIND_CREEPS, global.FIND_CREEPS, FIND_SOURCES, global.FIND_SOURCES, typeof TOWER_HITS,
        global.TOWER_HITS, JSON.stringify(LOOK_CREEPS), global.LOOK_CREEPS, TOUGH, global.TOUGH);
    global.FIND_CREEPS = global.FIND_SOURCES = global.TOWER_HITS = global.LOOK_CREEPS = global.TOUGH = 0;
    FIND_CREEPS += '+';
    if (Game.time == 5) require('late');
};
})(__module, __module.exports);
let FIND_CREEPS = 'let';
const FIND_SOURCES = 'const';
class TOWER_HITS {}
(function () {
