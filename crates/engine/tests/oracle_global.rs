//! Replays the global-stage oracle fixtures (kind "global", made by `node tools/oracle/global.js gen …` from
//! the official processor/global.js) through `processor::global::run` via `engine::scenario`. A vanilla
//! global-stage throw is TICK-ERROR, which chitin never reproduces (COMPAT-CRASH-GLOBAL): such cases are
//! skipped. Enforcement rules and the CHITIN_ORACLE* environment: oracle_support/mod.rs.

mod oracle_support;

use engine::processor::global::{self, GlobalCtx};
use engine::scenario::{first_diff, GlobalScenario, GLOBAL_COLLECTIONS};
use engine::world::World;
use oracle_support::{cases, check_all, fuzz, verdict, Case, Verdict};
use util::json::Json;

fn replay(c: &Case) -> Verdict {
    if let Some(crash) = c.result.get("crash").and_then(Json::as_str) {
        return Verdict::Skip(format!("vanilla global stage threw ({crash}): COMPAT-CRASH-GLOBAL"));
    }
    if let Ok(Err(e)) = GlobalScenario::from_json(&c.scenario).map(|s| s.intent_owners().map(drop)) {
        return Verdict::Skip(e);
    }
    verdict(c, || GlobalScenario::from_json(&c.scenario)?.run())
}

#[test]
fn terminal_send_shares_unchanged_market_collections() {
    use engine::coll::{write, Write};
    use engine::doc::Obj;
    use engine::processor::global;
    use std::sync::Arc;

    let case = cases("global").into_iter().find(|c| c.name == "terminal send: energy with distance fee, description escaped").unwrap();
    let s = GlobalScenario::from_json(&case.scenario).unwrap();
    let mut w = s.world().unwrap();
    for collection in ["users.money", "users.resources", "market.stats"] {
        write(&mut w, collection, vec![Write::Insert(Obj::new())]).unwrap();
    }
    let before = w.market.clone();
    assert_eq!((before.money.len(), before.resources.len(), before.stats.len()), (1, 1, 1));
    assert_eq!(before.transactions_of("u1", false).count(), 0);
    let ctx = global::GlobalCtx { time: s.game_time, vnow: s.clock.at(s.game_time), hooks: &Default::default(), order_override: None };
    global::run(&mut w, &ctx);
    assert_eq!(w.market.transactions_of("u1", false).count(), 1);
    assert!(before.transactions.is_empty());
    assert!(Arc::ptr_eq(&before.money, &w.market.money));
    assert!(Arc::ptr_eq(&before.resources, &w.market.resources));
    assert!(Arc::ptr_eq(&before.stats, &w.market.stats));

    write(&mut w, "market.orders", vec![Write::Insert(Obj::new())]).unwrap();
    let sent = w.market.clone();
    assert_eq!(sent.orders.len(), 1);
    write(&mut w, "users.money", vec![Write::Insert(Obj::new())]).unwrap();
    assert_eq!((sent.money.len(), w.market.money.len()), (1, 2));
    assert!(Arc::ptr_eq(&sent.orders, &w.market.orders));
    assert!(Arc::ptr_eq(&sent.transactions, &w.market.transactions));
    let id = sent.transactions[0].id();
    write(&mut w, "transactions", vec![Write::Remove(id.as_str().into())]).unwrap();
    assert_eq!(w.market.transactions_of("u1", false).count(), 0);
    assert_eq!(sent.transactions_of("u1", false).count(), 1);
}

#[test]
fn global_scenarios_round_trip() {
    let cases = cases("global");
    assert!(!cases.is_empty(), "no global oracle fixtures found");
    for c in &cases {
        let s = GlobalScenario::from_json(&c.scenario).unwrap_or_else(|e| panic!("{} {}: {e}", c.file, c.name));
        assert_eq!(s.to_json(), c.scenario, "{} {}: scenario does not round-trip", c.file, c.name);
    }
}

/// The world built from a scenario maps back to exactly its collections when nothing runs: checks the
/// World assembly (rooms, seq order, power creeps, market) and the outcome conversion.
#[test]
fn global_adapter_round_trips_the_world() {
    for c in cases("global") {
        let s = GlobalScenario::from_json(&c.scenario).unwrap();
        let w = s.world().unwrap_or_else(|e| panic!("{}: {e}", c.name));
        let mut expected: Vec<(String, Json)> = GLOBAL_COLLECTIONS
            .iter()
            .map(|k| {
                let docs = s.coll(k).iter().map(|o| engine::doc::Val::Obj(o.clone()).to_json());
                // users.intents docs come back as {user, intents}.
                let docs: Vec<Json> = if *k == "users.intents" {
                    docs.map(|d| Json::Obj(vec![("user".into(), d.get("user").unwrap().clone()), ("intents".into(), d.get("intents").unwrap().clone())])).collect()
                } else {
                    docs.collect()
                };
                (k.to_string(), Json::Arr(docs))
            })
            .collect();
        expected.push(("activated".into(), Json::Arr(Vec::new())));
        expected.push(("crashed".into(), Json::Bool(false)));
        if let Some(d) = first_diff(&Json::Obj(expected), &s.outcome(&w, &[])) {
            panic!("{} :: {}: {d}", c.file, c.name);
        }
    }
}

fn run_stage(s: &GlobalScenario, run: impl FnOnce(&mut World, &GlobalCtx)) -> Json {
    let mut w = s.world().unwrap();
    let ctx = GlobalCtx { time: s.game_time, vnow: s.clock.at(s.game_time), hooks: &Default::default(), order_override: None };
    run(&mut w, &ctx);
    let activated = w.active.take();
    s.outcome(&w, &activated)
}

fn run_with_connection(s: &GlobalScenario, connected: &dyn Fn(&str, &str) -> bool) -> Json {
    run_stage(s, |w, ctx| global::run_with_terminal_connection(w, ctx, connected))
}

#[test]
fn global_object_ops_follow_bulk_order() {
    use engine::atom;
    use engine::bulk::DbOp;

    let cases = cases("global");
    // Both terminal fixtures list term1 first. A deal adds stock to term2 first
    for (name, expected) in [
        ("terminal send: energy with distance fee, description escaped", &[("set", "term1"), ("set", "term2")][..]),
        ("deal: buying from a sell order through terminals", &[("set", "term2"), ("set", "term1")][..]),
        ("createOrder: fee charged, order and money history inserted", &[][..]),
        ("global fuzz 31/5", &[("remove", "pc8"), ("set", "cree3"), ("set", "term2"), ("insert", "tombstone")][..]),
    ] {
        let case = cases.iter().find(|c| c.name == name).unwrap();
        let s = GlobalScenario::from_json(&case.scenario).unwrap();
        let mut observed = false;
        let outcome = run_stage(&s, |w, ctx| {
            global::run_with_object_ops(w, ctx, &|_, _| true, |ops| {
                observed = true;
                let writes: Vec<_> = ops
                    .iter()
                    .map(|op| match op {
                        DbOp::Set(id, _) => ("set", id.as_str()),
                        DbOp::Remove(id) => ("remove", id.as_str()),
                        DbOp::Insert(doc) => {
                            assert!(doc.get(atom!("_id")).is_none());
                            ("insert", doc.get(atom!("type")).unwrap().as_str().unwrap())
                        }
                        _ => panic!("Unexpected operation {op:?} for {name}"),
                    })
                    .collect();
                assert_eq!(writes, expected, "{name}");
            });
        });
        assert!(observed, "{name}");
        assert_eq!(first_diff(case.result.get("outcome").unwrap(), &outcome), None, "{name}");
    }
}

#[test]
fn terminal_connection_controls_sends_and_queued_deals() {
    let cases = cases("global");
    for (name, destination) in [
        ("terminal send: energy with distance fee, description escaped", "W5N1"),
        ("deal: buying from a sell order through terminals", "W3N3"),
    ] {
        let case = cases.iter().find(|c| c.name == name).unwrap();
        let s = GlobalScenario::from_json(&case.scenario).unwrap();
        let allowed = run_with_connection(&s, &|from, to| from == "W1N1" && to == destination);
        assert_eq!(first_diff(case.result.get("outcome").unwrap(), &allowed), None, "{name}");

        // A refused transfer consumes the intent and leaves the rest of these worlds unchanged
        let mut refused = s.outcome(&s.world().unwrap(), &[]);
        *refused.get_mut("users.intents").unwrap() = Json::Arr(vec![]);
        if let Some(Json::Arr(objects)) = refused.get_mut("rooms.objects") {
            if let Some(send) = objects[0].get_mut("send") {
                *send = Json::Null;
            }
        }
        assert_eq!(first_diff(&refused, &run_with_connection(&s, &|_, _| false)), None, "{name}");
    }
}

#[test]
fn intershard_deals_bypass_terminal_connection() {
    let input = r#"{"kind":"global","worldSeed":"0x1","clock":{"baseMs":0,"baseTick":0,"nominalTickMs":1000},"gameTime":5,
        "db":{"users":[{"_id":"u1","money":0,"resources":{"pixel":1}},{"_id":"u2","money":1000}],
              "market.orders":[{"_id":"o","user":"u1","type":"sell","resourceType":"pixel","amount":1,"remainingAmount":1,"price":1000,"active":true,"createdTimestamp":0}],
              "users.intents":[{"user":"u2","intents":{"deal":[{"orderId":"o","amount":1}]}}]}}"#;
    let s = GlobalScenario::from_json(&Json::parse(input).unwrap()).unwrap();
    let outcome = run_with_connection(&s, &|_, _| panic!("a direct deal has no terminals"));
    assert_eq!(outcome.get("users.resources").unwrap().as_array().unwrap().len(), 2);
    assert_eq!(outcome, s.run().unwrap());
}

#[test]
fn global_oracle() {
    check_all("global", replay);
}

/// CHITIN_ORACLE=1: random global stages from the live oracle.
#[test]
fn global_fuzz() {
    fuzz("global", "global.js", replay);
}
