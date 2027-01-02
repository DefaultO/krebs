//! Loki migration fixtures (`node tools/oracle/loki.js gen …`: the official storage db.js `loadDb` + `upgradeDb`
//! over random legacy DBs): `engine::loki::upgrade` must leave the same env, version and collections, and crash
//! where vanilla's startup would.

use engine::loki::{upgrade, Db};
use util::json::Json;

#[test]
fn loki_upgrade_oracle() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/loki");
    let mut n = 0;
    for f in std::fs::read_dir(&dir).unwrap() {
        let text = std::fs::read_to_string(f.unwrap().path()).unwrap();
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let case = Json::parse(line).unwrap();
            let name = case.get("name").and_then(Json::as_str).unwrap();
            let s = case.get("scenario").unwrap();
            let r = case.get("result").unwrap();
            let mut db = Db::parse(&s.get("db").unwrap().stringify()).unwrap();
            let got = upgrade(&mut db, s.get("nowMs").and_then(Json::as_f64).unwrap() as i64);
            let crashed = !matches!(r.get("crash"), None | Some(Json::Null));
            assert_eq!(got.is_err(), crashed, "{name}: crash {got:?} vs {:?}", r.get("crash"));
            n += 1;
            if crashed {
                continue;
            }
            assert_eq!(db.version, r.get("version").and_then(Json::as_f64), "{name}: version");
            let env = db.env.as_ref().map(|e| engine::doc::Val::Obj(e.clone()).to_json());
            assert_eq!(env.map(|e| e.stringify()), r.get("env").map(Json::stringify), "{name}: env");
            let Some(Json::Obj(colls)) = r.get("collections") else { panic!("{name}: no collections") };
            for (cname, docs) in colls {
                let ours: Vec<Json> = db.colls.iter().find(|(n, _)| n == cname).map_or(Vec::new(), |(_, d)| d.iter().map(|(_, o)| engine::doc::Val::Obj(o.clone()).to_json()).collect());
                assert_eq!(Json::Arr(ours).stringify(), docs.stringify(), "{name}: {cname}");
            }
        }
    }
    assert!(n > 0, "no fixtures in {}", dir.display());
}

use engine::doc::{Atom, Doc, Obj, Val};
use engine::hooks::EngineHooks;
use engine::loki::{export, import, ImportOpts};
use engine::mapgen::{generate_world, WorldSpec};
use engine::policy::Profile;
use engine::world::{CodeState, Inbox, MarketState, UserState};
use std::sync::Arc;
use util::jsstr::JsStr;

#[test]
fn flag_batches_follow_pending_writes() {
    use engine::coll::{write, Write};

    let db = r#"{"collections":[
        {"name":"users","data":[{"_id":"u1"},{"_id":"u2"},{"_id":"u3"}]},
        {"name":"rooms","data":[{"_id":"W1N1"},{"_id":"W2N1"}]},
        {"name":"rooms.terrain","data":[{"room":"W1N1","terrain":"PLAIN"},{"room":"W2N1","terrain":"PLAIN"}]}
    ]}"#.replace("PLAIN", &"0".repeat(2500));
    let (mut w, _) = import(&db, &opts()).unwrap();
    let a = obj(r#"{"_id":"a","room":"W1N1","user":"u1","data":"A~1~1~5~5"}"#);
    let b = obj(r#"{"_id":"b","room":"W1N1","user":"u2","data":"B~1~1~6~6"}"#);
    let c = obj(r#"{"_id":"c","room":"W1N1","user":"u3","data":"C~1~1~7~7"}"#);
    let moved = obj(r#"{"_id":"a","room":"W2N1","user":"u1","data":"A~1~1~5~5"}"#);
    let remove = |id: &str| Write::Remove(id.into());

    // removeWhere sends all matching ids in one batch
    write(&mut w, "rooms.flags", vec![Write::Insert(a.clone()), Write::Insert(b), Write::Insert(c.clone())]).unwrap();
    write(&mut w, "rooms.flags", vec![remove("a"), remove("b")]).unwrap();
    assert_eq!(w.rooms[0].flags.as_ref(), &[Arc::new(c)]);
    assert!(w.index.flag_rooms(0).next().is_none());
    assert!(w.index.flag_rooms(1).next().is_none());
    assert_eq!(w.index.flag_rooms(2).collect::<Vec<_>>(), [0]);

    write(&mut w, "rooms.flags", vec![remove("c"), remove("c")]).unwrap();
    assert!(w.rooms[0].flags.is_empty());
    assert!(w.index.flag_rooms(2).next().is_none());

    write(&mut w, "rooms.flags", vec![Write::Insert(a.clone()), Write::Replace("a".into(), moved.clone())]).unwrap();
    assert!(w.rooms[0].flags.is_empty());
    assert_eq!(w.rooms[1].flags.as_ref(), &[Arc::new(moved)]);
    assert_eq!(w.index.flag_rooms(0).collect::<Vec<_>>(), [1]);

    write(&mut w, "rooms.flags", vec![Write::Replace("a".into(), a), remove("a")]).unwrap();
    assert!(w.rooms.iter().all(|r| r.flags.is_empty()));
    assert!(w.index.flag_rooms(0).next().is_none());
}

fn obj(text: &str) -> Obj {
    match Val::from_json(&Json::parse(text).unwrap()) {
        Val::Obj(o) => o,
        _ => panic!("not an object: {text}"),
    }
}

#[test]
fn removed_user_stays_unindexed_after_fork() {
    use engine::coll::{write, Write};
    use engine::doc::Id;

    let db = r#"{"collections":[
        {"name":"users","data":[{"_id":"a","usernameLower":"alice"},{"_id":"b","usernameLower":"bob"}]},
        {"name":"rooms","data":[{"_id":"W1N1"}]},
        {"name":"rooms.terrain","data":[{"room":"W1N1","terrain":"PLAIN"}]},
        {"name":"rooms.objects","data":[{"_id":"s","type":"spawn","user":"a","room":"W1N1"}]},
        {"name":"rooms.flags","data":[{"_id":"f","user":"a","room":"W1N1"}]}
    ]}"#;
    let (mut w, _) = import(&db.replace("PLAIN", &"0".repeat(2500)), &opts()).unwrap();
    let (a, b, s) = (Id::new("a").unwrap(), Id::new("b").unwrap(), Id::new("s").unwrap());
    let (alice, bob) = (w.user_ids[&a], w.user_ids[&b]);
    assert_eq!(w.index.objects[&s].owner, Some(alice));
    assert_eq!(w.index.flag_rooms(alice).next(), Some(0));

    write(&mut w, "users", vec![Write::Remove("a".into())]).unwrap();
    let fork = w.fork();
    for world in [&fork, &w] {
        assert!(!world.user_ids.contains_key(&a));
        assert!(!world.usernames.contains_key("alice"));
        assert_eq!(world.user_ids[&b], bob);
        assert_eq!(world.usernames["bob"], bob);
        assert_eq!(world.index.objects[&s].owner, None);
        assert_eq!(world.index.flag_rooms(alice).next(), None);
    }
}

fn opts() -> ImportOpts {
    ImportOpts { seed: 999, profile: Profile::Mmo, now_ms: 1, nominal_tick_ms: 1000 }
}

#[test]
fn storage_reserves_copied_user_ids() {
    use engine::coll::{write, Write::Insert};

    let db = r#"{"collections":[{"name":"users","data":[{"_id":"old","username":"Original"}]}]}"#;
    for profile in [Profile::Private, Profile::Mmo] {
        let (base, _) = import(db, &ImportOpts { profile, ..opts() }).unwrap();
        // The sibling generates the same ids as the destination, without any explicit inserts
        let mut sibling = base.fork();
        let fresh = || Insert(obj(r#"{"username":"Fresh"}"#));
        let docs = write(&mut sibling, "users", vec![Insert(obj(r#"{"username":"Copied"}"#)), fresh()]).unwrap();
        let copied = || Insert(docs[0].clone());
        let next = sibling.ids.next();

        for (case, calls, order) in [
            ("separate", vec![vec![copied()], vec![fresh()]], [0, 1, 2]),
            ("explicit first", vec![vec![copied(), fresh()]], [0, 1, 2]),
            ("generated first", vec![vec![fresh(), copied()]], [0, 2, 1]),
        ] {
            let mut w = base.fork();
            for batch in calls {
                write(&mut w, "users", batch).unwrap();
            }
            assert_eq!(w.users.len(), 3, "{profile:?} {case}");
            assert_eq!(w.user_ids.len(), 3, "{profile:?} {case}");
            for (i, j) in order.into_iter().enumerate() {
                let expected = &sibling.users[j];
                assert_eq!(w.users[i].doc, expected.doc, "{profile:?} {case}");
                assert_eq!(w.user_ids.get(&expected.id), Some(&(i as u32)), "{profile:?} {case}");
            }
            assert_eq!(w.ids.next(), next, "{profile:?} {case}");
        }
    }
}

const CONSOLE_USERS: &str = r#"{"collections":[
    {"name":"users","data":[{"_id":"2"},{"_id":"10"}]},
    {"name":"users.console","data":[
        {"_id":"old","user":"2","expression":"1"},
        {"_id":"new","user":"2","expression":"2"},
        {"_id":"last","user":"2","expression":"3"},
        {"_id":"other","user":"10","expression":"4"}
    ]}
]}"#;

fn command_ids(user: &UserState) -> Vec<&str> {
    user.console_queue.iter().map(|d| d.get(Atom::intern("_id")).unwrap().as_str().unwrap()).collect()
}

#[test]
fn console_replacement_follows_recipient_across_checkpoints() {
    use engine::coll::{write, Write};
    let (mut w, _) = import(CONSOLE_USERS, &opts()).unwrap();
    let moved = obj(r#"{"_id":"new","user":"10","expression":"5","hidden":true}"#);
    write(&mut w, "users.console", vec![Write::Replace("new".into(), moved.clone())]).unwrap();
    let check = |w: &engine::world::World| {
        assert_eq!(command_ids(&w.users[0]), ["last", "old"]);
        assert_eq!(command_ids(&w.users[1]), ["new", "other"]);
        assert_eq!(*w.users[1].console_queue[0], moved);
    };
    check(&w);
    check(&import(&export(&w.view(), Profile::Mmo), &opts()).unwrap().0);

    let dir = std::env::temp_dir().join(format!("krebs-console-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    engine::persist::save(&dir, &w.view(), Profile::Mmo).unwrap();
    let (loaded, _) = engine::persist::load(&dir, &opts()).unwrap().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    check(&loaded);

    let back = obj(r#"{"_id":"new","user":"2","expression":"6"}"#);
    write(&mut w, "users.console", vec![Write::Replace("new".into(), back), Write::Remove("new".into())]).unwrap();
    assert_eq!(command_ids(&w.users[0]), ["last", "old"]);
    assert_eq!(command_ids(&w.users[1]), ["other"]);
}

#[test]
fn invalid_console_batch_preserves_queues_and_ids() {
    use engine::coll::{write, Write};
    let (mut w, _) = import(CONSOLE_USERS, &opts()).unwrap();
    write(&mut w, "users", vec![Write::Remove("10".into())]).unwrap();
    // The removed user's retained command is not part of the live collection
    let stale = obj(r#"{"_id":"other","user":"2","expression":"5"}"#);
    write(&mut w, "users.console", vec![Write::Replace("other".into(), stale)]).unwrap();
    assert_eq!(command_ids(&w.users[0]), ["last", "new", "old"]);
    let before = w.users.clone();
    let counter = w.ids.counter();
    for bad in [
        Write::Replace("new".into(), obj(r#"{"_id":"new","user":"10","expression":"5"}"#)),
        Write::Replace("new".into(), obj(r#"{"_id":"new","user":"unknown","expression":"5"}"#)),
        Write::Replace("new".into(), obj(r#"{"_id":"new","expression":"5"}"#)),
        Write::Replace("new".into(), obj(r#"{"_id":"other","user":"2","expression":"5"}"#)),
    ] {
        let batch = vec![Write::Remove("old".into()), Write::Insert(obj(r#"{"user":"2","expression":"6"}"#)), bad];
        assert!(write(&mut w, "users.console", batch).is_err());
        assert_eq!(w.ids.counter(), counter);
        assert_eq!(w.users[0].console_queue, before[0].console_queue);
        assert_eq!(w.users[1].console_queue, before[1].console_queue);
    }
}

#[test]
fn storage_reserves_only_inserted_ids_and_preserves_gaps() {
    use engine::coll::{write, Write};

    let (base, _) = import(r#"{"collections":[{"name":"users","data":[]}]}"#, &opts()).unwrap();
    let mut ids = base.ids.clone();
    let (first, second, third) = (ids.next(), ids.next(), ids.next());
    let copied = |id| Write::Insert(obj(&format!(r#"{{"_id":"{id}"}}"#)));
    let new = || Write::Insert(Obj::new());
    let mut w = base.fork();
    for coll in ["rooms.objects", "rooms", "rooms.intents"] {
        assert!(write(&mut w, coll, vec![new(), copied(first)]).is_err());
    }
    for coll in ["users.code", "users.power_creeps", "rooms.flags"] {
        write(&mut w, coll, vec![copied(first)]).unwrap();
    }
    write(&mut w, "users", vec![Write::Remove(first.as_str().into())]).unwrap();
    let rows = write(&mut w, "market.orders", vec![new(), copied(second), new()]).unwrap();
    assert_eq!((rows.len(), w.market.orders.len()), (3, 3));
    for ((row, stored), id) in rows.iter().zip(w.market.orders.iter()).zip([first, second, third]) {
        assert_eq!(row.get(Atom::intern("_id")).and_then(Val::as_str), Some(id.as_str()));
        assert_eq!(stored.id(), id);
    }
    assert_eq!(w.ids.next(), ids.next());
}

#[test]
fn room_access_starts_at_the_imported_tick() {
    use engine::world::RoomStatus;

    let db = r#"{"collections":[
        {"name":"env","data":[{"$loki":1,"databaseVersion":9,"data":{"gameTime":47}}]},
        {"name":"rooms","data":[
            {"_id":"W0N0","status":"normal","openTime":99999,"novice":99999},
            {"_id":"W1N0","status":"normal","openTime":100000},
            {"_id":"W2N0","status":"normal","openTime":100001}
        ]},
        {"name":"rooms.terrain","data":[
            {"room":"W0N0","terrain":"PLAIN"},{"room":"W1N0","terrain":"PLAIN"},{"room":"W2N0","terrain":"PLAIN"}
        ]}
    ]}"#.replace("PLAIN", &"0".repeat(2500));
    let (mut w, _) = import(&db, &ImportOpts { now_ms: 100000, ..opts() }).unwrap();
    // The driver uses < for access and > for the closed-room list
    assert!(w.access.is_accessible(0));
    assert!(!w.access.is_accessible(1));
    assert!(!w.access.is_accessible(2));
    assert_eq!(w.access.status.len(), 1);
    assert_eq!(w.access.status[&2], (RoomStatus::Closed, Some(100001)));

    // The checkpoint's clock is now anchored one tick before the saved time
    w.time += 1;
    let (resumed, _) = import(&export(&w.view(), Profile::Mmo), &opts()).unwrap();
    assert_eq!(resumed.clock.at(resumed.time), 101000);
    assert!((0..3).all(|r| resumed.access.is_accessible(r)));
    assert!(resumed.access.status.is_empty());
}

const COMMANDS: &str = r#"{"collections":[
    {"name":"env","data":[{"$loki":1,"databaseVersion":9,"data":{}}]},
    {"name":"users","data":[{"_id":"2"}]},
    {"name":"users.console","adaptiveBinaryIndices":true,
     "binaryIndices":{"user":{"name":"user","dirty":false,"values":[1,0]}},
     "data":[{"_id":"old","user":"2","hidden":true,"expression":"Memory.winner='old'"},
             {"_id":"new","user":"2","hidden":true,"expression":"Memory.winner='new'"}]}
]}"#;

#[test]
fn console_order_survives_export_with_an_adaptive_index() {
    let order = |text: &str| {
        let (w, _) = import(text, &opts()).unwrap();
        w.users[0].console_queue.iter().map(|d| d.get(Atom::intern("_id")).unwrap().as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    assert_eq!(order(COMMANDS), ["new", "old"]);
    let text = export(&import(COMMANDS, &opts()).unwrap().0.view(), Profile::Mmo);
    let db = Json::parse(&text).unwrap();
    let console = db.get("collections").unwrap().as_array().unwrap().iter()
        .find(|c| c.get("name").and_then(Json::as_str) == Some("users.console")).unwrap();
    assert_eq!(console.get("data").unwrap().as_array().unwrap()[0].get("_id").unwrap().as_str(), Some("old"));
    assert_eq!(console.get("adaptiveBinaryIndices").and_then(Json::as_bool), Some(true));
    let user = console.get("binaryIndices").unwrap().get("user").unwrap();
    assert_eq!(user.get("dirty").and_then(Json::as_bool), Some(false));
    assert_eq!(user.get("values").unwrap().stringify(), "[1,0]");
    assert_eq!(order(&text), ["new", "old"]);
    // Legacy native and JSON checkpoints store commands in reverse execution order
    let legacy = text.replace(r#""dirty":false,"values":[1,0]"#, r#""dirty":true,"values":[]"#)
        .replace(r#""adaptiveBinaryIndices":true"#, r#""adaptiveBinaryIndices":false"#);
    assert_ne!(text, legacy);
    assert_eq!(order(&legacy), ["new", "old"]);
}

#[test]
fn replay_uses_the_saved_adaptive_console_order() {
    use engine::coll::{write, Write};
    use engine::loki::import_for_replay;
    let ids = |w: &engine::world::World| {
        w.users[0].console_queue.iter().map(|d| d.get(Atom::intern("_id")).unwrap().as_str().unwrap().to_string()).collect::<Vec<_>>()
    };
    // Another user's fetch rebuilds the index in insertion order, even if that user has no commands
    let rebuilt = COMMANDS.replace("[1,0]", "[0,1]");
    assert_eq!(ids(&import(&rebuilt, &opts()).unwrap().0), ["new", "old"]);
    let mut w = import_for_replay(&rebuilt, &opts()).unwrap();
    assert_eq!(ids(&w), ["old", "new"]);
    let last = obj(r#"{"_id":"last","user":"2","hidden":true,"expression":"Memory.winner='last'"}"#);
    write(&mut w, "users.console", vec![Write::Insert(last)]).unwrap();
    assert_eq!(ids(&w), ["last", "old", "new"]);
    let saved = export(&w.view(), Profile::Mmo);
    assert_eq!(ids(&import_for_replay(&saved, &opts()).unwrap()), ["last", "old", "new"]);

    let mixed = COMMANDS.replace("[1,0]", "[2,0,1]")
        .replace(r#"{"_id":"old""#, r#"{"_id":"first","user":"2","expression":"1"},{"_id":"old""#);
    assert_eq!(ids(&import_for_replay(&mixed, &opts()).unwrap()), ["new", "first", "old"]);
    for order in ["[1,0]", "[0,0]", "[0,2]", "[0]", "[0,0.5]"] {
        let db = COMMANDS.replace("[1,0]", order);
        assert_eq!(ids(&import_for_replay(&db, &opts()).unwrap()), ["new", "old"]);
    }
}

const POWER_CREEPS: &str = r#"{"databaseVersion":1.5,"collections":[
    {"name":"env","data":[{"$loki":1,"databaseVersion":9,"data":{}}]},
    {"name":"rooms","data":[]},{"name":"rooms.objects","data":[]},{"name":"market.orders","data":[]},
    {"name":"users","data":[{"_id":"10"},{"_id":"2"}]},
    {"name":"users.power_creeps","adaptiveBinaryIndices":true,
     "binaryIndices":{"user":{"name":"user","dirty":false,"values":[2,0,4,3,1]}},
     "data":[
        {"_id":"a","user":"2","name":"Alpha","$loki":2},
        {"_id":"b","user":"10","name":"Bravo","$loki":4},
        {"_id":"c","user":"2","name":"Charlie","$loki":5},
        {"_id":"d","user":"10","name":"Delta","$loki":6},
        {"_id":"e","user":"2","name":"Echo","$loki":9}
     ]}
]}"#;

fn power_creep_ids(w: &engine::world::World) -> Vec<String> {
    w.users.iter().flat_map(|u| u.power_creeps.iter()).map(|d| d.id().as_str().to_string()).collect()
}

#[test]
fn power_creep_query_and_collection_order() {
    let (w, _) = import(POWER_CREEPS, &opts()).unwrap();
    let expected = ["d", "b", "c", "a", "e"];
    assert_eq!(power_creep_ids(&w), expected);
    assert_eq!(power_creep_ids(&engine::loki::import_for_replay(POWER_CREEPS, &opts()).unwrap()), expected);

    let text = export(&w.view(), Profile::Mmo);
    let db = Json::parse(&text).unwrap();
    let pcs = db.get("collections").unwrap().as_array().unwrap().iter()
        .find(|c| c.get("name").and_then(Json::as_str) == Some("users.power_creeps")).unwrap();
    let ids: Vec<_> = pcs.get("data").unwrap().as_array().unwrap().iter().map(|d| d.get("_id").unwrap().as_str().unwrap()).collect();
    assert_eq!(ids, ["a", "b", "c", "d", "e"]);
    assert_eq!(pcs.get("adaptiveBinaryIndices").and_then(Json::as_bool), Some(true));
    let user = pcs.get("binaryIndices").unwrap().get("user").unwrap();
    assert_eq!(user.get("dirty").and_then(Json::as_bool), Some(false));
    assert_eq!(user.get("values").unwrap().stringify(), "[2,0,4,3,1]");
    let (loaded, _) = import(&text, &opts()).unwrap();
    assert_eq!(power_creep_ids(&loaded), expected);
    assert_eq!(export(&loaded.view(), Profile::Mmo), text);
}

#[test]
fn power_creep_checkpoint_keeps_query_order() {
    let (mut w, _) = import(&POWER_CREEPS.replace("binaryIndices", "noIndex"), &opts()).unwrap();
    // A backend update moves a document to the front without changing its creation sequence
    let user = Arc::get_mut(&mut w.users[1]).unwrap();
    Arc::make_mut(&mut user.power_creeps).swap(0, 1);
    let dir = std::env::temp_dir().join(format!("krebs-pcs-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    engine::persist::save(&dir, &w.view(), Profile::Mmo).unwrap();
    let (loaded, _) = engine::persist::load(&dir, &opts()).unwrap().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(power_creep_ids(&loaded), ["b", "d", "c", "a", "e"]);
    assert_eq!(export(&loaded.view(), Profile::Mmo), export(&w.view(), Profile::Mmo));
}

#[test]
fn power_creep_index_rebuilds_and_validation() {
    let order = |text: &str| power_creep_ids(&import(text, &opts()).unwrap().0);
    let creation = ["b", "d", "a", "c", "e"];
    let indexed = ["d", "b", "c", "a", "e"];
    let lazy = POWER_CREEPS.replace("Indices\":true", "Indices\":false");
    assert_eq!(order(&lazy), indexed);
    assert_eq!(order(&lazy.replace("dirty\":false", "dirty\":true")), creation);
    assert_eq!(order(&POWER_CREEPS.replace("dirty\":false", "dirty\":true")), indexed);
    assert_eq!(order(&POWER_CREEPS.replace("binaryIndices", "noIndex")), creation);
    assert_eq!(order(&POWER_CREEPS.replace("1.5", "1.4")), creation);
    assert_eq!(order(&POWER_CREEPS.replace("dirty\":false", "dirty\":null")), creation);
    assert_eq!(order(&POWER_CREEPS.replace(r#"{"_id":"a""#, r#"null,{"_id":"a""#)), creation);
    for bad in ["[2,0,4,3]", "[2,0,4,3,3]", "[2,0,4,3,5]", "[2,-1,4,3,1]", "[2,0.5,4,3,1]", "[3,1,2,0,4]"] {
        assert_eq!(order(&POWER_CREEPS.replace("[2,0,4,3,1]", bad)), creation, "{bad}");
    }

    // The v5 converter updates every power creep in data order
    let old = POWER_CREEPS.replace("Version\":9", "Version\":4");
    assert_eq!(order(&old), ["d", "b", "e", "c", "a"]);
    assert_eq!(order(&old.replace("1.5", "1.4")), ["d", "b", "e", "c", "a"]);
    assert_eq!(order(&old.replace("[2,0,4,3,1]", "[]")), creation);
    assert_eq!(order(&old.replace("binaryIndices", "noIndex")), creation);
    assert_eq!(order(&old.replace("Indices\":true", "Indices\":false")), creation);
}

/// A generated world with a user carrying every per-user piece, flags, event logs, market docs and an active set:
/// export → import → export gives the same text (a checkpoint resumes exactly).
#[test]
fn export_import_round_trip() {
    let spec = WorldSpec { sectors_x: -1..0, sectors_y: -1..0, seed: 5, wide_coords: false, open: true, portals: None };
    let mut w = generate_world(&spec, &util::pool::Pool::new(4), &EngineHooks::default());
    w.time = 4321;
    let seq = w.next_seq;
    w.next_seq += 3;
    let mut segments = std::collections::BTreeMap::new();
    segments.insert(3u8, JsStr::from_str("seg \"three\" ü"));
    w.users.push(Arc::new(UserState {
        id: engine::doc::Id::new("u1").unwrap(),
        seq,
        doc: Arc::new(obj(r#"{"_id":"u1","username":"Alice","usernameLower":"alice","cpu":100,"gcl":5,"rooms":["W5N5"]}"#)),
        auth: Arc::new(obj(r#"{"password":"ab12","salt":"cd34"}"#)),
        code: Arc::new(CodeState { branches: vec![Arc::new(obj(r#"{"_id":"c1","user":"u1","branch":"default","modules":{"main":"x"},"activeWorld":true,"activeSim":true}"#))], active_world: Some(0), active_sim: Some(0), version: 1 }),
        memory: JsStr::from_str(r#"{"a":"ü\n€"}"#),
        memory_version: 1,
        segments: Arc::new(segments),
        public_segments: "3".into(),
        inter_shard: None,
        console_queue: vec![Arc::new(obj(r#"{"_id":"k2","user":"u1","expression":"2"}"#)), Arc::new(obj(r#"{"_id":"k1","user":"u1","expression":"1"}"#))].into(),
        power_creeps: vec![Doc::new(seq + 1, obj(r#"{"_id":"p1","user":"u1","name":"op","className":"operator","level":0}"#))].into(),
        inbox: Arc::new(Inbox { notifications: vec![Arc::new(obj(r#"{"_id":"n1","user":"u1","message":"hi","date":5,"type":"msg","count":1}"#))], messages: vec![] }),
    }));
    w.reindex();
    w.market = Arc::new(MarketState::new(
        vec![Doc::new(seq + 2, obj(r#"{"_id":"o1","type":"sell","resourceType":"H","price":1000,"roomName":"W5N5"}"#))].into(),
        vec![Arc::new(obj(r#"{"_id":"s1","resourceType":"H","date":"2026-10-01"}"#))].into(),
        vec![].into(),
        vec![Arc::new(obj(r#"{"_id":"mo1","user":"u1","change":1}"#))].into(),
        vec![].into(),
    ));
    w.active.insert(3);
    w.active.insert(1);
    let a = export(&w.view(), Profile::Private);
    let (w2, report) = import(&a, &opts()).unwrap();
    assert_eq!((report.orphan_objects, report.pending_intents), (0, 0));
    assert_eq!((w2.time, w2.seed, w2.next_seq, w2.users.len()), (4321, 5, w.next_seq, 1));
    assert_eq!(w2.users[0].auth.get(Atom::intern("salt")).and_then(Val::as_str), Some("cd34"));
    assert!(w2.users[0].doc.get(Atom::intern("password")).is_none());
    let b = export(&w2.view(), Profile::Private);
    assert_eq!(a, b);

    // the native store resumes the same world
    let dir = std::env::temp_dir().join(format!("chitin-store-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    engine::persist::save(&dir, &w.view(), Profile::Private).unwrap();
    let (w3, _) = engine::persist::load(&dir, &opts()).unwrap().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!((w3.next_seq, w3.ids.counter()), (w.next_seq, w.ids.counter()));
    assert_eq!(export(&w3.view(), Profile::Private), a);

    if std::env::var("CHITIN_ORACLE").is_ok() {
        // the official storage loads it (Loki + upgradeDb) and can query and update it
        let path = std::env::temp_dir().join(format!("chitin-export-{}.json", std::process::id()));
        std::fs::write(&path, &a).unwrap();
        let node = std::env::var("CHITIN_NODE").unwrap_or_else(|_| "E:/screeps/node22/node-v22.22.3-win-x64/node.exe".into());
        let out = std::process::Command::new(node)
            .current_dir(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
            .args(["tools/oracle/loki.js", "check", path.to_str().unwrap()])
            .output()
            .unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let r = Json::parse(String::from_utf8_lossy(&out.stdout).trim()).unwrap();
        assert_eq!(r.get("gameTime").and_then(Json::as_f64), Some(4321.0));
        assert_eq!(r.get("users").and_then(Json::as_f64), Some(1.0));
    }
}

#[test]
fn live_imported_ids_stay_reserved_after_resume() {
    use engine::{coll, ids::IdGen, persist};

    let dir = std::env::temp_dir().join(format!("krebs-reserved-ids-{}", std::process::id()));
    for profile in [Profile::Private, Profile::Mmo] {
        let opts = ImportOpts { profile, ..opts() };
        let mut ids = IdGen::new(opts.seed, profile);
        let (first, second, third, fourth) = (ids.next(), ids.next(), ids.next(), ids.next());
        // Reserve the next id, then a later one to check that a free id is still used
        for (reserved, expected) in [(second, third), (third, second)] {
            let db = r#"{"collections":[{"name":"users","data":[{"_id":"reserved"}]}]}"#.replace("reserved", reserved.as_str());
            let (mut live, _) = import(&db, &opts).unwrap();
            assert_eq!(live.ids.next(), first);
            let view = live.view();
            let (json, _) = import(&export(&view, profile), &opts).unwrap();
            std::fs::create_dir(&dir).unwrap();
            persist::save(&dir, &view, profile).unwrap();
            let (binary, _) = persist::load(&dir, &opts).unwrap().unwrap();
            std::fs::remove_dir_all(&dir).unwrap();

            for (source, mut world) in [("live", live), ("json", json), ("binary", binary)] {
                coll::write(&mut world, "users", vec![coll::Write::Insert(Obj::new()), coll::Write::Insert(Obj::new())]).unwrap();
                assert_eq!(world.users.len(), 3, "{profile:?} {source}");
                assert_eq!(world.users[0].id, reserved);
                assert_eq!(world.users[1].id, expected, "{profile:?} {source}");
                assert_eq!(world.users[2].id, fourth, "{profile:?} {source}");
                assert_eq!(world.ids.counter(), 4);
            }
        }
    }
}

/// The launcher's shipped db.json (version 7) imports through the migrations: 121 rooms, 339 objects, legacy
/// stores converted, the four rooms marked `active` in the active set. Skipped without reference/.
#[test]
fn import_shipped_db() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../reference/launcher/init_dist/db.json");
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let (w, _) = import(&text, &opts()).unwrap();
    assert_eq!((w.rooms.len(), w.rooms.iter().map(|r| r.objects.len()).sum::<usize>(), w.users.len(), w.time), (121, 339, 7, 1));
    let spawn = w.rooms.iter().flat_map(|r| r.objects.iter()).find(|d| d.obj.get(Atom::intern("type")).and_then(Val::as_str) == Some("spawn")).unwrap();
    assert!(spawn.json().contains(r#""store":{"energy":300},"storeCapacityResource":{"energy":300}"#), "{}", spawn.json());
    let mut active: Vec<&str> = w.active.list().iter().map(|&r| &*w.meta.rooms[r as usize].name).collect();
    active.sort_unstable();
    assert_eq!(active, ["W1N1", "W1N9", "W9N1", "W9N9"]);
}

#[test]
fn replay_settles_pending_deals_once() {
    use engine::hooks::ProcessorHooks;
    use engine::processor::global;

    let data = r#"{"collections":[
        {"name":"users","data":[
            {"_id":"buyer","money":12000,"resources":{}},
            {"_id":"seller","money":0,"resources":{"cpuUnlock":3}}
        ]},
        {"name":"market.orders","data":[
            {"_id":"bid","user":"buyer","active":true,"type":"buy","resourceType":"cpuUnlock",
             "amount":3,"remainingAmount":3,"totalAmount":3,"price":2000,"createdTimestamp":1}
        ]},
        {"name":"users.intents","data":[{"user":"seller","intents":{"deal":[{"orderId":"bid","amount":1}]}}]}
    ]}"#;

    let (normal, report) = import(data, &opts()).unwrap();
    assert_eq!(report.pending_intents, 1);
    assert!(normal.global_intents.is_empty());

    let mut w = engine::loki::import_for_replay(data, &opts()).unwrap();
    assert_eq!(w.global_intents.len(), 1);
    assert!(w.global_intents[0].from_api);
    let hooks = ProcessorHooks::default();
    for _ in 0..2 {
        let ctx = global::GlobalCtx { time: w.time, vnow: w.clock.at(w.time), hooks: &hooks, order_override: None };
        global::run(&mut w, &ctx);
        assert!(w.global_intents.is_empty());
        assert_eq!(w.market.orders[0].obj.get(Atom::intern("remainingAmount")), Some(&Val::Num(2.0)));
        assert_eq!(w.market.money.len(), 2);
        assert_eq!(w.users[0].doc.get(Atom::intern("money")), Some(&Val::Num(10000.0)));
        assert_eq!(w.users[1].doc.get(Atom::intern("money")), Some(&Val::Num(2000.0)));
        for (user, stock) in w.users.iter().zip([1.0, 2.0]) {
            let resources = user.doc.get(Atom::intern("resources")).and_then(Val::as_obj).unwrap();
            assert_eq!(resources.get(Atom::intern("cpuUnlock")), Some(&Val::Num(stock)));
        }
        w.time += 1;
    }
}

#[test]
fn replay_checks_stored_fields_without_rescaling_prices() {
    let load = |intents: &str| engine::loki::import_for_replay(&format!(r#"{{"collections":[
        {{"name":"users","data":[{{"_id":"buyer","money":12000,"resources":{{}}}}]}},
        {{"name":"users.intents","data":[{{"user":"buyer","intents":{intents}}}]}}
    ]}}"#), &opts());
    for intents in [
        r#"{"createOrder":[{"type":"buy","resourceType":"cpuUnlock","price":1000,"totalAmount":1,"extra":[null]}]}"#,
        r#"{"createOrder":[{"type":"buy","resourceType":"cpuUnlock","price":1000,"totalAmount":1,"user":"other"}]}"#,
        r#"{"extendOrder":[{"orderId":"bid","addAmount":[1,null]}]}"#,
        r#"{"deal":[{"orderId":"bid","amount":1.5}]}"#,
        r#"{"deletePowerCreep":[{"id":"pc","cancel":{}}]}"#,
        r#"{"move":[{"direction":1}]}"#,
    ] {
        assert!(load(intents).is_err(), "{intents}");
    }
    let mut w = load(r#"{"createOrder":[{"type":"buy","resourceType":"cpuUnlock","price":1000,"totalAmount":1}],
        "deletePowerCreep":[{"id":"pc","cancel":false}]}"#).unwrap();
    let hooks = engine::hooks::ProcessorHooks::default();
    let ctx = engine::processor::global::GlobalCtx { time: w.time, vnow: w.clock.at(w.time), hooks: &hooks, order_override: None };
    engine::processor::global::run(&mut w, &ctx);
    assert_eq!(w.market.orders[0].obj.get(Atom::intern("price")), Some(&Val::Num(1000.0)));
    assert_eq!(w.users[0].doc.get(Atom::intern("money")), Some(&Val::Num(11950.0)));
}

#[test]
fn replay_rejects_unsupported_or_incomplete_input() {
    for collection in [
        r#"{"name":"rooms.intents","data":[{"room":"W2N3","users":{}}]}"#,
        r#"{"name":"users.intents","data":[{"user":"unknown","intents":{}}]}"#,
        r#"{"name":"users.intents","data":[{"user":"buyer","intents":null}]}"#,
        r#"{"name":"users.intents","data":[{"user":"buyer","intents":{"deal":[null]}}]}"#,
        r#"{"name":"users.intents","data":[null]}"#,
        r#"{"name":"users.intents","data":{}}"#,
        r#"{"name":"users.intents","data":[]},{"name":"users.intents","data":[]}"#,
        r#"{"name":"rooms.objects","data":[{"_id":"stray","room":"W2N3"}]}"#,
    ] {
        let data = format!(r#"{{"collections":[{{"name":"users","data":[{{"_id":"buyer"}}]}},{collection}]}}"#);
        assert!(import(&data, &opts()).is_ok(), "{collection}");
        assert!(engine::loki::import_for_replay(&data, &opts()).is_err(), "{collection}");
    }
}
