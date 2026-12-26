//! mirror: reference/engine/src/processor/intents/invader-core/stronghold/targeting.js
//! parity: FAITHFUL
//!
//! Since engine 4.4.3 (commit 34166100). Math.random draws come from the room stream (RNG-SITES) in vanilla's call
//! order: the noise of each target, then one for the focus target, or one for each tower and each defender that picks.

use super::stronghold::Context;
use crate::atom;
use crate::constants as C;
use crate::doc::Atom;
use crate::live::{to_number, truthy, Crash, O, V};
use crate::processor::common::fake_runtime::Intents;
use crate::processor::global::obj;
use crate::processor::intents::creeps::keepers::pretick::lodash_extremum;
use crate::processor::{eq_str, ge, get_or_undef, gt, lodash_find, lodash_match, lodash_match_str, lodash_sum, lodash_values, prop, RoomScope};
use crate::utils::{calc_body_damage, calc_body_effectiveness, dist};

const ESTIMATE_NOISE: f64 = 0.15;
const MASS_ATTACK_TARGETS: usize = 3;

/// `list[Math.floor(Math.random() * list.length)]` of a list that is not empty.
fn pick_random<'a>(list: &'a [O], scope: &mut RoomScope) -> &'a O {
    &list[(scope.rng.random() * list.len() as f64).floor() as usize]
}

/// `_.some(creep.body, {type})`: a lost part counts too.
fn has_part(creep: &O, part: &str) -> bool {
    lodash_values(&creep.get(atom!("body"))).iter().any(|p| lodash_match_str(p, atom!("type"), part))
}

fn is_melee(creep: &O) -> bool {
    has_part(creep, C::ATTACK)
}

fn is_ranger(creep: &O) -> bool {
    has_part(creep, C::RANGED_ATTACK)
}

pub fn is_dangerous(object: &O) -> bool {
    if object.eq_str(atom!("type"), "powerCreep") {
        let powers = object.get(atom!("powers"));
        let power = get_or_undef(&powers, Atom::intern(&C::PWR_DISRUPT_TOWER.to_string()));
        return truthy(&power) && gt(&get_or_undef(&power, atom!("level")), &V::Num(0.0));
    }
    lodash_values(&object.get(atom!("body"))).iter().any(|part| {
        let ty = get_or_undef(part, atom!("type"));
        gt(&get_or_undef(part, atom!("hits")), &V::Num(0.0)) && [C::ATTACK, C::RANGED_ATTACK, C::WORK, C::HEAL].iter().any(|t| eq_str(&ty, t))
    })
}

fn range(a: &O, b: &O) -> f64 {
    dist(&V::Obj(a.clone()), &V::Obj(b.clone()))
}

fn tower_damage(tower: &O, target: &O, game_time: f64) -> f64 {
    let mut r = range(target, tower);
    let mut amount = C::TOWER_POWER_ATTACK as f64;
    if r > C::TOWER_OPTIMAL_RANGE as f64 {
        if r > C::TOWER_FALLOFF_RANGE as f64 {
            r = C::TOWER_FALLOFF_RANGE as f64;
        }
        amount -= amount * C::TOWER_FALLOFF * (r - C::TOWER_OPTIMAL_RANGE as f64) / (C::TOWER_FALLOFF_RANGE - C::TOWER_OPTIMAL_RANGE) as f64;
    }
    for power in [C::PWR_OPERATE_TOWER, C::PWR_DISRUPT_TOWER] {
        let p = V::Num(power as f64);
        if let Some(effect) = lodash_find(&tower.get(atom!("effects")), |e| lodash_match(e, atom!("power"), &p)) {
            if gt(&get_or_undef(&effect, atom!("endTime")), &V::Num(game_time)) {
                let i = to_number(&get_or_undef(&effect, atom!("level"))) - 1.0;
                amount *= C::power_info(power).and_then(|pi| pi.effect).filter(|_| (0.0..5.0).contains(&i) && i.fract() == 0.0).map_or(f64::NAN, |e| e[i as usize]);
            }
        }
    }
    amount.floor()
}

/// `_.sum(list, iteratee)` with an iteratee of one argument (arraySum: from the last element, `+x || 0`).
fn sum(list: &[O], mut f: impl FnMut(&O) -> Result<f64, Crash>) -> Result<f64, Crash> {
    let mut total = 0.0;
    for o in list.iter().rev() {
        total += lodash_sum(&[V::Num(f(o)?)]);
    }
    Ok(total)
}

fn volley_damage(target: &O, towers: &[O], defenders: &[O], game_time: f64) -> Result<f64, Crash> {
    let damage = sum(towers, |tower| Ok(tower_damage(tower, target, game_time)))?;
    Ok(damage
        + sum(defenders, |defender| {
            let r = range(defender, target);
            let body = defender.get(atom!("body"));
            let mut d = 0.0;
            if r <= 3.0 && is_ranger(defender) {
                d += calc_body_effectiveness(&body, C::RANGED_ATTACK, "rangedAttack", C::RANGED_ATTACK_POWER as f64, false)?;
            }
            if r <= 1.0 && is_melee(defender) {
                d += calc_body_effectiveness(&body, C::ATTACK, "attack", C::ATTACK_POWER as f64, false)?;
            }
            Ok(d)
        })?)
}

fn max_heal(target: &O, hostiles: &[O]) -> Result<f64, Crash> {
    sum(hostiles, |healer| {
        if !healer.eq_str(atom!("type"), "creep") || range(healer, target) > 1.0 {
            return Ok(0.0);
        }
        calc_body_effectiveness(&healer.get(atom!("body")), C::HEAL, "heal", C::HEAL_POWER as f64, false)
    })
}

/// The targets in three tiers: dies even if everybody beside it heals it; dies unhealed; survives the volley.
pub fn classify(targets: &[O], towers: &[O], defenders: &[O], scope: &mut RoomScope) -> Result<[Vec<O>; 3], Crash> {
    let game_time = scope.game_time as f64;
    let mut tiers = [Vec::new(), Vec::new(), Vec::new()];
    for target in targets {
        let noise = 1.0 + (2.0 * scope.rng.random() - 1.0) * ESTIMATE_NOISE;
        let volley = volley_damage(target, towers, defenders, game_time)? * noise;
        let body = target.get(atom!("body"));
        let damage = if truthy(&body) { calc_body_damage(&body, volley)? } else { volley };
        let hits = target.get(atom!("hits"));
        let tier = if ge(&V::Num(damage - max_heal(target, targets)?), &hits) {
            0
        } else if ge(&V::Num(damage), &hits) {
            1
        } else {
            2
        };
        tiers[tier].push(target.clone());
    }
    Ok(tiers)
}

fn melee_attack(intents: &Intents, creep: &O, target: &O) {
    intents.set(&creep.get(atom!("_id")), "attack", obj(vec![("id", target.get(atom!("_id"))), ("x", target.get(atom!("x"))), ("y", target.get(atom!("y")))]));
}

fn ranged_attack(intents: &Intents, creep: &O, target: &O) {
    if range(creep, target) <= 1.0 {
        intents.set(&creep.get(atom!("_id")), "rangedMassAttack", obj(vec![]));
    } else {
        intents.set(&creep.get(atom!("_id")), "rangedAttack", obj(vec![("id", target.get(atom!("_id")))]));
    }
}

fn tower_attack(intents: &Intents, tower: &O, target: &O) {
    intents.set(&tower.get(atom!("_id")), "attack", obj(vec![("id", target.get(atom!("_id")))]));
}

/// `_.filter(targets, t => utils.dist(defender, t) <= r)`.
fn within(targets: &[O], defender: &O, r: f64) -> Vec<O> {
    targets.iter().filter(|t| range(defender, t) <= r).cloned().collect()
}

fn focus_target(intents: &Intents, target: &O, towers: &[O], defenders: &[O], targets: &[O]) {
    for tower in towers {
        tower_attack(intents, tower, target);
    }
    for defender in defenders {
        if is_melee(defender) {
            let melee_target = if range(defender, target) <= 1.0 { Some(target) } else { targets.iter().find(|t| range(defender, t) <= 1.0) };
            if let Some(t) = melee_target {
                melee_attack(intents, defender, t);
            }
        }
        if is_ranger(defender) {
            let mut ranged_target = Some(target.clone());
            if range(defender, target) > 3.0 {
                let in_range = within(targets, defender, 3.0);
                ranged_target = match lodash_extremum(&in_range, |t| range(defender, t), false) {
                    V::Obj(t) if !in_range.is_empty() => Some(t),
                    _ => None,
                };
            }
            if let Some(t) = ranged_target {
                ranged_attack(intents, defender, &t);
            }
        }
    }
}

fn spread_damage(intents: &Intents, towers: &[O], defenders: &[O], targets: &[O], scope: &mut RoomScope) {
    for tower in towers {
        tower_attack(intents, tower, pick_random(targets, scope));
    }
    for defender in defenders {
        if is_melee(defender) {
            let adjacent = within(targets, defender, 1.0);
            if !adjacent.is_empty() {
                melee_attack(intents, defender, pick_random(&adjacent, scope));
            }
        }
        if is_ranger(defender) {
            let in_range = within(targets, defender, 3.0);
            if in_range.len() >= MASS_ATTACK_TARGETS {
                intents.set(&defender.get(atom!("_id")), "rangedMassAttack", obj(vec![]));
            } else if !in_range.is_empty() {
                ranged_attack(intents, defender, pick_random(&in_range, scope));
            }
        }
    }
}

pub fn focus(cx: &Context, scope: &mut RoomScope) -> Result<bool, Crash> {
    let targets: Vec<O> = cx.hostiles.iter().filter(|o| is_dangerous(o)).cloned().collect();
    if targets.is_empty() {
        return Ok(false);
    }

    let mut active_towers = Vec::new();
    for t in &cx.towers {
        if ge(&prop(&t.get(atom!("store")), atom!("energy"))?, &V::Num(C::TOWER_ENERGY_COST as f64)) {
            active_towers.push(t.clone());
        }
    }
    let tiers = classify(&targets, &active_towers, &cx.defenders, scope)?;

    if let Some(killable) = tiers[..2].iter().find(|tier| !tier.is_empty()) {
        let target = pick_random(killable, scope).clone();
        focus_target(&cx.intents, &target, &active_towers, &cx.defenders, &targets);
    } else {
        spread_damage(&cx.intents, &active_towers, &cx.defenders, &targets, scope);
    }

    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::Val;
    use crate::live::{from_val, stringify, to_js_string};
    use std::collections::BTreeMap;
    use util::json::Json;

    fn objects(j: &Json, key: &str) -> Vec<O> {
        j.get(key).unwrap().as_array().unwrap().iter().map(|o| match from_val(&Val::from_json(o)) {
            V::Obj(o) => o,
            _ => panic!("not an object"),
        }).collect()
    }

    fn ids(list: &[O]) -> Vec<String> {
        list.iter().map(|o| to_js_string(&o.get(atom!("_id"))).to_string()).collect()
    }

    fn strings(j: &Json) -> Vec<String> {
        j.as_array().unwrap().iter().map(|s| s.as_str().unwrap().to_string()).collect()
    }

    /// One line of tools/oracle/targeting.js: the official isDangerous, classify and focus with the same random numbers.
    fn differs(line: &str) -> Option<String> {
        let case = Json::parse(line).unwrap();
        let seed = u64::from_str_radix(case.get("rng").unwrap().as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
        let number = |k: &str| case.get(k).unwrap().as_f64().unwrap();
        let (hostiles, defenders, towers) = (objects(&case, "hostiles"), objects(&case, "defenders"), objects(&case, "towers"));
        crate::processor::tests::with_scope(|scope| {
            scope.game_time = number("gameTime") as u64;
            let targets: Vec<O> = hostiles.iter().filter(|o| is_dangerous(o)).cloned().collect();
            if ids(&targets) != strings(case.get("dangerous").unwrap()) {
                return Some(format!("dangerous {:?}", ids(&targets)));
            }
            scope.rng = crate::policy::LazyRng::new(seed);
            let tiers = classify(&targets, &towers, &defenders, scope).unwrap();
            let want: Vec<Vec<String>> = case.get("tiers").unwrap().as_array().unwrap().iter().map(strings).collect();
            if tiers.iter().map(|t| ids(t)).collect::<Vec<_>>() != want {
                return Some(format!("tiers {:?} for {want:?}", tiers.iter().map(|t| ids(t)).collect::<Vec<_>>()));
            }
            if scope.rng.random() != number("after") {
                return Some("another number of draws in classify".into());
            }
            scope.rng = crate::policy::LazyRng::new(seed);
            let cx = Context {
                intents: Intents::new(),
                defenders,
                damaged_defenders: Vec::new(),
                hostiles,
                towers,
                ramparts: Vec::new(),
                damaged_roads: Vec::new(),
                core: O::new(),
                spots: BTreeMap::new(),
            };
            let answer = focus(&cx, scope).unwrap();
            if V::Bool(answer).to_string_js() != from_val(&Val::from_json(case.get("answer").unwrap())).to_string_js() {
                return Some(format!("answer {answer}"));
            }
            let (got, want) = (stringify(&cx.intents.list()), stringify(&from_val(&Val::from_json(case.get("intents").unwrap()))));
            if got != want {
                return Some(format!("intents {got:?} for {want:?}"));
            }
            (scope.rng.random() != number("next")).then(|| "another number of draws in focus".into())
        })
    }

    trait Text {
        fn to_string_js(&self) -> String;
    }
    impl Text for V {
        fn to_string_js(&self) -> String {
            to_js_string(self).to_string()
        }
    }

    fn check(lines: &str) -> usize {
        let mut n = 0;
        for line in lines.lines().filter(|l| !l.trim().is_empty()) {
            n += 1;
            if let Some(d) = differs(line) {
                panic!("scene {n}: {d}\n{}", &line[..line.len().min(3000)]);
            }
        }
        n
    }

    #[test]
    fn official_answers() {
        assert_eq!(check(include_str!("../../../../../tests/fixtures/oracle/targeting/cases.ndjson")), 400);
    }

    /// CHITIN_ORACLE=1: CHITIN_ORACLE_N new scenes from the official code.
    #[test]
    fn official_answers_fuzz() {
        if std::env::var("CHITIN_ORACLE").as_deref() != Ok("1") {
            return;
        }
        let var = |k: &str, or: &str| std::env::var(k).unwrap_or_else(|_| or.into());
        let out = std::process::Command::new(var("CHITIN_NODE", r"E:\screeps\node22\node-v22.22.3-win-x64\node.exe"))
            .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .args(["tools/oracle/targeting.js", &var("CHITIN_ORACLE_SEED", "2"), &var("CHITIN_ORACLE_N", "5000")])
            .stderr(std::process::Stdio::inherit())
            .output()
            .expect("spawn node");
        assert!(out.status.success(), "the official side failed");
        println!("{} scenes, the same answer in every one", check(&String::from_utf8(out.stdout).unwrap()));
    }
}
