// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

// Orchestrator: spawns spike processes, gathers timings. std only.
use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}
fn stats(v: &mut Vec<u64>) -> (u64, u64, u64) {
    if v.is_empty() {
        return (0, 0, 0);
    }
    v.sort_unstable();
    let n = v.len();
    (v[n / 2], v[((n * 99) / 100).min(n - 1)], v[n - 1])
}
fn fresh(dir: &str, name: &str) -> String {
    std::fs::create_dir_all(dir).unwrap();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let f = e.file_name().to_string_lossy().to_string();
        if f.starts_with(name) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    format!("{dir}/{name}.db")
}
fn run(exe: &str, args: &[&str]) -> (i32, String) {
    let o = Command::new(exe).args(args).output().unwrap();
    (o.status.code().unwrap_or(-1), format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr)))
}

struct Agg {
    committed: u64,
    errors: u64,
    retries: u64,
    busy: u64,
    conflict: u64,
    lat: Vec<u64>,
    rlat: Vec<u64>,
    msgs: Vec<String>,
    worker_ms: Vec<u64>,
}
fn parse(files: &[String]) -> Agg {
    let mut a = Agg { committed: 0, errors: 0, retries: 0, busy: 0, conflict: 0, lat: vec![], rlat: vec![], msgs: vec![], worker_ms: vec![] };
    for f in files {
        let s = std::fs::read_to_string(f).unwrap_or_default();
        if s.is_empty() {
            a.msgs.push(format!("(no result file {f})"));
        }
        for line in s.lines() {
            let mut it = line.splitn(2, ' ');
            match (it.next(), it.next()) {
                (Some("S"), Some(rest)) => {
                    let v: Vec<u64> = rest.split_whitespace().map(|x| x.parse().unwrap_or(0)).collect();
                    a.committed += v[1];
                    a.errors += v[2];
                    a.retries += v[3];
                    a.busy += v[4];
                    a.conflict += v[5];
                    a.worker_ms.push(v[6]);
                }
                (Some("L"), Some(x)) => a.lat.push(x.parse().unwrap()),
                (Some("R"), Some(x)) => a.rlat.push(x.parse().unwrap()),
                (Some("E"), Some(x)) => {
                    if !a.msgs.iter().any(|m| m == x) && a.msgs.len() < 8 {
                        a.msgs.push(x.to_string())
                    }
                }
                _ => {}
            }
        }
    }
    a
}

fn multi(exe: &str, dir: &str, mode: &str, nproc: usize, ntx: usize) {
    let name = format!("multi_{mode}_{nproc}");
    let db = fresh(dir, &name);
    let (c, o) = run(exe, &["init", &db, mode]);
    if c != 0 {
        println!("MULTI mode={mode} procs={nproc}: INIT FAILED: {}", o.trim());
        return;
    }
    let start_at = now_ms() + 1500;
    let mut kids = vec![];
    let mut files = vec![];
    for w in 0..nproc {
        let out = format!("{dir}/{name}_w{w}.txt");
        let _ = std::fs::remove_file(&out);
        kids.push(Command::new(exe).args(["worker", &db, mode, &w.to_string(), &ntx.to_string(), &out, &start_at.to_string()]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
        files.push(out);
    }
    let mut codes = vec![];
    let mut stderrs = String::new();
    for k in kids {
        let o = k.wait_with_output().unwrap();
        codes.push(o.status.code().unwrap_or(-1));
        let e = String::from_utf8_lossy(&o.stderr);
        if !e.trim().is_empty() && stderrs.len() < 600 {
            stderrs.push_str(&e.chars().take(300).collect::<String>());
        }
    }
    let total_ms = now_ms().saturating_sub(start_at);
    let mut a = parse(&files);
    let (med, p99, max) = stats(&mut a.lat);
    let (rmed, _, rmax) = stats(&mut a.rlat);
    println!(
        "MULTI mode={mode} procs={nproc} tx/proc={ntx}: total {total_ms} ms; committed {}/{}; throughput {:.0} tx/s; write tx latency median {med} us p99 {p99} us worst {max} us; read median {rmed} us worst {rmax} us; errors {} retries {} (busy {} conflict {}); exit codes {:?}",
        a.committed, nproc * ntx, a.committed as f64 * 1000.0 / total_ms.max(1) as f64, a.errors, a.retries, a.busy, a.conflict, codes
    );
    for m in &a.msgs {
        println!("    msg: {m}");
    }
    if !stderrs.is_empty() {
        println!("    stderr: {}", stderrs.replace('\n', " | "));
    }
    let mut args: Vec<&str> = vec!["verify", &db, mode];
    for f in &files {
        args.push(f);
    }
    let (c, o) = run(exe, &args);
    println!("    verify(exit {c}): {}", o.trim());
}

fn threads(exe: &str, dir: &str, mode: &str, nthreads: usize, ntx: usize) {
    let name = format!("threads_{mode}_{nthreads}");
    let db = fresh(dir, &name);
    let (c, o) = run(exe, &["init", &db, mode]);
    if c != 0 {
        println!("THREADS mode={mode}: INIT FAILED: {}", o.trim());
        return;
    }
    let prefix = format!("{dir}/{name}_t");
    let t = Instant::now();
    let (c, o) = run(exe, &["threads", &db, mode, &nthreads.to_string(), &ntx.to_string(), &prefix]);
    let wall = t.elapsed().as_millis();
    let files: Vec<String> = (0..nthreads).map(|w| format!("{prefix}{w}.txt")).collect();
    let mut a = parse(&files);
    let (med, p99, max) = stats(&mut a.lat);
    let (rmed, _, rmax) = stats(&mut a.rlat);
    println!(
        "THREADS mode={mode} threads={nthreads} tx/thread={ntx}: {} (process wall {wall} ms, exit {c}); committed {}/{}; write tx latency median {med} us p99 {p99} us worst {max} us; read median {rmed} us worst {rmax} us; errors {} retries {} (busy {} conflict {})",
        o.trim().replace('\n', " | "), a.committed, nthreads * ntx, a.errors, a.retries, a.busy, a.conflict
    );
    for m in &a.msgs {
        println!("    msg: {m}");
    }
    let mut args: Vec<&str> = vec!["verify", &db, mode];
    for f in &files {
        args.push(f);
    }
    let (c, o) = run(exe, &args);
    println!("    verify(exit {c}): {}", o.trim());
}

fn field(line: &str, key: &str) -> Option<u64> {
    line.split_whitespace().find_map(|t| t.strip_prefix(key).and_then(|v| v.parse().ok()))
}

/// gap: "seq" = one after another; number = start one every N ms regardless (overlapping)
fn hook(exe: &str, dir: &str, mode: &str, nhooks: usize, gap: &str, with_writer: bool) {
    let name = format!("hook_{mode}_{gap}_{}", if with_writer { "w" } else { "now" });
    let db = fresh(dir, &name);
    let (c, o) = run(exe, &["init", &db, mode]);
    if c != 0 {
        println!("HOOK mode={mode}: INIT FAILED: {}", o.trim());
        return;
    }
    // baseline: process spawn+exit with no database work
    let mut base = vec![];
    for _ in 0..30 {
        let t = Instant::now();
        let _ = run(exe, &["noop"]);
        base.push(t.elapsed().as_micros() as u64);
    }
    let (bmed, _, bmax) = stats(&mut base);
    let stop = format!("{dir}/{name}_stop");
    let lw_out = format!("{dir}/{name}_lw.txt");
    let _ = std::fs::remove_file(&stop);
    let _ = std::fs::remove_file(&lw_out);
    let mut lw = None;
    if with_writer {
        let errf = std::fs::File::create(format!("{dir}/{name}_lw_stderr.txt")).unwrap(); let mut child = Command::new(exe).args(["longwriter", &db, mode, &stop, &lw_out]).stdout(Stdio::piped()).stderr(Stdio::from(errf)).spawn().unwrap();
        let mut rd = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        rd.read_line(&mut line).unwrap();
        if !line.contains("ready") {
            println!("HOOK mode={mode}: long writer did not start: {}", line.trim());
        }
        lw = Some((child, rd));
        std::thread::sleep(Duration::from_millis(300));
    }
    let results: Arc<Mutex<Vec<(usize, u64, i32, String)>>> = Arc::new(Mutex::new(vec![]));
    let t_all = Instant::now();
    if gap == "seq" {
        for i in 0..nhooks {
            let t = Instant::now();
            let (c, o) = run(exe, &["hook", &db, mode, &i.to_string()]);
            results.lock().unwrap().push((i, t.elapsed().as_micros() as u64, c, o));
        }
    } else {
        let g: u64 = gap.parse().unwrap();
        let mut hs = vec![];
        for i in 0..nhooks {
            let (exe, db, mode, results) = (exe.to_string(), db.clone(), mode.to_string(), results.clone());
            hs.push(std::thread::spawn(move || {
                let t = Instant::now();
                let (c, o) = run(&exe, &["hook", &db, &mode, &i.to_string()]);
                results.lock().unwrap().push((i, t.elapsed().as_micros() as u64, c, o));
            }));
            std::thread::sleep(Duration::from_millis(g));
        }
        for h in hs {
            h.join().unwrap();
        }
    }
    let all_ms = t_all.elapsed().as_millis();
    std::fs::write(&stop, "x").unwrap();
    let mut files = vec![];
    let mut lw_summary = String::from("no long writer");
    if let Some((mut child, mut rd)) = lw {
        let mut rest = String::new();
        let _ = rd.read_to_string(&mut rest);
        let code = child.wait().unwrap().code().unwrap_or(-1);
        let mut a = parse(&[lw_out.clone()]);
        let (med, p99, max) = stats(&mut a.lat);
        lw_summary = format!("long writer (exit {code}) committed {} tx in {:?} ms, latency median {med} us p99 {p99} us worst {max} us, errors {} retries {} msgs {:?}", a.committed, a.worker_ms, a.errors, a.retries, a.msgs);
        files.push(lw_out.clone());
    }
    let res = results.lock().unwrap();
    let mut dur: Vec<u64> = res.iter().map(|r| r.1).collect();
    let mut open: Vec<u64> = vec![];
    let mut read: Vec<u64> = vec![];
    let mut write: Vec<u64> = vec![];
    let mut ok = 0;
    let mut retries = 0;
    let mut fails: Vec<String> = vec![];
    let hookfile = format!("{dir}/{name}_hooks.txt");
    let mut hf = String::new();
    for (i, _, c, o) in res.iter() {
        let good = *c == 0 && o.contains("read=ok") && o.contains("write=ok");
        if good {
            ok += 1;
            hf.push_str(&format!("C {} 0\n", 10_000 + i));
        } else if fails.len() < 4 {
            fails.push(o.trim().chars().take(240).collect());
        }
        if let Some(v) = field(o, "open_us=") {
            open.push(v)
        }
        if let Some(v) = field(o, "read_us=") {
            read.push(v)
        }
        if let Some(v) = field(o, "write_us=") {
            write.push(v)
        }
        retries += field(o, "retries=").unwrap_or(0);
    }
    std::fs::write(&hookfile, hf).unwrap();
    files.push(hookfile);
    let (dmed, dp99, dmax) = stats(&mut dur);
    let (omed, _, omax) = stats(&mut open);
    let (rmed, _, rmax) = stats(&mut read);
    let (wmed, _, wmax) = stats(&mut write);
    println!(
        "HOOK mode={mode} n={nhooks} spacing={gap} long_writer={with_writer}: ok {ok}/{nhooks}; whole run {all_ms} ms; per process start-to-exit median {dmed} us p99 {dp99} us worst {dmax} us (bare process spawn baseline median {bmed} us worst {bmax} us); inside: open median {omed} worst {omax} us, read median {rmed} worst {rmax} us, write median {wmed} worst {wmax} us; hook retries {retries}"
    );
    println!("    {lw_summary}");
    for f in &fails {
        println!("    hook failure: {f}");
    }
    let mut args: Vec<&str> = vec!["verify", &db, mode];
    for f in &files {
        args.push(f);
    }
    let (c, o) = run(exe, &args);
    println!("    verify(exit {c}): {}", o.trim());
}

fn crash(exe: &str, dir: &str, mode: &str, rounds: usize) {
    let name = format!("crash_{mode}");
    let db = fresh(dir, &name);
    let (c, o) = run(exe, &["init", &db, mode]);
    if c != 0 {
        println!("CRASH mode={mode}: INIT FAILED: {}", o.trim());
        return;
    }
    let ackfile = format!("{dir}/{name}_acks.txt");
    let mut acks = String::new();
    let mut okc = 0;
    let mut total_acked = 0;
    let mut last = String::new();
    let mut seed = 12345u64;
    let mut errs: Vec<String> = vec![];
    for r in 1..=rounds {
        let mut child = Command::new(exe).args(["crashwriter", &db, mode, &r.to_string()]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let pid = child.id();
        let so = child.stdout.take().unwrap();
        let state = Arc::new(Mutex::new((false, 0i64, Vec::<String>::new())));
        let st2 = state.clone();
        let rd = std::thread::spawn(move || {
            for line in BufReader::new(so).lines().map_while(Result::ok) {
                let mut s = st2.lock().unwrap();
                if line == "READY" {
                    s.0 = true;
                } else if let Some(n) = line.strip_prefix("ACK ") {
                    s.1 = n.parse().unwrap();
                } else if s.2.len() < 3 {
                    s.2.push(line);
                }
            }
        });
        let t = Instant::now();
        while !state.lock().unwrap().0 && t.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(2));
            if let Ok(Some(_)) = child.try_wait() {
                break;
            }
        }
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        let wait = 20 + (seed >> 33) % 230;
        std::thread::sleep(Duration::from_millis(wait));
        let k = Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).output().unwrap();
        let _ = child.wait();
        rd.join().unwrap();
        let s = state.lock().unwrap();
        for m in &s.2 {
            if errs.len() < 6 && !errs.contains(m) {
                errs.push(m.clone());
            }
        }
        if !k.status.success() && errs.len() < 6 {
            errs.push(format!("taskkill: {}", String::from_utf8_lossy(&k.stderr).trim()));
        }
        total_acked += s.1;
        acks.push_str(&format!("{r} {}\n", s.1));
        std::fs::write(&ackfile, &acks).unwrap();
        let (c, o) = run(exe, &["crashverify", &db, mode, &ackfile]);
        last = o.trim().to_string();
        if c == 0 {
            okc += 1;
        } else {
            println!("    round {r} (killed after {wait} ms, acked {}): verify exit {c}: {}", s.1, last.chars().take(400).collect::<String>());
        }
    }
    println!("CRASH mode={mode}: {rounds} hard kills (taskkill /F), {total_acked} acknowledged commits in total; verify OK after {okc}/{rounds} kills");
    println!("    last verify: {last}");
    for e in &errs {
        println!("    writer output: {e}");
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a[1].as_str() {
        "multi" => multi(&a[2], &a[3], &a[4], a[5].parse().unwrap(), a[6].parse().unwrap()),
        "threads" => threads(&a[2], &a[3], &a[4], a[5].parse().unwrap(), a[6].parse().unwrap()),
        "hook" => hook(&a[2], &a[3], &a[4], a[5].parse().unwrap(), &a[6], a.get(7).map(|s| s != "nowriter").unwrap_or(true)),
        "crash" => crash(&a[2], &a[3], &a[4], a[5].parse().unwrap()),
        "crash2" => crash2(&a[2], &a[3], &a[4], a[5].parse().unwrap()),
        _ => eprintln!("unknown"),
    }
}

// ---- crash2: a persistent writer keeps writing while another writer is hard-killed N times ----
struct Tracked {
    child: std::process::Child,
    state: Arc<Mutex<(bool, i64, Vec<String>)>>,
    rd: Option<std::thread::JoinHandle<()>>,
}
fn spawn_tracked(exe: &str, db: &str, mode: &str, run: usize) -> Tracked {
    let errf = std::fs::File::create(format!("{db}.stderr_{run}.txt")).unwrap();
    let mut child = Command::new(exe).args(["crashwriter", db, mode, &run.to_string()]).stdout(Stdio::piped()).stderr(Stdio::from(errf)).spawn().unwrap();
    let so = child.stdout.take().unwrap();
    let state = Arc::new(Mutex::new((false, 0i64, Vec::<String>::new())));
    let st2 = state.clone();
    let rd = std::thread::spawn(move || {
        for line in BufReader::new(so).lines().map_while(Result::ok) {
            let mut s = st2.lock().unwrap();
            if line == "READY" {
                s.0 = true;
            } else if let Some(n) = line.strip_prefix("ACK ") {
                s.1 = n.parse().unwrap();
            } else if s.2.len() < 4 && !s.2.contains(&line) {
                s.2.push(line);
            }
        }
    });
    Tracked { child, state, rd: Some(rd) }
}
fn kill_tracked(t: &mut Tracked) -> (i64, Vec<String>) {
    let pid = t.child.id();
    let _ = Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).output();
    let _ = t.child.wait();
    if let Some(h) = t.rd.take() {
        h.join().unwrap();
    }
    let s = t.state.lock().unwrap();
    (s.1, s.2.clone())
}
pub fn crash2(exe: &str, dir: &str, mode: &str, rounds: usize) {
    let name = format!("crash2_{mode}");
    let db = fresh(dir, &name);
    let (c, o) = run(exe, &["init", &db, mode]);
    if c != 0 {
        println!("CRASH2 mode={mode}: INIT FAILED: {}", o.trim());
        return;
    }
    let ackfile = format!("{dir}/{name}_acks.txt");
    let mut acks = String::new();
    let mut msgs: Vec<String> = vec![];
    let mut persistent = spawn_tracked(exe, &db, mode, 1000);
    std::thread::sleep(Duration::from_millis(300));
    let mut seed = 777u64;
    let mut total = 0;
    for r in 1..=rounds {
        let mut t = spawn_tracked(exe, &db, mode, r);
        let t0 = Instant::now();
        while !t.state.lock().unwrap().0 && t0.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(2));
            if let Ok(Some(_)) = t.child.try_wait() {
                break;
            }
        }
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        std::thread::sleep(Duration::from_millis(20 + (seed >> 33) % 230));
        let (a, m) = kill_tracked(&mut t);
        total += a;
        acks.push_str(&format!("{r} {a}\n"));
        for x in m {
            if msgs.len() < 8 && !msgs.contains(&x) {
                msgs.push(x);
            }
        }
    }
    let alive = matches!(persistent.child.try_wait(), Ok(None));
    let (a, m) = kill_tracked(&mut persistent);
    acks.push_str(&format!("1000 {a}\n"));
    for x in m {
        if msgs.len() < 8 && !msgs.contains(&x) {
            msgs.push(format!("persistent: {x}"));
        }
    }
    std::fs::write(&ackfile, &acks).unwrap();
    let (c, o) = run(exe, &["crashverify", &db, mode, &ackfile]);
    println!("CRASH2 mode={mode}: {rounds} hard kills of one writer while a second process kept writing (still alive at end: {alive}); killed writers acked {total} commits, persistent writer acked {a}; final verify exit {c}");
    println!("    {}", o.trim().chars().take(600).collect::<String>());
    for e in &msgs {
        println!("    writer output: {}", e.chars().take(300).collect::<String>());
    }
}
