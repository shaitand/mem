// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

// SQLite (rusqlite, bundled) spike. Subcommands mirror spike_turso.
// Modes: full (WAL, synchronous=FULL) | normal (WAL, synchronous=NORMAL)
mod util;
use rusqlite::types::Value;
use rusqlite::{params, Connection, ErrorCode};
use std::io::Write;
use std::time::{Duration, Instant};
use util::*;

type R<T> = rusqlite::Result<T>;

fn open(path: &str, mode: &str) -> R<Connection> {
    #[allow(unused_mut)] let mut conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_millis(5000))?;
    // Reviewer's addition: optional fixed-interval busy handler (poll every 1 ms, give up after 5 s)
    // instead of SQLite's built-in back-off (which sleeps up to 100 ms between tries).
    if std::env::var("SQLITE_BUSY_POLL").is_ok() {
        fn poll(n: i32) -> bool {
            std::thread::sleep(Duration::from_millis(1));
            n < 5000
        }
        conn.busy_handler(Some(poll))?;
    }
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", if mode == "normal" { "NORMAL" } else { "FULL" })?;
    Ok(conn)
}

fn q_all(conn: &Connection, sql: &str) -> R<Vec<Vec<Value>>> {
    let mut st = conn.prepare(sql)?;
    let n = st.column_count();
    let mut rows = st.query([])?;
    let mut out = vec![];
    while let Some(r) = rows.next()? {
        let mut v = vec![];
        for i in 0..n {
            v.push(r.get::<_, Value>(i)?);
        }
        out.push(v);
    }
    Ok(out)
}
fn q_i64(conn: &Connection, sql: &str) -> R<i64> {
    conn.query_row(sql, [], |r| r.get(0))
}

fn init(path: &str, mode: &str) -> R<()> {
    let conn = open(path, mode)?;
    for s in SCHEMA {
        conn.execute(s, [])?;
    }
    conn.execute("BEGIN", [])?;
    for e in 0..N_ELEMENTS {
        conn.execute(
            "INSERT INTO elements(id, kind, title, body, state, strength, created) VALUES (?1,?2,?3,?4,0,0.0,?5)",
            params![e, "fact", format!("element {e}"), make_text(e as u64), now_ms() as i64],
        )?;
        for k in 0..NODES_PER {
            conn.execute("INSERT INTO weights(element, node, weight, avg, n) VALUES (?1,?2,0.0,0.0,0)", params![e, node_of(e, k)])?;
        }
    }
    conn.execute("COMMIT", [])?;
    println!("init ok mode={mode} journal_mode={:?} synchronous={:?}", q_all(&conn, "PRAGMA journal_mode")?, q_all(&conn, "PRAGMA synchronous")?);
    Ok(())
}

fn retryable(e: &rusqlite::Error) -> bool {
    matches!(e.sqlite_error_code(), Some(ErrorCode::DatabaseBusy) | Some(ErrorCode::DatabaseLocked))
}

fn try_tx(conn: &Connection, picks: &[(i64, i64); 3], worker: i64, seq: i64) -> R<()> {
    conn.execute("BEGIN IMMEDIATE", [])?;
    for (e, n) in picks {
        let (w, a, c): (f64, f64, i64) = conn
            .prepare_cached("SELECT weight, avg, n FROM weights WHERE element=?1 AND node=?2")?
            .query_row(params![e, n], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        let nw = w + 0.01;
        let na = (a * c as f64 + nw) / (c + 1) as f64;
        conn.prepare_cached("UPDATE weights SET weight=?1, avg=?2, n=n+1 WHERE element=?3 AND node=?4")?.execute(params![nw, na, e, n])?;
    }
    conn.prepare_cached("INSERT INTO occasions(worker, seq, ts, note) VALUES (?1,?2,?3,?4)")?.execute(params![worker, seq, now_ms() as i64, "w"])?;
    conn.execute("COMMIT", [])?;
    Ok(())
}

fn pick3(rng: &mut Rng) -> [(i64, i64); 3] {
    let mut p = [(0i64, 0i64); 3];
    for slot in p.iter_mut() {
        let e = rng.below(N_ELEMENTS as u64) as i64;
        let k = rng.below(NODES_PER as u64) as i64;
        *slot = (e, node_of(e, k));
    }
    p
}

fn write_tx(conn: &Connection, rng: &mut Rng, worker: i64, seq: i64, out: &mut WorkerOut) -> bool {
    let picks = pick3(rng);
    let t0 = Instant::now();
    let mut attempt = 0u64;
    loop {
        attempt += 1;
        match try_tx(conn, &picks, worker, seq) {
            Ok(()) => {
                out.lat_us.push(t0.elapsed().as_micros() as u64);
                out.committed.push(seq);
                return true;
            }
            Err(e) => {
                if !conn.is_autocommit() {
                    let _ = conn.execute("ROLLBACK", []);
                }
                out.note_err(format!("{e}"));
                if retryable(&e) && attempt < 1000 {
                    out.retries += 1;
                    out.busy += 1;
                    std::thread::sleep(Duration::from_micros(100 * attempt.min(20)));
                    continue;
                }
                out.errors += 1;
                out.lat_us.push(t0.elapsed().as_micros() as u64);
                return false;
            }
        }
    }
}

fn read_node(conn: &Connection, node: i64) -> R<i64> {
    let mut st = conn.prepare_cached("SELECT element, weight FROM weights WHERE node=?1")?;
    let mut rows = st.query(params![node])?;
    let mut n = 0;
    while rows.next()?.is_some() {
        n += 1;
    }
    Ok(n)
}

fn run_worker(conn: &Connection, worker: i64, ntx: i64, out: &mut WorkerOut) {
    let mut rng = Rng::new(worker as u64 * 7919 + 13);
    for seq in 0..ntx {
        let t = Instant::now();
        match read_node(conn, rng.below(N_NODES as u64) as i64) {
            Ok(_) => out.read_us.push(t.elapsed().as_micros() as u64),
            Err(e) => {
                out.errors += 1;
                out.note_err(format!("read: {e}"));
            }
        }
        write_tx(conn, &mut rng, worker, seq, out);
    }
}

fn worker(path: &str, mode: &str, worker_id: i64, ntx: i64, outfile: &str, start_at: u64) -> i32 {
    let conn = match open(path, mode) {
        Ok(x) => x,
        Err(e) => {
            let mut out = WorkerOut::new();
            out.errors = 1;
            out.note_err(format!("OPENFAIL {e}"));
            out.write(outfile, worker_id, 0);
            return 3;
        }
    };
    wait_until(start_at);
    let mut out = WorkerOut::new();
    let t = Instant::now();
    run_worker(&conn, worker_id, ntx, &mut out);
    out.write(outfile, worker_id, t.elapsed().as_millis() as u64);
    0
}

fn verify(path: &str, mode: &str, files: &[String]) -> R<i32> {
    let expected = read_committed(files);
    let conn = open(path, mode)?;
    let rows = q_all(&conn, "SELECT worker, seq, COUNT(*) FROM occasions GROUP BY worker, seq")?;
    let mut present = std::collections::HashSet::new();
    let mut dups = 0;
    for r in &rows {
        if let (Value::Integer(w), Value::Integer(s), Value::Integer(c)) = (&r[0], &r[1], &r[2]) {
            present.insert((*w, *s));
            if *c != 1 {
                dups += 1;
            }
        }
    }
    let missing = expected.difference(&present).count();
    let extra = present.difference(&expected).count();
    let total = q_i64(&conn, "SELECT COUNT(*) FROM occasions WHERE note <> 'hook'")?;
    let sum_n = q_i64(&conn, "SELECT SUM(n) FROM weights")?;
    let ic = q_all(&conn, "PRAGMA integrity_check");
    let ok = missing == 0 && extra == 0 && dups == 0 && sum_n == 3 * total;
    println!(
        "VERIFY expected={} present={} missing={} extra={} dups={} non-hook occasions={} sum_n={} (want {}) integrity_check={:?} => {}",
        expected.len(), present.len(), missing, extra, dups, total, sum_n, 3 * total, ic, if ok { "OK" } else { "FAIL" }
    );
    Ok(if ok { 0 } else { 1 })
}

fn hook(path: &str, mode: &str, id: i64) -> i32 {
    let t0 = Instant::now();
    let conn = match open(path, mode) {
        Ok(x) => x,
        Err(e) => {
            println!("HOOK id={id} OPENFAIL {e}");
            return 3;
        }
    };
    let t_open = t0.elapsed().as_micros();
    let r = read_node(&conn, id % N_NODES);
    let t_read = t0.elapsed().as_micros();
    let mut retries = 0;
    let mut res;
    loop {
        res = conn.execute("INSERT INTO occasions(worker, seq, ts, note) VALUES (?1,0,?2,'hook')", params![10_000 + id, now_ms() as i64]);
        match &res {
            Err(e) if retryable(e) && retries < 1000 => {
                retries += 1;
                std::thread::sleep(Duration::from_micros(200));
            }
            _ => break,
        }
    }
    let t_write = t0.elapsed().as_micros();
    println!(
        "HOOK id={id} open_us={t_open} read_us={} write_us={} retries={retries} read={} write={}",
        t_read - t_open,
        t_write - t_read,
        match r { Ok(n) => format!("ok({n})"), Err(e) => format!("ERR {e}") },
        match res { Ok(_) => "ok".to_string(), Err(e) => format!("ERR {e}") }
    );
    0
}

fn longwriter(path: &str, mode: &str, stopfile: &str, outfile: &str) -> i32 {
    let conn = match open(path, mode) {
        Ok(x) => x,
        Err(e) => {
            println!("LONGWRITER OPENFAIL {e}");
            return 3;
        }
    };
    let mut out = WorkerOut::new();
    let mut rng = Rng::new(424242);
    let t = Instant::now();
    let mut seq = 0;
    println!("LONGWRITER ready");
    std::io::stdout().flush().unwrap();
    let pause: u64 = std::env::var("LW_PAUSE_US").ok().and_then(|s| s.parse().ok()).unwrap_or(0);
    while !std::path::Path::new(stopfile).exists() {
        if pause > 0 {
            std::thread::sleep(Duration::from_micros(pause));
        }
        write_tx(&conn, &mut rng, 9999, seq, &mut out);
        seq += 1;
    }
    out.write(outfile, 9999, t.elapsed().as_millis() as u64);
    0
}

fn threads(path: &str, mode: &str, nthreads: i64, ntx: i64, outprefix: &str) -> i32 {
    let t = Instant::now();
    let mut hs = vec![];
    for w in 0..nthreads {
        let path = path.to_string();
        let mode = mode.to_string();
        let outfile = format!("{outprefix}{w}.txt");
        hs.push(std::thread::spawn(move || {
            let mut out = WorkerOut::new();
            let t = Instant::now();
            match open(&path, &mode) {
                Ok(conn) => run_worker(&conn, w, ntx, &mut out),
                Err(e) => {
                    out.errors += 1;
                    out.note_err(format!("CONNECTFAIL {e}"));
                }
            }
            out.write(&outfile, w, t.elapsed().as_millis() as u64);
        }));
    }
    for h in hs {
        h.join().unwrap();
    }
    println!("THREADS total_ms={}", t.elapsed().as_millis());
    0
}

fn crashwriter(path: &str, mode: &str, run: i64) -> i32 {
    let conn = match open(path, mode) {
        Ok(x) => x,
        Err(e) => {
            println!("OPENFAIL {e}");
            return 3;
        }
    };
    let mut rng = Rng::new(run as u64 + 99);
    let so = std::io::stdout();
    println!("READY");
    so.lock().flush().unwrap();
    let mut seq = 0i64;
    loop {
        seq += 1;
        let picks = pick3(&mut rng);
        let r: R<()> = (|| {
            conn.execute("BEGIN IMMEDIATE", [])?;
            for (i, (e, n)) in picks.iter().enumerate() {
                conn.execute("INSERT INTO occasions(worker, seq, ts, note) VALUES (?1,?2,?3,?4)", params![run, seq, now_ms() as i64, format!("p{i}")])?;
                conn.execute("UPDATE weights SET weight=weight+0.01, n=n+1 WHERE element=?1 AND node=?2", params![e, n])?;
            }
            conn.execute("COMMIT", [])?;
            Ok(())
        })();
        match r {
            Ok(()) => {
                let mut l = so.lock();
                writeln!(l, "ACK {seq}").unwrap();
                l.flush().unwrap();
            }
            Err(e) => {
                if !conn.is_autocommit() {
                    let _ = conn.execute("ROLLBACK", []);
                }
                let mut l = so.lock();
                writeln!(l, "ERR {e}").unwrap();
                l.flush().unwrap();
                seq -= 1;
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }
}

fn crashverify(path: &str, mode: &str, ackfile: &str) -> R<i32> {
    let conn = open(path, mode)?;
    let acks: Vec<(i64, i64)> = std::fs::read_to_string(ackfile)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
        })
        .collect();
    let rows = q_all(&conn, "SELECT worker, COUNT(DISTINCT seq), MIN(seq), MAX(seq), COUNT(*) FROM occasions GROUP BY worker")?;
    let mut per: std::collections::HashMap<i64, (i64, i64, i64, i64)> = Default::default();
    for r in &rows {
        if let (Value::Integer(w), Value::Integer(d), Value::Integer(mn), Value::Integer(mx), Value::Integer(c)) = (&r[0], &r[1], &r[2], &r[3], &r[4]) {
            per.insert(*w, (*d, *mn, *mx, *c));
        }
    }
    let mut lost = 0;
    let mut torn = 0;
    let mut beyond = 0;
    let mut unacked_present = 0;
    let mut total_tx = 0;
    for (run, acked) in &acks {
        let (d, mn, mx, c) = per.get(run).copied().unwrap_or((0, 0, 0, 0));
        total_tx += d;
        if mx < *acked {
            lost += acked - mx;
        }
        if d > 0 && (mn != 1 || d != mx || c != 3 * d) {
            torn += 1;
        }
        if mx > *acked + 1 {
            beyond += 1;
        }
        if mx == *acked + 1 {
            unacked_present += 1;
        }
    }
    let partial = q_i64(&conn, "SELECT COUNT(*) FROM (SELECT worker, seq FROM occasions GROUP BY worker, seq HAVING COUNT(*) <> 3)")?;
    let sum_n = q_i64(&conn, "SELECT SUM(n) FROM weights")?;
    let ic = q_all(&conn, "PRAGMA integrity_check");
    let ic_ok = matches!(&ic, Ok(v) if v.len() == 1 && matches!(&v[0][0], Value::Text(t) if t == "ok"));
    let ok = lost == 0 && torn == 0 && beyond == 0 && partial == 0 && sum_n == 3 * total_tx && ic_ok;
    println!(
        "CRASHVERIFY runs={} tx_in_db={} lost_acked={} torn_runs={} partial_tx={} beyond={} committed_but_unacked={} sum_n={} (want {}) integrity={:?} => {}",
        acks.len(), total_tx, lost, torn, partial, beyond, unacked_present, sum_n, 3 * total_tx,
        ic.map(|v| v.into_iter().flatten().collect::<Vec<_>>()),
        if ok { "OK" } else { "FAIL" }
    );
    Ok(if ok { 0 } else { 1 })
}

fn basics(path: &str, mode: &str) -> R<()> {
    macro_rules! step {
        ($name:expr, $e:expr) => {
            match $e {
                Ok(v) => println!("  {:<34} ok   {:?}", $name, v),
                Err(e) => println!("  {:<34} ERR  {}", $name, e),
            }
        };
    }
    {
        let conn = open(path, mode)?;
        step!("sqlite_version()", q_all(&conn, "SELECT sqlite_version()"));
        step!("PRAGMA journal_mode", q_all(&conn, "PRAGMA journal_mode"));
        step!("PRAGMA synchronous", q_all(&conn, "PRAGMA synchronous"));
        for s in SCHEMA {
            step!(&s[..34.min(s.len())], conn.execute(s, []));
        }
        step!("insert element", conn.execute("INSERT INTO elements(id, kind, title, body, created, meaning) VALUES (1,'fact','t','hello world',1,?1)", params![vec_to_blob(&make_vec(1))]));
        step!("insert weight x2", conn.execute("INSERT INTO weights VALUES (1,7,0.5,0.5,1),(1,9,0.25,0.25,1)", []));
        step!("insert chunk", conn.execute("INSERT INTO chunks(doc, seq, text) VALUES ('d',0,'chunk text')", []));
        step!("insert occasion", conn.execute("INSERT INTO occasions(worker, seq, ts, note) VALUES (0,0,1,'x')", []));
        step!("update", conn.execute("UPDATE weights SET weight=weight+1, n=n+1 WHERE element=1 AND node=7", []));
        step!("upsert (ON CONFLICT DO UPDATE)", conn.execute("INSERT INTO weights VALUES (1,7,9.0,9.0,1) ON CONFLICT(element,node) DO UPDATE SET n=n+1", []));
        step!("query join via node index", q_all(&conn, "SELECT e.id, e.title, w.weight, w.n FROM weights w JOIN elements e ON e.id=w.element WHERE w.node=7"));
        step!("EXPLAIN QUERY PLAN node lookup", q_all(&conn, "EXPLAIN QUERY PLAN SELECT element FROM weights WHERE node=7"));
        step!("BEGIN", conn.execute("BEGIN", []));
        step!("insert in tx", conn.execute("INSERT INTO occasions(worker, seq, ts, note) VALUES (0,1,1,'committed')", []));
        step!("COMMIT", conn.execute("COMMIT", []));
        step!("BEGIN", conn.execute("BEGIN", []));
        step!("insert in tx", conn.execute("INSERT INTO occasions(worker, seq, ts, note) VALUES (0,2,1,'rolledback')", []));
        step!("ROLLBACK", conn.execute("ROLLBACK", []));
        step!("count occasions (want 2)", q_all(&conn, "SELECT COUNT(*) FROM occasions"));
        step!("SAVEPOINT", conn.execute("SAVEPOINT s1", []));
        step!("RELEASE", conn.execute("RELEASE s1", []));
        step!("PRAGMA user_version=3", conn.pragma_update(None, "user_version", 3));
        step!("ALTER TABLE ADD COLUMN", conn.execute("ALTER TABLE elements ADD COLUMN extra TEXT DEFAULT 'x'", []));
        step!("ALTER TABLE RENAME COLUMN", conn.execute("ALTER TABLE elements RENAME COLUMN extra TO extra2", []));
        step!("ALTER TABLE DROP COLUMN", conn.execute("ALTER TABLE elements DROP COLUMN extra2", []));
        step!("CREATE TRIGGER", conn.execute("CREATE TRIGGER t1 AFTER INSERT ON chunks BEGIN UPDATE elements SET state=state+1 WHERE id=1; END", []));
        step!("CREATE VIEW", conn.execute("CREATE VIEW v1 AS SELECT element, COUNT(*) c FROM weights GROUP BY element", []));
        step!("json_extract", q_all(&conn, "SELECT json_extract('{\"a\":{\"b\":5}}', '$.a.b')"));
        step!("foreign_keys pragma", q_all(&conn, "PRAGMA foreign_keys"));
        step!("wal_checkpoint(TRUNCATE)", q_all(&conn, "PRAGMA wal_checkpoint(TRUNCATE)"));
        step!("integrity_check", q_all(&conn, "PRAGMA integrity_check"));
        let bak = format!("{path}.bak");
        let _ = std::fs::remove_file(&bak);
        step!("VACUUM INTO (backup)", conn.execute(&format!("VACUUM INTO '{bak}'"), []));
        step!("VACUUM", conn.execute("VACUUM", []));
    }
    {
        let conn = open(path, mode)?;
        step!("reopen: user_version (want 3)", q_all(&conn, "PRAGMA user_version"));
        step!("reopen: occasions notes", q_all(&conn, "SELECT seq, note FROM occasions ORDER BY seq"));
        step!("reopen: weight (1,7)", q_all(&conn, "SELECT weight, avg, n FROM weights WHERE element=1 AND node=7"));
        step!("reopen: blob length (want 1024)", q_all(&conn, "SELECT length(meaning) FROM elements WHERE id=1"));
        step!("reopen: journal_mode", q_all(&conn, "PRAGMA journal_mode"));
        step!("reopen: integrity_check", q_all(&conn, "PRAGMA integrity_check"));
    }
    let bak = format!("{path}.bak");
    if std::path::Path::new(&bak).exists() {
        let conn = Connection::open(&bak)?;
        step!("backup file: count occasions", q_all(&conn, "SELECT COUNT(*) FROM occasions"));
    }
    Ok(())
}

fn probe(path: &str, mode: &str, tag: &str, hold_ms: u64) -> i32 {
    let t = Instant::now();
    let conn = match open(path, mode) {
        Ok(x) => {
            println!("[{tag}] open ok after {} ms", t.elapsed().as_millis());
            x
        }
        Err(e) => {
            println!("[{tag}] OPEN REFUSED after {} ms: {e}", t.elapsed().as_millis());
            return 3;
        }
    };
    println!("[{tag}] journal_mode={:?}", q_all(&conn, "PRAGMA journal_mode"));
    match q_i64(&conn, "SELECT COUNT(*) FROM occasions") {
        Ok(n) => println!("[{tag}] read ok: occasions={n}"),
        Err(e) => println!("[{tag}] READ ERR: {e}"),
    }
    let t = Instant::now();
    match conn.execute(&format!("INSERT INTO occasions(worker, seq, ts, note) VALUES (777,{},1,'{tag}')", now_ms() % 100000), []) {
        Ok(_) => println!("[{tag}] write ok in {} ms", t.elapsed().as_millis()),
        Err(e) => println!("[{tag}] WRITE ERR after {} ms: {e}", t.elapsed().as_millis()),
    }
    std::io::stdout().flush().unwrap();
    std::thread::sleep(Duration::from_millis(hold_ms));
    match q_i64(&conn, "SELECT COUNT(*) FROM occasions WHERE worker=777") {
        Ok(n) => println!("[{tag}] after hold: rows with worker=777 visible = {n}"),
        Err(e) => println!("[{tag}] READ ERR after hold: {e}"),
    }
    match conn.execute(&format!("INSERT INTO occasions(worker, seq, ts, note) VALUES (777,{},1,'{tag}-2')", now_ms() % 100000), []) {
        Ok(_) => println!("[{tag}] second write ok"),
        Err(e) => println!("[{tag}] SECOND WRITE ERR: {e}"),
    }
    0
}

fn fts(path: &str, mode: &str, n: u64) -> R<()> {
    let conn = open(path, mode)?;
    println!("compile option FTS5: {:?}", q_all(&conn, "SELECT sqlite_compileoption_used('ENABLE_FTS5')"));
    let t = Instant::now();
    match conn.execute("CREATE VIRTUAL TABLE docs USING fts5(body)", []) {
        Ok(_) => println!("FTS create fts5 table ok ({} ms)", t.elapsed().as_millis()),
        Err(e) => {
            println!("FTS CREATE ERR: {e}");
            return Ok(());
        }
    }
    let t = Instant::now();
    conn.execute("BEGIN", [])?;
    {
        let mut ins = conn.prepare("INSERT INTO docs(rowid, body) VALUES (?1, ?2)")?;
        for id in 0..n {
            ins.execute(params![id as i64, make_text(id)])?;
        }
    }
    conn.execute("COMMIT", [])?;
    println!("FTS indexed {n} docs in {} ms (one transaction)", t.elapsed().as_millis());
    let _ = q_all(&conn, "PRAGMA wal_checkpoint(TRUNCATE)");
    let texts: Vec<String> = (0..n).map(make_text).collect();
    let words: Vec<String> = [0u64, 3, 17, 60, 250, 900, 2000, 2900].iter().map(|w| make_word(*w)).collect();
    let mut lat = vec![];
    let mut all_match = true;
    for w in &words {
        let truth = texts.iter().filter(|t| t.split(' ').any(|x| x == w)).count() as i64;
        let t = Instant::now();
        let rows = q_all(&conn, &format!("SELECT rowid, bm25(docs) AS s FROM docs WHERE docs MATCH '{w}' ORDER BY rank LIMIT 10"))?;
        let us = t.elapsed().as_micros() as u64;
        lat.push(us);
        let t = Instant::now();
        let c = q_i64(&conn, &format!("SELECT COUNT(*) FROM docs WHERE docs MATCH '{w}'"))?;
        let us2 = t.elapsed().as_micros();
        if c != truth {
            all_match = false;
        }
        println!("  word {w}: top10 in {us} us (first={:?}); count={c} (scan truth {truth}) in {us2} us", rows.first());
    }
    let q = format!("{} {}", words[0], words[1]);
    let t = Instant::now();
    let rows = q_all(&conn, &format!("SELECT rowid, bm25(docs) AS s FROM docs WHERE docs MATCH '{q}' ORDER BY rank LIMIT 10"))?;
    println!("  two words '{q}' (implicit AND): {} rows in {} us, first={:?}", rows.len(), t.elapsed().as_micros(), rows.first());
    let (med, _, max) = stats(&mut lat);
    println!("FTS ranked top-10 query: median {med} us, worst {max} us over {} queries; counts match scan: {all_match}", lat.len());
    let t = Instant::now();
    for id in n..n + 200 {
        conn.execute("INSERT INTO docs(rowid, body) VALUES (?1, ?2)", params![id as i64, make_text(id)])?;
    }
    println!("FTS 200 single-row autocommit inserts: {} ms total", t.elapsed().as_millis());
    let t = Instant::now();
    let c = q_i64(&conn, &format!("SELECT COUNT(*) FROM docs WHERE docs MATCH '{}'", make_word(3)))?;
    println!("FTS query after incremental inserts: count={c} in {} us", t.elapsed().as_micros());
    println!("FTS integrity_check: {:?}", q_all(&conn, "PRAGMA integrity_check"));
    Ok(())
}

fn ftsfallback(path: &str, mode: &str, n: u64) -> R<()> {
    let conn = open(path, mode)?;
    conn.execute("CREATE TABLE docs(id INTEGER PRIMARY KEY, body TEXT NOT NULL, len INTEGER NOT NULL)", [])?;
    conn.execute("CREATE TABLE postings(term TEXT NOT NULL, doc INTEGER NOT NULL, tf INTEGER NOT NULL, PRIMARY KEY(term, doc))", [])?;
    let t = Instant::now();
    conn.execute("BEGIN", [])?;
    let mut total_len = 0u64;
    let mut npost = 0u64;
    {
        let mut ins = conn.prepare("INSERT INTO docs(id, body, len) VALUES (?1, ?2, ?3)")?;
        let mut insp = conn.prepare("INSERT INTO postings(term, doc, tf) VALUES (?1, ?2, ?3)")?;
        for id in 0..n {
            let text = make_text(id);
            let mut tf: std::collections::BTreeMap<&str, i64> = Default::default();
            let mut len = 0;
            for w in text.split(' ') {
                *tf.entry(w).or_default() += 1;
                len += 1;
            }
            total_len += len as u64;
            ins.execute(params![id as i64, text.as_str(), len as i64])?;
            for (w, c) in tf {
                insp.execute(params![w, id as i64, c])?;
                npost += 1;
            }
        }
    }
    conn.execute("COMMIT", [])?;
    println!("FALLBACK indexed {n} docs, {npost} postings in {} ms (one transaction)", t.elapsed().as_millis());
    let avg = total_len as f64 / n as f64;
    let texts: Vec<String> = (0..n).map(make_text).collect();
    let mut lat = vec![];
    let mut all_match = true;
    for wi in [0u64, 3, 17, 60, 250, 900, 2000, 2900] {
        let w = make_word(wi);
        let truth = texts.iter().filter(|t| t.split(' ').any(|x| x == w)).count();
        let t = Instant::now();
        let mut st = conn.prepare_cached("SELECT p.doc, p.tf, d.len FROM postings p JOIN docs d ON d.id=p.doc WHERE p.term=?1")?;
        let mut rows = st.query(params![w.as_str()])?;
        let mut hits: Vec<(i64, i64, i64)> = vec![];
        while let Some(r) = rows.next()? {
            hits.push((r.get(0)?, r.get(1)?, r.get(2)?));
        }
        let df = hits.len() as f64;
        let idf = ((n as f64 - df + 0.5) / (df + 0.5) + 1.0).ln();
        let mut scored: Vec<(f64, i64)> = hits
            .iter()
            .map(|(d, tf, len)| {
                let tf = *tf as f64;
                (idf * tf * 2.2 / (tf + 1.2 * (0.25 + 0.75 * *len as f64 / avg)), *d)
            })
            .collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap().then(a.1.cmp(&b.1)));
        scored.truncate(10);
        let us = t.elapsed().as_micros() as u64;
        lat.push(us);
        if hits.len() != truth {
            all_match = false;
        }
        println!("  word {w}: {} hits (scan truth {truth}), top10 in {us} us, first={:?}", hits.len(), scored.first());
    }
    let (med, _, max) = stats(&mut lat);
    println!("FALLBACK ranked top-10 query: median {med} us, worst {max} us; counts match scan: {all_match}");
    Ok(())
}

fn vectors(path: &str, mode: &str, n: u64) -> R<()> {
    let conn = open(path, mode)?;
    conn.execute("CREATE TABLE vecs(id INTEGER PRIMARY KEY, meaning BLOB NOT NULL)", [])?;
    let t = Instant::now();
    conn.execute("BEGIN", [])?;
    {
        let mut ins = conn.prepare("INSERT INTO vecs(id, meaning) VALUES (?1, ?2)")?;
        for id in 0..n {
            ins.execute(params![id as i64, vec_to_blob(&make_vec(id))])?;
            if id % 10000 == 9999 {
                conn.execute("COMMIT", [])?;
                conn.execute("BEGIN", [])?;
            }
        }
    }
    conn.execute("COMMIT", [])?;
    println!("VEC inserted {n} x {DIM} f32 blobs in {} ms (10 transactions)", t.elapsed().as_millis());
    let _ = q_all(&conn, "PRAGMA wal_checkpoint(TRUNCATE)");
    println!("VEC db file size = {} bytes", std::fs::metadata(path).map(|m| m.len()).unwrap_or(0));
    vec_queries(&conn, n)
}

fn vec_queries(conn: &Connection, n: u64) -> R<()> {
    let queries: Vec<Vec<f32>> = (0..5u64)
        .map(|i| {
            let mut v = make_vec(i * 7919 % n);
            let mut r = Rng::new(555 + i);
            for x in v.iter_mut() {
                *x += 0.3 * r.f32();
            }
            v
        })
        .collect();
    let mut scan_us = vec![];
    for (qi, q) in queries.iter().enumerate() {
        let qblob = vec_to_blob(q);
        let dberr = conn.query_row("SELECT vector_distance_cos(?1, ?1)", params![qblob], |r| r.get::<_, f64>(0)).err();
        let t = Instant::now();
        let qn = norm(q);
        let mut top: Vec<(f32, i64)> = vec![];
        let mut st = conn.prepare_cached("SELECT id, meaning FROM vecs")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let b = r.get_ref(1)?.as_blob().unwrap();
            push_top(&mut top, 10, cos_dist_blob(q, qn, b), id);
        }
        let t_scan = t.elapsed().as_micros() as u64;
        let ids_scan: Vec<i64> = top.iter().map(|x| x.1).collect();
        println!("  q{qi}: db_fn err={:?}; rust_scan {t_scan} us; scan={ids_scan:?} d0={:?}", dberr.map(|e| e.to_string()), top.first().map(|x| x.0));
        scan_us.push(t_scan);
    }
    let (m2, _, w2) = stats(&mut scan_us);
    println!("VEC top-10 cosine over {n}: read blobs + Rust scan median {} ms worst {} ms", m2 / 1000, w2 / 1000);
    let mut all: Vec<(i64, Vec<u8>)> = Vec::with_capacity(n as usize);
    let t = Instant::now();
    {
        let mut st = conn.prepare("SELECT id, meaning FROM vecs")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            all.push((r.get(0)?, r.get(1)?));
        }
    }
    let load = t.elapsed().as_millis();
    let t = Instant::now();
    let q = &queries[0];
    let qn = norm(q);
    let mut top = vec![];
    for (id, b) in &all {
        push_top(&mut top, 10, cos_dist_blob(q, qn, b), *id);
    }
    println!("VEC load all blobs into memory: {load} ms; pure Rust scan of loaded vectors (scalar loop): {} ms", t.elapsed().as_millis());
    Ok(())
}

fn sql(path: &str, mode: &str, stmts: &[String]) -> i32 {
    let conn = match if mode == "raw" { Connection::open(path) } else { open(path, mode) } {
        Ok(x) => x,
        Err(e) => {
            println!("OPEN ERR: {e}");
            return 3;
        }
    };
    for s in stmts {
        let t = Instant::now();
        match q_all(&conn, s) {
            Ok(rows) => {
                let shown: Vec<_> = rows.iter().take(12).collect();
                println!("sql> {s}\n  ok {} rows in {} us: {:?}", rows.len(), t.elapsed().as_micros(), shown)
            }
            Err(e) => println!("sql> {s}\n  ERR: {e}"),
        }
    }
    0
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let cmd = a.get(1).map(|s| s.as_str()).unwrap_or("");
    let r: R<i32> = (|| {
        Ok(match cmd {
            "noop" => 0,
            "init" => {
                init(&a[2], &a[3])?;
                0
            }
            "basics" => {
                basics(&a[2], &a[3])?;
                0
            }
            "worker" => worker(&a[2], &a[3], a[4].parse().unwrap(), a[5].parse().unwrap(), &a[6], a[7].parse().unwrap()),
            "verify" => verify(&a[2], &a[3], &a[4..])?,
            "hook" => hook(&a[2], &a[3], a[4].parse().unwrap()),
            "longwriter" => longwriter(&a[2], &a[3], &a[4], &a[5]),
            "threads" => threads(&a[2], &a[3], a[4].parse().unwrap(), a[5].parse().unwrap(), &a[6]),
            "crashwriter" => crashwriter(&a[2], &a[3], a[4].parse().unwrap()),
            "crashverify" => crashverify(&a[2], &a[3], &a[4])?,
            "probe" => probe(&a[2], &a[3], &a[4], a[5].parse().unwrap()),
            "fts" => {
                fts(&a[2], &a[3], a[4].parse().unwrap())?;
                0
            }
            "ftsfallback" => {
                ftsfallback(&a[2], &a[3], a[4].parse().unwrap())?;
                0
            }
            "vec" => {
                vectors(&a[2], &a[3], a[4].parse().unwrap())?;
                0
            }
            "sql" => sql(&a[2], &a[3], &a[4..]),
            _ => {
                eprintln!("unknown command");
                2
            }
        })
    })();
    let code = match r {
        Ok(c) => c,
        Err(e) => {
            println!("FATAL {cmd}: {e}");
            4
        }
    };
    std::process::exit(code);
}
