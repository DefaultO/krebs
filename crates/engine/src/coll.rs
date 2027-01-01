//! The storage collections and env over the world, for the CLI's `storage` (CLI-STORAGE) and JS mods: reads are
//! the docs `loki::collection` gives (what Loki would hold), writes are whole documents computed by the caller
//! (db.js `updateDocument` runs in JS, as in vanilla's storage process) and applied here in P0.
//! `rooms.terrain`, `rooms.intents`, `users.intents` and `leaderboard.*` are read-only; rooms are created and
//! removed through `map.*` only. A removed user keeps its UserIdx slot (`loki::is_removed_user`).

use crate::bulk::DbOp;
use crate::doc::{Atom, Id, Obj, Val};
use crate::loki::is_removed_user;
use crate::processor::global::{apply, exact_room, Ops};
use crate::world::{CodeState, EnvState, Inbox, RoomSnapshot, UserIdx, UserState, World};
use std::sync::Arc;
use util::jsstr::JsStr;

/// One write of a collection.
pub enum Write {
    /// The document with this `_id` becomes `doc` (`_id` kept).
    Replace(Box<str>, Obj),
    /// `_id` is generated unless the doc has one.
    Insert(Obj),
    Remove(Box<str>),
}

fn key(k: &str) -> Atom {
    Atom::intern(k)
}

fn str_of<'a>(o: &'a Obj, k: &str) -> Option<&'a str> {
    o.get(key(k)).and_then(Val::as_str)
}

fn id_of(o: &Obj) -> Option<Id> {
    str_of(o, "_id").filter(|s| !s.is_empty()).and_then(Id::new)
}

/// genId for an insert: the doc's own string `_id` if it has a non-empty one, else a fresh one (db.js genId: when
/// `!obj._id`). ponytail: a truthy non-string `_id` (an upsert copying `{_id: {$in: …}}`) is replaced too; vanilla
/// would store the object.
fn ensure_id(w: &mut World, o: &mut Obj) -> Id {
    match id_of(o) {
        Some(id) => id,
        None => {
            let id = w.ids.next();
            o.set(key("_id"), Val::Str(id.as_str().into()));
            id
        }
    }
}

pub(crate) fn user_of(w: &World, o: &Obj) -> Option<UserIdx> {
    str_of(o, "user").and_then(Id::new).and_then(|id| w.user_ids.get(&id).copied()).filter(|&u| !is_removed_user(&w.users[u as usize]))
}

fn clone_user(u: &UserState) -> UserState {
    crate::processor::clone_user(u)
}

/// Applies `writes` to collection `coll`; returns the inserted docs (with `_id`), as Loki's insert does.
pub fn write(w: &mut World, coll: &str, writes: Vec<Write>) -> Result<Vec<Obj>, String> {
    let mut ops = Vec::with_capacity(writes.len());
    for wr in writes {
        ops.push(match wr {
            Write::Replace(id, doc) => {
                // Validate executable commands before reserving ids or applying any part of the batch
                if coll == "users.console" {
                    if str_of(&doc, "_id") != Some(id.as_ref()) {
                        return Err("users.console: cannot change _id".into());
                    }
                    if user_of(w, &doc).is_none() {
                        return Err("users.console: no live recipient".into());
                    }
                }
                DbOp::Replace(Id::new(&id).ok_or("bad _id")?, doc)
            }
            Write::Remove(id) => DbOp::Remove(Id::new(&id).ok_or("bad _id")?),
            Write::Insert(doc) => DbOp::Insert(doc),
        });
    }
    let mut g = Ops::default();
    let target = match coll {
        "rooms.objects" => {
            if let Some(DbOp::Insert(d)) = ops.iter().find(|op| matches!(op, DbOp::Insert(d) if str_of(d, "room").and_then(|n| exact_room(w, n)).is_none())) {
                return Err(format!("rooms.objects: no room {:?}", str_of(d, "room").unwrap_or("undefined")));
            }
            Some(&mut g.objects)
        }
        "rooms" => {
            if ops.iter().any(|op| !matches!(op, DbOp::Replace(..))) {
                return Err("rooms are created and removed with map.generateRoom / map.removeRoom".into());
            }
            // a status or openTime may have changed: TICK-ACCESSIBLE recomputes at its next run
            env_mut(w).status_dirty = true;
            Some(&mut g.rooms)
        }
        "market.orders" => Some(&mut g.market_orders),
        "market.stats" => Some(&mut g.market_stats),
        "transactions" => Some(&mut g.transactions),
        "users.money" => Some(&mut g.users_money),
        "users.resources" => Some(&mut g.users_resources),
        "users.power_creeps" => Some(&mut g.users_power_creeps),
        "users" | "users.code" | "users.console" | "users.notifications" | "users.messages" | "rooms.flags" => None,
        _ => return Err(format!("collection {coll} is read-only in Krebs")),
    };

    // A copied document can carry the very next id of a world with the same seed.
    // Reserve accepted ids before generating any, even when the copied row comes last
    for op in &ops {
        let DbOp::Insert(doc) = op else { continue };
        let Some(id) = id_of(doc) else { continue };
        match coll {
            "users" if w.user_ids.contains_key(&id) => continue,
            "users.code" | "users.console" | "users.notifications" | "users.messages" if user_of(w, doc).is_none() => continue,
            "users.power_creeps" if str_of(doc, "user").and_then(Id::new).and_then(|id| w.user_ids.get(&id)).is_none() => continue,
            "rooms.flags" if str_of(doc, "room").and_then(|n| exact_room(w, n)).is_none() => continue,
            _ => w.ids.mark_imported(id),
        }
    }
    let mut inserted = Vec::new();
    for op in &mut ops {
        if let DbOp::Insert(doc) = op {
            ensure_id(w, doc);
            inserted.push(doc.clone());
        }
    }
    if let Some(dest) = target {
        *dest = ops;
        apply(w, g);
    } else {
        match coll {
            "users" => users(w, ops),
            "rooms.flags" => flags(w, ops),
            _ => per_user(w, coll, ops),
        }
    }
    Ok(inserted)
}

/// `password`/`salt` live in `UserState::auth` (never sent to clients); the rest is the doc.
fn split_auth(mut doc: Obj) -> (Obj, Obj) {
    let mut auth = Obj::new();
    for k in ["password", "salt"] {
        if let Some(v) = doc.remove(key(k)) {
            auth.set(key(k), v);
        }
    }
    (doc, auth)
}

fn users(w: &mut World, ops: Vec<DbOp>) {
    for op in ops {
        match op {
            DbOp::Replace(id, doc) => {
                let Some(&u) = w.user_ids.get(&id) else { continue };
                let (doc, auth) = split_auth(doc);
                let next = UserState { doc: Arc::new(doc), auth: Arc::new(auth), ..clone_user(&w.users[u as usize]) };
                w.users[u as usize] = Arc::new(next);
            }
            DbOp::Insert(doc) => {
                let id = id_of(&doc).expect("ensure_id ran");
                if w.user_ids.contains_key(&id) {
                    continue; // Loki: a duplicate unique `_id` aborts the insert
                }
                let (doc, auth) = split_auth(doc);
                let seq = w.next_seq;
                w.next_seq += 1;
                w.users.push(Arc::new(UserState {
                    id,
                    seq,
                    doc: Arc::new(doc),
                    auth: Arc::new(auth),
                    code: Arc::new(CodeState { branches: Vec::new(), active_world: None, active_sim: None, version: 1 }),
                    memory: JsStr::from_str(""),
                    memory_version: 0,
                    segments: Arc::default(),
                    public_segments: "".into(),
                    inter_shard: None,
                    console_queue: Arc::from(Vec::new()),
                    power_creeps: Arc::from(Vec::new()),
                    inbox: Arc::new(Inbox::default()),
                }));
            }
            DbOp::Remove(id) => {
                let Some(&u) = w.user_ids.get(&id) else { continue };
                let mut tomb = Obj::new();
                tomb.set(key("_id"), Val::Str(id.as_str().into()));
                tomb.set(key("$removed"), Val::Bool(true));
                let next = UserState {
                    doc: Arc::new(tomb),
                    auth: Arc::new(Obj::new()),
                    code: Arc::new(CodeState { branches: Vec::new(), active_world: None, active_sim: None, version: w.users[u as usize].code.version + 1 }),
                    memory: JsStr::from_str(""),
                    memory_version: w.users[u as usize].memory_version + 1,
                    ..clone_user(&w.users[u as usize])
                };
                w.users[u as usize] = Arc::new(next);
            }
            _ => {}
        }
    }
    w.reindex();
}

/// users.code / users.console / users.notifications / users.messages: per-user lists, found by `_id` (replace,
/// remove) or by the doc's `user` (insert).
fn per_user(w: &mut World, coll: &str, ops: Vec<DbOp>) {
    let list = |s: &UserState| -> Vec<Arc<Obj>> {
        match coll {
            "users.code" => s.code.branches.clone(),
            "users.console" => s.console_queue.to_vec(),
            "users.notifications" => s.inbox.notifications.clone(),
            _ => s.inbox.messages.clone(),
        }
    };
    let set = |s: &mut UserState, docs: Vec<Arc<Obj>>| match coll {
        "users.code" => {
            let active = |k: &str| docs.iter().position(|b| matches!(b.get(key(k)), Some(Val::Bool(true))));
            // any change of a user's branches recreates its VM (the code version is a counter)
            s.code = Arc::new(CodeState { active_world: active("activeWorld"), active_sim: active("activeSim"), branches: docs, version: s.code.version + 1 });
        }
        "users.console" => s.console_queue = docs.into(),
        "users.notifications" => s.inbox = Arc::new(Inbox { notifications: docs, messages: s.inbox.messages.clone() }),
        _ => s.inbox = Arc::new(Inbox { notifications: s.inbox.notifications.clone(), messages: docs }),
    };
    let find = |w: &World, id: &Id| -> Option<(usize, usize)> {
        w.users.iter().enumerate().filter(|(_, s)| coll != "users.console" || !is_removed_user(s)).find_map(|(u, s)| {
            list(s).iter().position(|d| id_of(d).as_ref() == Some(id)).map(|i| (u, i))
        })
    };
    for op in ops {
        let (u, docs) = match op {
            DbOp::Replace(id, doc) => {
                let Some((u, i)) = find(w, &id) else { continue };
                let mut docs = list(&w.users[u]);
                let dest = if coll == "users.console" { user_of(w, &doc).expect("validated console recipient") as usize } else { u };
                if dest == u {
                    docs[i] = Arc::new(doc);
                } else {
                    // The runner consumes the recipient's queue directly, without checking doc.user
                    docs.remove(i);
                    let mut from = clone_user(&w.users[u]);
                    set(&mut from, docs);
                    w.users[u] = Arc::new(from);
                    docs = list(&w.users[dest]);
                    docs.insert(0, Arc::new(doc));
                }
                (dest, docs)
            }
            DbOp::Remove(id) => {
                let Some((u, i)) = find(w, &id) else { continue };
                let mut docs = list(&w.users[u]);
                docs.remove(i);
                (u, docs)
            }
            DbOp::Insert(doc) => {
                let Some(u) = user_of(w, &doc) else { continue };
                let mut docs = list(&w.users[u as usize]);
                if coll == "users.console" {
                    docs.insert(0, Arc::new(doc)); // ORDER-CONSOLE-COMMANDS: newest first
                } else {
                    docs.push(Arc::new(doc));
                }
                (u as usize, docs)
            }
            _ => continue,
        };
        let mut s = clone_user(&w.users[u]);
        set(&mut s, docs);
        w.users[u] = Arc::new(s);
    }
}

/// rooms.flags: per-room lists, the room from the doc's `room` (a replace may move a doc).
fn flags(w: &mut World, ops: Vec<DbOp>) {
    let mut drafts: std::collections::BTreeMap<usize, Vec<Arc<Obj>>> = std::collections::BTreeMap::new();
    for op in ops {
        // Earlier writes in this batch can move a flag or shift its position within a room
        let find = |id: &Id| {
            w.rooms.iter().enumerate().find_map(|(r, s)| {
                let flags = drafts.get(&r).map_or(s.flags.as_ref(), Vec::as_slice);
                flags.iter().position(|d| id_of(d).as_ref() == Some(id)).map(|i| (r, i))
            })
        };
        let draft = |drafts: &mut std::collections::BTreeMap<usize, Vec<Arc<Obj>>>, w: &World, r: usize| -> Vec<Arc<Obj>> {
            drafts.remove(&r).unwrap_or_else(|| w.rooms[r].flags.to_vec())
        };
        match op {
            DbOp::Replace(id, doc) => {
                let Some((r, i)) = find(&id) else { continue };
                let mut docs = draft(&mut drafts, w, r);
                let dest = str_of(&doc, "room").and_then(|n| exact_room(w, n)).map(|d| d as usize).unwrap_or(r);
                if dest == r {
                    docs[i] = Arc::new(doc);
                    drafts.insert(r, docs);
                } else {
                    docs.remove(i);
                    drafts.insert(r, docs);
                    let mut other = draft(&mut drafts, w, dest);
                    other.push(Arc::new(doc));
                    drafts.insert(dest, other);
                }
            }
            DbOp::Remove(id) => {
                let Some((r, i)) = find(&id) else { continue };
                let mut docs = draft(&mut drafts, w, r);
                docs.remove(i);
                drafts.insert(r, docs);
            }
            DbOp::Insert(doc) => {
                let Some(r) = str_of(&doc, "room").and_then(|n| exact_room(w, n)).map(|r| r as usize) else { continue };
                let mut docs = draft(&mut drafts, w, r);
                docs.push(Arc::new(doc));
                drafts.insert(r, docs);
            }
            _ => {}
        }
    }
    let user_ids = w.user_ids.clone();
    for (r, docs) in drafts {
        let prev = &w.rooms[r];
        let next = RoomSnapshot::from_docs(prev.info.clone(), prev.objects.to_vec(), docs.into(), prev.event_log.clone(), prev.map_view.clone(), prev.processed_at, &user_ids);
        w.set_room(r as u32, Arc::new(next));
    }
}

/// Loki removeWhere rebuilds the whole user index, even when no power creep matches
pub fn rebuild_power_creep_index(w: &mut World) {
    for user in &mut w.users {
        if !user.power_creeps.is_sorted_by_key(|d| d.seq) {
            let mut next = clone_user(user);
            Arc::make_mut(&mut next.power_creeps).sort_by_key(|d| d.seq);
            *user = Arc::new(next);
        }
    }
}

// ---- env (ENV-*) ----

/// What `env.set(key, value)` does to the world. Keys the world models are applied (and persisted with it);
/// the derived ones (`gameTime`, `accessibleRooms`, `roomStatusData`, `terrainData`, `mapView:*`,
/// `roomEventLog:`) are refused; any other key is the caller's (kept in memory by the CLI host).
pub fn env_set(w: &mut World, name: &str, value: &Val) -> Result<bool, String> {
    let user = |w: &World, prefix: &str| name.strip_prefix(prefix).and_then(Id::new).and_then(|id| w.user_ids.get(&id).copied());
    let text = |v: &Val| crate::live::to_js_string(&crate::live::from_val(v)).to_string();
    if name == "mainLoopPaused" {
        // `+value`: the main loop reads it as a number
        let paused = crate::live::to_number(&crate::live::from_val(value));
        env_mut(w).paused = paused != 0.0 && !paused.is_nan();
    } else if name == "tickRate" {
        let ms = crate::live::to_number(&crate::live::from_val(value));
        env_mut(w).tick_rate_ms = if ms.is_finite() && ms > 0.0 { ms as u32 } else { 0 };
    } else if let Some(u) = user(w, "memory:") {
        let mut s = clone_user(&w.users[u as usize]);
        s.memory = JsStr::from_str(&text(value));
        s.memory_version += 1;
        w.users[u as usize] = Arc::new(s);
    } else if let Some(u) = user(w, "publicMemorySegments:") {
        let mut s = clone_user(&w.users[u as usize]);
        s.public_segments = text(value).into();
        w.users[u as usize] = Arc::new(s);
    } else if let Some(u) = user(w, "memorySegments:") {
        let mut s = clone_user(&w.users[u as usize]);
        let mut segs = std::collections::BTreeMap::new();
        if let Val::Obj(h) = value {
            for (k, v) in h.iter() {
                if let Ok(n) = k.as_str().parse::<u8>() {
                    segs.insert(n, JsStr::from_str(&text(v)));
                }
            }
        }
        s.segments = Arc::new(segs);
        w.users[u as usize] = Arc::new(s);
    } else if name == "activeRooms" {
        if let Val::Arr(names) = value {
            for n in names {
                if let Some(r) = n.as_str().and_then(|n| exact_room(w, n)) {
                    w.active.insert(r);
                }
            }
        }
    } else if matches!(name, "gameTime" | "accessibleRooms" | "roomStatusData" | "terrainData" | "roomEventLog:") || name.starts_with("mapView:") {
        return Err(format!("env key {name} is derived from the world in Krebs"));
    } else {
        return Ok(false);
    }
    Ok(true)
}

fn env_mut(w: &mut World) -> &mut EnvState {
    if Arc::get_mut(&mut w.env).is_none() {
        let e = &*w.env;
        w.env = Arc::new(EnvState { paused: e.paused, tick_rate_ms: e.tick_rate_ms, last_accessible_update: e.last_accessible_update, status_dirty: e.status_dirty });
    }
    Arc::get_mut(&mut w.env).unwrap()
}

/// `env.del(key)` on a modelled key: Memory and segments become empty, `mainLoopPaused` unpaused; false for a
/// key the world does not model.
pub fn env_del(w: &mut World, name: &str) -> Result<bool, String> {
    let empty = if name.starts_with("memorySegments:") { Val::Obj(Obj::new()) } else { Val::Str("".into()) };
    match name {
        "mainLoopPaused" => env_set(w, name, &Val::Str("0".into())),
        "tickRate" | "activeRooms" => Ok(false),
        _ => env_set(w, name, &empty),
    }
}

/// The users a vanilla world starts with (storage/db.original.json after `upgradeDb`): Invader `'2'` (its v7
/// badge), Source Keeper `'3'` and the system user `Screeps` (USER-SPECIAL-IDS), whom respawns hand ruins to.
pub fn add_default_users(w: &mut World) {
    let doc = |text: &str| match Val::from_trusted_json(&util::json::Json::parse(text).expect("user JSON")) {
        Val::Obj(o) => o,
        _ => unreachable!(),
    };
    let mut invader = doc(r#"{"_id":"2","username":"Invader","usernameLower":"invader","gcl":0,"cpu":0,"active":1,"cpuAvailable":10000}"#);
    invader.set(key("badge"), crate::loki::invader_badge());
    let keeper = doc(r#"{"_id":"3","username":"Source Keeper","usernameLower":"source keeper","gcl":0,"cpu":0,"active":1,"cpuAvailable":10000}"#);
    let system = doc(r##"{"username":"Screeps","usernameLower":"screeps","gcl":0,"cpu":0,"active":false,"cpuAvailable":0,"badge":{"type":12,"color1":"#999999","color2":"#999999","color3":"#999999","flip":false,"param":26}}"##);
    let _ = write(w, "users", vec![Write::Insert(invader), Write::Insert(keeper), Write::Insert(system)]);
}
