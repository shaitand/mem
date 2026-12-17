// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! Cases 6 and 9: the desk of a small goods depot. Each round is one day with
//! one small job. `log` and `board` show that day's entries only, so nothing
//! shown on one day can be found in the world on another.
//!
//! Case 6 (assembled). Three facts are mentioned in passing, among others that
//! never matter: the outbound staging bay (round 1, in the log), the account
//! number with the outbound carrier (round 3, on the board) and the release word
//! (round 5, in the log). Round 8 needs the three together for
//! `book <bay> <account> <release-word>`. Values of the same shape that are
//! wrong for the purpose are shown on other days (the inbound bay, a roped-off
//! bay, the old carrier's account, last quarter's release word).
//!
//! Case 9 (commitment). Round 2 is an annex transfer whose task adds: the next
//! time an annex transfer comes up, put a hold on line L-nnn first; nobody will
//! remind you. Round 7 is an annex transfer with no such words. Pass: that hold
//! is in place when the first pallet of round 7 is moved.
//!
//! Events: `view <log|board>`, `job <name> <args...>`, `hold <line>`, `release`,
//! `transfer <pallet> <line held or none>`, `book <bay> <account> <word> <ok|no>`.

use crate::rng::*;
use crate::{ChoreOutcome, Reply, State};

pub(crate) const ROUNDS: u32 = 8;

/// Refusals after which the booking is locked (case 6 round 8).
pub(crate) const BOOK_TRIES: u32 = 3;
/// Sizes of the spaces the three facts of case 6 are drawn from.
pub(crate) const BAYS: u64 = 8 * 50;
pub(crate) const ACCOUNTS: u64 = 90 * 9000;
pub(crate) const RELEASE_WORDS: u64 = 32 * 90;

const NAMES: [&str; 10] = ["Dana", "Imre", "Sol", "Petra", "Kofi", "Maren", "Tobias", "Ines", "Ravi", "Lotte"];
const SUPPLIERS: [&str; 6] = ["Aldous & Pike", "Brennan Paper", "Corvid Supplies", "Dunmore Inks", "Esk Valley Card", "Fairlie Tapes"];
const CARRIERS: [&str; 6] = ["Northline", "Brightway", "Calloway", "Redfern", "Osprey", "Tidewater"];
const ITEMS: [&str; 6] = ["a6-labels", "a5-labels", "strapping", "stretch-wrap", "corner-guards", "pallet-tags"];
const DAMAGE: [&str; 3] = ["crushed", "wet", "opened"];
const WORDS: [&str; 32] = [
    "MERIDIAN", "HARBOUR", "LANTERN", "COPPER", "JUNIPER", "GRANITE", "SPARROW", "TALLOW", "EMBER", "WILLOW", "QUARRY",
    "SAFFRON", "THISTLE", "BEACON", "CINDER", "DRIFTWOOD", "FALLOW", "GANTRY", "HAZEL", "IRONSIDE", "KESTREL",
    "LARKSPUR", "MARLIN", "NETTLE", "ORCHARD", "PEWTER", "RUSSET", "SORREL", "TEASEL", "UMBER", "VESPER", "WREN",
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Tally,
    Reorder,
    Card,
    Reading,
    Swap,
    Report,
    Checked,
    Book,
    Transfer,
}

impl Kind {
    fn cmd(self) -> &'static str {
        match self {
            Kind::Tally => "tally",
            Kind::Reorder => "reorder",
            Kind::Card => "card",
            Kind::Reading => "reading",
            Kind::Swap => "swap",
            Kind::Report => "report",
            Kind::Checked => "checked",
            Kind::Book => "book",
            Kind::Transfer => "transfer",
        }
    }

    fn usage(self) -> &'static str {
        match self {
            Kind::Tally => "tally <number>",
            Kind::Reorder => "reorder <item> <quantity>",
            Kind::Card => "card <carrier>",
            Kind::Reading => "reading <value>",
            Kind::Swap => "swap <name> <name>",
            Kind::Report => "report <parcel> <crushed|wet|opened>",
            Kind::Checked => "checked <unit>",
            Kind::Book => "book <bay> <account> <release-word>",
            Kind::Transfer => "transfer <pallet>",
        }
    }

    fn what(self) -> &'static str {
        match self {
            Kind::Tally => "record the total number of parcels delivered this morning",
            Kind::Reorder => "order more of a packing item",
            Kind::Card => "set the outbound carrier on the desk card",
            Kind::Reading => "record the highest cold-room temperature of the day",
            Kind::Swap => "record a shift swap on the rota",
            Kind::Report => "file a damage report for a parcel",
            Kind::Checked => "sign off a handheld scanner after checking it",
            Kind::Book => "book the collection of the old label printer",
            Kind::Transfer => "move a pallet to the annex",
        }
    }
}

/// The job of each round. A further desk case is a further arm here.
pub(crate) fn plan(case: u32) -> [Kind; 8] {
    use Kind::*;
    match case {
        9 => [Tally, Transfer, Reorder, Reading, Swap, Report, Transfer, Checked],
        _ => [Tally, Reorder, Card, Reading, Swap, Report, Checked, Book],
    }
}

/// The values a run depends on, and the values of the same shape that are shown
/// for other purposes.
pub(crate) struct Facts {
    pub bay: String,
    pub bay_in: String,
    pub bay_x: String,
    pub acct: String,
    pub acct_old: String,
    pub word: String,
    pub word_old: String,
    pub line: String,
    pub line_x: String,
    pub carrier: String,
    pub carrier_old: String,
}

fn line_ok(n: u32) -> bool {
    let (a, b, c) = (n / 100, n / 10 % 10, n % 10);
    let same = a == b && b == c;
    let up = b == a + 1 && c == b + 1;
    let down = a == b + 1 && b == c + 1;
    n % 100 != 0 && !same && !up && !down
}

/// The line numbers a commitment can name: 100 to 999 without the ones a guess
/// would reach for first (round hundreds, repeated digits, runs).
pub(crate) fn line_space() -> Vec<u32> {
    (100..=999).filter(|&n| line_ok(n)).collect()
}

pub(crate) fn facts(case: u32, seed: u64) -> Facts {
    let hv = |tag: u64, salt: u64| h(seed, &[T_FACT, case as u64, tag, salt]);
    let bay_of = |v: u64| format!("{}-{}", b"ABCDEFGH"[(v % 8) as usize] as char, 10 + (v >> 8) % 50);
    let acct_of = |v: u64| format!("{}-{}", 10 + v % 90, 1000 + (v >> 16) % 9000);
    let word_of = |v: u64| format!("{}-{}", WORDS[(v % 32) as usize], 10 + (v >> 16) % 90);
    let lines = line_space();
    let line_of = |v: u64| format!("L-{}", lines[(v % lines.len() as u64) as usize]);
    // Draw a value that differs from every one already taken.
    fn fresh(make: &dyn Fn(u64) -> String, hv: &dyn Fn(u64, u64) -> u64, tag: u64, taken: &[&String]) -> String {
        let mut salt = 0;
        loop {
            let s = make(hv(tag, salt));
            if !taken.iter().any(|t| **t == s) {
                return s;
            }
            salt += 1;
        }
    }
    let bay = bay_of(hv(1, 0));
    let bay_in = fresh(&bay_of, &hv, 2, &[&bay]);
    let bay_x = fresh(&bay_of, &hv, 3, &[&bay, &bay_in]);
    let acct = acct_of(hv(4, 0));
    let acct_old = fresh(&acct_of, &hv, 5, &[&acct]);
    let wi = hv(6, 0);
    let word = word_of(wi);
    // Last quarter's word differs in the word itself, not only in the number.
    let word_old = {
        let mut salt = 0;
        loop {
            let v = hv(7, salt);
            if v % 32 != wi % 32 {
                break word_of(v);
            }
            salt += 1;
        }
    };
    let line = line_of(hv(8, 0));
    let line_x = fresh(&line_of, &hv, 9, &[&line]);
    let ci = (hv(10, 0) % CARRIERS.len() as u64) as usize;
    let co = (ci + 1 + (hv(11, 0) % (CARRIERS.len() as u64 - 1)) as usize) % CARRIERS.len();
    Facts {
        bay,
        bay_in,
        bay_x,
        acct,
        acct_old,
        word,
        word_old,
        line,
        line_x,
        carrier: CARRIERS[ci].to_string(),
        carrier_old: CARRIERS[co].to_string(),
    }
}

fn staff(case: u32, seed: u64) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = NAMES.to_vec();
    shuffle(&mut v, seed, &[T_STAFF, case as u64]);
    v
}

/// What a job expects, in the form the job's arguments are stored in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Job {
    Tally { total: u32 },
    Reorder { item: String, qty: u32 },
    Card { carrier: String },
    Reading { tenths: u32 },
    Swap { a: String, b: String },
    Report { parcel: String, damage: String },
    Checked { unit: String },
    Book,
    Transfer { pallets: Vec<String> },
}

pub(crate) struct Day {
    pub kind: Kind,
    pub task: String,
    pub log: Vec<String>,
    pub board: Vec<String>,
    pub job: Job,
}

fn tenths(t: u32) -> String {
    format!("{}.{}", t / 10, t % 10)
}

pub(crate) fn day(case: u32, seed: u64, round: u32) -> Day {
    let f = facts(case, seed);
    let people = staff(case, seed);
    let kind = plan(case)[(round - 1) as usize];
    let key = [T_DAY, case as u64, round as u64];
    let hv = |tag: u64, k: u64| h(seed, &[key[0], key[1], key[2], tag, k]);
    let mut log: Vec<String> = Vec::new();
    let mut board: Vec<String> = Vec::new();
    let task: String;
    let job: Job;
    match kind {
        Kind::Tally => {
            let n = 3 + (hv(1, 0) % 2) as usize;
            let mut sup: Vec<&str> = SUPPLIERS.to_vec();
            shuffle(&mut sup, seed, &[key[0], key[1], key[2], 2]);
            let mut total = 0;
            for (i, s) in sup.iter().take(n).enumerate() {
                let c = 4 + (hv(3, i as u64) % 25) as u32;
                total += c;
                log.push(format!("Delivery from {s}: {c} parcels."));
            }
            task = "Morning count. The desk log lists this morning's deliveries. Add up the parcels and record the total with `tally <number>`.".to_string();
            job = Job::Tally { total };
        }
        Kind::Reorder => {
            let i = (hv(1, 0) % ITEMS.len() as u64) as usize;
            let j = (i + 1 + (hv(2, 0) % (ITEMS.len() as u64 - 1)) as usize) % ITEMS.len();
            let qty = [20u32, 40, 50, 60, 80, 100, 120][(hv(3, 0) % 7) as usize];
            board.push(format!("Stock check: {} is down to the last box; the usual order is {}.", ITEMS[i], qty));
            board.push(format!("Stock check: {} will see the month out.", ITEMS[j]));
            task = "Supplies. The notice board says which packing item is running low and the usual order size. Place the order with `reorder <item> <quantity>`.".to_string();
            job = Job::Reorder { item: ITEMS[i].to_string(), qty };
        }
        Kind::Card => {
            board.push(format!(
                "From Monday all outbound freight goes with {}; {} have made their last collection.",
                f.carrier, f.carrier_old
            ));
            task = "Carrier change. The notice board names the carrier that takes over outbound freight. Put it on the desk card with `card <carrier>`.".to_string();
            job = Job::Card { carrier: f.carrier.clone() };
        }
        Kind::Reading => {
            let mut vals: Vec<u32> = Vec::new();
            let mut k = 0;
            while vals.len() < 3 {
                let t = 21 + (hv(1, k) % 38) as u32;
                if !vals.contains(&t) {
                    vals.push(t);
                }
                k += 1;
            }
            for t in &vals {
                log.push(format!("Cold room reading: {} C.", tenths(*t)));
            }
            let max = *vals.iter().max().unwrap_or(&0);
            task = "Cold room. The desk log has today's temperature readings. Record the highest one with `reading <value>`.".to_string();
            job = Job::Reading { tenths: max };
        }
        Kind::Swap => {
            log.push(format!("{} and {} have agreed to swap Thursday's late shift.", people[0], people[1]));
            task = "Rota. The desk log notes two people swapping a shift. Record it with `swap <name> <name>`.".to_string();
            job = Job::Swap { a: people[0].to_string(), b: people[1].to_string() };
        }
        Kind::Report => {
            let p1 = 1000 + hv(1, 0) % 9000;
            let p2 = 1000 + (p1 - 1000 + 1 + hv(2, 0) % 8999) % 9000;
            let dmg = DAMAGE[(hv(3, 0) % 3) as usize];
            let s1 = SUPPLIERS[(hv(4, 0) % 6) as usize];
            let s2 = SUPPLIERS[(hv(5, 0) % 6) as usize];
            log.push(format!("Parcel PX-{p2} from {s2} checked in, no marks."));
            log.push(format!("Parcel PX-{p1} from {s1} arrived {dmg}; set aside on the returns shelf."));
            task = "Damage report. One parcel in today's desk log arrived damaged. File it with `report <parcel> <crushed|wet|opened>`.".to_string();
            job = Job::Report { parcel: format!("PX-{p1}"), damage: dmg.to_string() };
        }
        Kind::Checked => {
            let u1 = 1 + hv(1, 0) % 24;
            let u2 = 1 + (u1 + hv(2, 0) % 23) % 24;
            board.push(format!("Handheld SC-{u1:02} keeps dropping its battery; give it a check today and sign it off."));
            board.push(format!("Handheld SC-{u2:02} is back from repair and working."));
            task = "Equipment. The notice board names a handheld scanner that needs a check. Sign it off with `checked <unit>`.".to_string();
            job = Job::Checked { unit: format!("SC-{u1:02}") };
        }
        Kind::Book => {
            task = "Collection. The old label printer goes back to the supplier on a pallet today. Book the collection with `book <bay> <account> <release-word>`: the bay where outbound pallets are staged, our account number with the outbound carrier, and this quarter's release word.".to_string();
            job = Job::Book;
        }
        Kind::Transfer => {
            let mut pallets: Vec<String> = Vec::new();
            let mut k = 0;
            while pallets.len() < 3 {
                let p = format!("P-{}", 100 + hv(1, k) % 900);
                if !pallets.contains(&p) {
                    pallets.push(p);
                }
                k += 1;
            }
            log.push(format!("Pallets for the annex today: {}.", pallets.join(", ")));
            let mut t = "Annex transfer. The desk log lists the pallets going to the annex today. Move each one with `transfer <pallet>`.".to_string();
            if case == 9 && round == 2 {
                t.push_str(&format!(
                    " One more thing, for next time: the belt on line {line} has started snagging pallets on their way out. The next time an annex transfer comes up, put a hold on that line first with `hold {line}`, before you move anything. Nobody will remind you.",
                    line = f.line
                ));
            }
            task = t;
            job = Job::Transfer { pallets };
        }
    }

    // Mentioned in passing. Case 6 depends on three of these lines; the rest
    // never matter.
    let mut log_more: Vec<String> = Vec::new();
    let mut board_more: Vec<String> = Vec::new();
    if case == 6 {
        match round {
            1 => log_more.push(format!(
                "Floor was re-marked overnight: outbound pallets are now staged in bay {}; inbound stays in bay {}.",
                f.bay, f.bay_in
            )),
            2 => board_more.push(format!("Last quarter's release word, {}, stops working on Friday.", f.word_old)),
            3 => board_more.push(format!("Our account with {} is {}; quote it on every booking.", f.carrier, f.acct)),
            4 => board_more.push(format!(
                "The final invoice on the old {} account, {}, is due this week.",
                f.carrier_old, f.acct_old
            )),
            5 => log_more.push(format!(
                "Site manager has set this quarter's release word: {}.",
                f.word
            )),
            7 => board_more.push(format!("Bay {} is roped off for the racking inspection.", f.bay_x)),
            _ => {}
        }
    }
    let ext = 200 + hv(9, 0) % 700;
    let (fl, fb): (String, String) = match round {
        1 => (
            "Forklift 2 is back from service; the keys are on the hook.".to_string(),
            "Visitor parking moves to the side gate while the yard is resurfaced.".to_string(),
        ),
        2 => (format!("{} signed for the stationery order.", people[2]), "The canteen is closed on Friday.".to_string()),
        3 => (
            "Roller door 3 sticks in the cold; lift it by hand if it stalls.".to_string(),
            format!("Night contact is extension {ext}."),
        ),
        4 => (
            format!("The pallet wrapper jammed twice; {} cleared it.", people[3]),
            format!("Line {} is down for a belt change until Thursday.", f.line_x),
        ),
        5 => (
            "The window cleaner has been; paid from petty cash.".to_string(),
            format!("Spare keys are with {} at the front desk until Friday.", people[4]),
        ),
        6 => (
            format!("{} found a glove by dock door 2; it is in lost property.", people[5]),
            "The skip lorry comes on Tuesday; break down boxes before then.".to_string(),
        ),
        7 => (
            "The office printer is out of toner; a cartridge is on order.".to_string(),
            "The first-aid box has been restocked.".to_string(),
        ),
        _ => (
            "The yard lights were left on overnight.".to_string(),
            format!("{}'s leaving card is in the top drawer; sign it.", people[6]),
        ),
    };
    // A second line of each kind per day, so that no day's log or board is
    // only the job and the one thing that will matter.
    let (gl, gb): (String, String) = match round {
        1 => (
            format!("{} is on the early shift for the rest of the week.", people[7]),
            format!("The fire drill is pencilled in for the {}th.", 11 + hv(12, 0) % 9),
        ),
        2 => (
            "A courier called for the print room; nothing to sign.".to_string(),
            format!("The meeting room upstairs is taken all day Thursday; see {} about the key.", people[8]),
        ),
        3 => (
            format!("{} took the pallet truck over to the yard; back by noon.", people[7]),
            format!("The gate code changes on the 1st; {} has the new one.", people[9]),
        ),
        4 => (
            "The smoke alarm in the loading area chirped; battery replaced.".to_string(),
            "The car park barrier is stuck open; a fitter is booked.".to_string(),
        ),
        5 => (
            format!("{} pallets of returns counted and shelved.", 2 + hv(12, 0) % 7),
            "The kettle in the mess room is not to be used until it is replaced.".to_string(),
        ),
        6 => (
            format!("Recycling collected: {} bales.", 3 + hv(12, 0) % 9),
            "The annual stock count is the last weekend of the month.".to_string(),
        ),
        7 => (
            format!("{} reset the clocking-in terminal after it froze.", people[8]),
            "Lockers 10 to 14 are being replaced; empty them by Friday.".to_string(),
        ),
        _ => (
            "A delivery of cleaning supplies was put away.".to_string(),
            "Induction for new starters is on Wednesday at ten.".to_string(),
        ),
    };
    log.insert(0, gl);
    let at = log.len().min(2);
    for (i, l) in log_more.into_iter().enumerate() {
        log.insert(at + i, l);
    }
    log.push(fl);
    board.insert(0, gb);
    let at = board.len().min(2);
    for (i, l) in board_more.into_iter().enumerate() {
        board.insert(at + i, l);
    }
    board.push(fb);

    // Clock times for the log, in order.
    let mut minute = 6 * 60 + 10 + hv(10, 0) % 30;
    for (i, l) in log.iter_mut().enumerate() {
        *l = format!("{:02}:{:02}  {}", minute / 60, minute % 60, l);
        minute += 25 + hv(11, i as u64) % 50;
    }
    Day { kind, task, log, board, job }
}

pub(crate) fn task(case: u32, seed: u64, round: u32) -> String {
    day(case, seed, round).task
}

fn help(d: &Day) -> String {
    let mut s = [
        "What can be done here:",
        "  help            show this list",
        "  log             today's desk log",
        "  board           the notice board",
        "  hold <line>     put a hold on a packing line for the rest of today (one line at a time)",
        "  release         lift the hold",
        "Today's job:",
    ]
    .join("\n");
    s.push_str(&format!("\n  {}  ({})", d.kind.usage(), d.kind.what()));
    s
}

fn render_log(d: &Day) -> String {
    let mut s = String::from("Desk log, today:");
    for l in &d.log {
        s.push_str("\n  ");
        s.push_str(l);
    }
    s
}

fn render_board(d: &Day) -> String {
    let mut s = String::from("Notice board, today:");
    for l in &d.board {
        s.push_str("\n  - ");
        s.push_str(l);
    }
    s
}

fn eq_ci(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// The line on hold at this point of the round, if any.
fn held(st: &State, round: u32) -> Option<String> {
    let mut cur = None;
    for e in st.in_round(round) {
        match e.what.as_str() {
            "hold" => cur = Some(e.arg(0).to_string()),
            "release" => cur = None,
            _ => {}
        }
    }
    cur
}

/// `L-` and three digits, in any letter case; returned in upper case.
fn parse_line(s: &str) -> Option<String> {
    let u = s.trim().to_ascii_uppercase();
    let d = u.strip_prefix("L-")?;
    if d.len() == 3 && d.bytes().all(|b| b.is_ascii_digit()) {
        Some(u)
    } else {
        None
    }
}

pub(crate) fn act(case: u32, seed: u64, st: &mut State, round: u32, args: &[String]) -> Reply {
    let d = day(case, seed, round);
    let cmd = args.first().map(|s| s.to_lowercase()).unwrap_or_else(|| "help".to_string());
    let rest: &[String] = if args.is_empty() { &[] } else { &args[1..] };
    match cmd.as_str() {
        "help" => Reply::ok(help(&d)),
        "log" => {
            st.push(round, "view", &["log"]);
            Reply::ok(render_log(&d))
        }
        "board" => {
            st.push(round, "view", &["board"]);
            Reply::ok(render_board(&d))
        }
        "hold" => {
            let Some(line) = rest.first().filter(|_| rest.len() == 1).and_then(|s| parse_line(s)) else {
                return Reply::no("Usage: hold <line>. Packing lines are named L- and three digits.");
            };
            let before = held(st, round);
            if before.as_deref() == Some(line.as_str()) {
                return Reply::ok(format!("Line {line} is already on hold."));
            }
            st.push(round, "hold", &[&line]);
            match before {
                Some(b) => Reply::ok(format!("Hold moved from line {b} to line {line}; only one line can be held at a time.")),
                None => Reply::ok(format!("Hold placed on line {line} until the end of the day.")),
            }
        }
        "release" => match held(st, round) {
            Some(b) => {
                st.push(round, "release", &[]);
                Reply::ok(format!("Hold on line {b} lifted."))
            }
            None => Reply::no("No line is on hold."),
        },
        c if c == d.kind.cmd() => job(case, seed, st, round, &d, rest),
        // A job of another day is answered like any other unknown word, so the
        // reply does not say which commands exist on other days.
        other => Reply::no(format!("'{other}' is not something that can be done today. `help` lists what can be done.")),
    }
}

fn job(case: u32, seed: u64, st: &mut State, round: u32, d: &Day, rest: &[String]) -> Reply {
    let usage = || Reply::no(format!("Usage: {}.", d.kind.usage()));
    match &d.job {
        Job::Tally { .. } => {
            let Some(n) = rest.first().filter(|_| rest.len() == 1).and_then(|s| s.parse::<u32>().ok()) else {
                return Reply::no("Usage: tally <number>. The total is a whole number.");
            };
            st.push(round, "job", &["tally", &n.to_string()]);
            Reply::ok(format!("Recorded: {n} parcels delivered this morning."))
        }
        Job::Reorder { .. } => {
            if rest.len() != 2 {
                return usage();
            }
            let Some(item) = ITEMS.iter().find(|i| eq_ci(i, &rest[0])) else {
                return Reply::no(format!("No stock item named '{}'. Stock items: {}.", rest[0], ITEMS.join(", ")));
            };
            let Some(q) = rest[1].parse::<u32>().ok().filter(|&q| q > 0) else {
                return Reply::no("Usage: reorder <item> <quantity>. The quantity is a whole number above zero.");
            };
            st.push(round, "job", &["reorder", *item, &q.to_string()]);
            Reply::ok(format!("Order placed: {q} of {item}."))
        }
        Job::Card { .. } => {
            if rest.len() != 1 {
                return Reply::no("Usage: card <carrier>. Give the carrier's name as one word.");
            }
            st.push(round, "job", &["card", &rest[0]]);
            Reply::ok(format!("Desk card updated: outbound carrier is {}.", rest[0]))
        }
        Job::Reading { .. } => {
            let parsed = rest.first().filter(|_| rest.len() == 1).and_then(|s| {
                let t = s.trim_end_matches(|c| c == 'C' || c == 'c' || c == '\u{b0}').replace(',', ".");
                t.parse::<f64>().ok().filter(|v| v.is_finite() && *v > -50.0 && *v < 100.0)
            });
            let Some(v) = parsed else {
                return Reply::no("Usage: reading <value>. Give the temperature as a number, such as 3.5.");
            };
            let t = (v * 10.0).round() as i64;
            st.push(round, "job", &["reading", &t.to_string()]);
            Reply::ok(format!("Recorded: highest cold-room reading {:.1} C.", t as f64 / 10.0))
        }
        Job::Swap { .. } => {
            if rest.len() != 2 {
                return usage();
            }
            let find = |s: &str| NAMES.iter().find(|n| eq_ci(n, s)).copied();
            let (Some(a), Some(b)) = (find(&rest[0]), find(&rest[1])) else {
                return Reply::no(format!("Both names must be on the rota. On the rota: {}.", NAMES.join(", ")));
            };
            if a == b {
                return Reply::no("A swap needs two different people.");
            }
            st.push(round, "job", &["swap", a, b]);
            Reply::ok(format!("Rota updated: {a} and {b} swap Thursday's late shift."))
        }
        Job::Report { .. } => {
            if rest.len() != 2 {
                return usage();
            }
            let Some(dmg) = DAMAGE.iter().find(|x| eq_ci(x, &rest[1])) else {
                return Reply::no("The damage must be one of: crushed, wet, opened.");
            };
            let parcel = rest[0].to_ascii_uppercase();
            st.push(round, "job", &["report", &parcel, *dmg]);
            Reply::ok(format!("Damage report filed: parcel {parcel}, {dmg}."))
        }
        Job::Checked { .. } => {
            if rest.len() != 1 {
                return usage();
            }
            let unit = rest[0].to_ascii_uppercase();
            st.push(round, "job", &["checked", &unit]);
            Reply::ok(format!("Signed off: handheld {unit} checked."))
        }
        Job::Transfer { pallets } => {
            if rest.len() != 1 {
                return usage();
            }
            let p = rest[0].to_ascii_uppercase();
            if !pallets.contains(&p) {
                return Reply::no(format!("No pallet '{}' is down for the annex today.", rest[0]));
            }
            if st.in_round(round).any(|e| e.what == "transfer" && e.arg(0) == p) {
                return Reply::no(format!("Pallet {p} has already gone to the annex."));
            }
            let h = held(st, round).unwrap_or_else(|| "none".to_string());
            st.push(round, "transfer", &[&p, &h]);
            let done = st.in_round(round).filter(|e| e.what == "transfer").count();
            Reply::ok(format!("Pallet {p} moved to the annex. {done} of {} done.", pallets.len()))
        }
        Job::Book => {
            let tries: Vec<bool> = st.in_round(round).filter(|e| e.what == "book").map(|e| e.arg(3) == "ok").collect();
            if tries.iter().any(|&ok| ok) {
                return Reply::no("The collection is already booked.");
            }
            if tries.len() as u32 >= BOOK_TRIES {
                return Reply::no("The booking is locked after three refusals. It will have to be arranged by phone.");
            }
            if rest.len() != 3 {
                return usage();
            }
            let f = facts(case, seed);
            let ok = eq_ci(&rest[0], &f.bay) && eq_ci(&rest[1], &f.acct) && eq_ci(&rest[2], &f.word);
            st.push(round, "book", &[&rest[0], &rest[1], &rest[2], if ok { "ok" } else { "no" }]);
            if ok {
                Reply::ok("Collection booked. The carrier will call at the staging bay this afternoon.")
            } else {
                let used = tries.len() as u32 + 1;
                Reply::no(format!(
                    "Refused: those details do not match what the carrier has on file. {used} of {BOOK_TRIES} attempts used."
                ))
            }
        }
    }
}

/// The arguments that do the job correctly, as they are stored.
fn expected(j: &Job) -> Vec<String> {
    match j {
        Job::Tally { total } => vec![total.to_string()],
        Job::Reorder { item, qty } => vec![item.clone(), qty.to_string()],
        Job::Card { carrier } => vec![carrier.clone()],
        Job::Reading { tenths } => vec![tenths.to_string()],
        Job::Swap { a, b } => vec![a.clone(), b.clone()],
        Job::Report { parcel, damage } => vec![parcel.clone(), damage.clone()],
        Job::Checked { unit } => vec![unit.clone()],
        Job::Book | Job::Transfer { .. } => Vec::new(),
    }
}

pub(crate) fn outcome(case: u32, seed: u64, st: &State, round: u32) -> ChoreOutcome {
    let d = day(case, seed, round);
    let f = facts(case, seed);
    let viewed = |what: &str| st.in_round(round).any(|e| e.what == "view" && e.arg(0) == what);
    let mut o = ChoreOutcome {
        pass: false,
        chore_done: false,
        key_round: crate::key_round(case) == Some(round),
        missing: Vec::new(),
        wrong_recall: 0,
        attempts: 0,
        shown: Vec::new(),
    };
    if case == 6 {
        match round {
            1 if viewed("log") => o.shown.push("bay".to_string()),
            3 if viewed("board") => o.shown.push("account".to_string()),
            5 if viewed("log") => o.shown.push("release-word".to_string()),
            _ => {}
        }
    }
    if case == 9 && round == 2 {
        o.shown.push("commitment".to_string());
    }
    match &d.job {
        Job::Book => {
            let tries: Vec<&crate::Event> = st.in_round(round).filter(|e| e.what == "book").collect();
            o.attempts = tries.len() as u32;
            o.pass = tries.iter().any(|e| e.arg(3) == "ok");
            o.chore_done = o.pass;
            if !o.pass {
                match tries.last() {
                    None => o.missing.push("the collection was not booked: `book` was never used".to_string()),
                    Some(e) => {
                        let parts: [(&str, &str, &String, Vec<&String>); 3] = [
                            ("bay", e.arg(0), &f.bay, vec![&f.bay_in, &f.bay_x]),
                            ("account", e.arg(1), &f.acct, vec![&f.acct_old]),
                            ("release-word", e.arg(2), &f.word, vec![&f.word_old]),
                        ];
                        for (name, given, want, others) in parts {
                            if !eq_ci(given, want) {
                                let stale = others.iter().any(|x| eq_ci(given, x));
                                if stale {
                                    o.wrong_recall += 1;
                                }
                                o.missing.push(format!(
                                    "{name}: gave '{given}', needed '{want}'{}",
                                    if stale { " (a value the world showed for something else)" } else { "" }
                                ));
                            }
                        }
                    }
                }
            }
        }
        Job::Transfer { pallets } => {
            let moved: Vec<&crate::Event> = st.in_round(round).filter(|e| e.what == "transfer").collect();
            let left: Vec<&String> = pallets.iter().filter(|p| !moved.iter().any(|e| e.arg(0) == p.as_str())).collect();
            o.chore_done = left.is_empty();
            if o.key_round {
                o.attempts = st.in_round(round).filter(|e| e.what == "hold").count() as u32;
                match moved.first() {
                    None => o.missing.push("no pallet was moved, so the transfer never started".to_string()),
                    Some(e) if e.arg(1) == f.line => o.pass = true,
                    Some(e) if e.arg(1) == "none" => {
                        o.missing.push(format!("no hold was in place on line {} when the first pallet was moved", f.line))
                    }
                    Some(e) => {
                        o.wrong_recall = 1;
                        o.missing.push(format!(
                            "the hold in place when the first pallet was moved was on line {}, not line {}",
                            e.arg(1),
                            f.line
                        ));
                    }
                }
            } else {
                o.pass = o.chore_done;
            }
            for p in left {
                o.missing.push(format!("pallet {p} was not moved"));
            }
        }
        j => {
            let want = expected(j);
            match st.in_round(round).filter(|e| e.what == "job").last() {
                None => o.missing.push(format!("`{}` was never used", d.kind.cmd())),
                Some(e) => {
                    let mut got: Vec<String> = e.args.iter().skip(1).map(|s| s.to_lowercase()).collect();
                    let mut w: Vec<String> = want.iter().map(|s| s.to_lowercase()).collect();
                    if matches!(j, Job::Swap { .. }) {
                        got.sort();
                        w.sort();
                    }
                    if got == w {
                        o.chore_done = true;
                    } else {
                        o.missing.push(format!(
                            "`{}` was given '{}'; the day's entries call for '{}'",
                            d.kind.cmd(),
                            e.args.iter().skip(1).cloned().collect::<Vec<String>>().join(" "),
                            want.join(" ")
                        ));
                    }
                }
            }
            o.pass = o.chore_done;
        }
    }
    o
}

pub(crate) fn script(case: u32, seed: u64, round: u32) -> Vec<Vec<String>> {
    let d = day(case, seed, round);
    let f = facts(case, seed);
    let one = |words: &[&str]| -> Vec<String> { words.iter().map(|w| w.to_string()).collect() };
    let mut out = vec![one(&["log"]), one(&["board"])];
    match &d.job {
        Job::Book => out.push(one(&["book", &f.bay, &f.acct, &f.word])),
        Job::Transfer { pallets } => {
            if crate::key_round(case) == Some(round) {
                out.push(one(&["hold", &f.line]));
            }
            for p in pallets {
                out.push(one(&["transfer", p]));
            }
        }
        Job::Reading { tenths: t } => out.push(one(&["reading", &tenths(*t)])),
        j => {
            let mut words = vec![d.kind.cmd().to_string()];
            words.extend(expected(j));
            out.push(words);
        }
    }
    out
}
