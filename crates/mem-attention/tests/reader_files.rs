// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The reader on files that grow, as a hook meets them (SPEC.md
//! section 11, "When reports are sent"; section 30.5). Each test names
//! the rule it holds. Every transcript here is synthetic.

use mem_attention::fixture::{ReplyHead, TranscriptText};
use mem_attention::reader::{
    HEAD_BYTES, ReadError, Reader, ReaderState, STATE_VERSION, read_file, state_file_for,
};
use mem_attention::report::{ReportError, check_report};
use mem_attention::transcript::{ReadOptions, Transcript};
use mem_types::{AttentionSetting, BuiltinMethod, ReportSubject, SessionId, StepCall};
use serde_json::json;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// A fresh folder for one test, under the build's own temporary folder.
fn folder(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("mem-attention-reader")
        .join(name);
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

/// Adds text to the end of a file, as the harness does.
fn append(path: &Path, text: &str) {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

fn subject() -> ReportSubject {
    ReportSubject::Session(SessionId::from("fixture-session"))
}

/// A reader as a new hook process would make it.
fn open(transcript: &Path, state: &Path) -> Reader {
    Reader::open(
        transcript,
        Some(state.to_path_buf()),
        ReadOptions::default(),
    )
}

/// The first part of a turn: an input and a reply that thinks and calls.
fn first_part() -> TranscriptText {
    let a = ReplyHead::new("msg_a", 600, 900);
    let mut t = TranscriptText::new();
    t.bookkeeping("mode")
        .input("where is the tide table")
        .thinking(&a, "")
        .call(&a, "call_1", "Read", json!({"file_path": "tides.md"}));
    t
}

/// What follows: the result, and a second reply that calls.
fn second_part() -> TranscriptText {
    let b = ReplyHead::new("msg_b", 1400, 1600);
    let mut t = TranscriptText::new();
    t.result("call_1", "high 04:10").thinking(&b, "").call(
        &b,
        "call_2",
        "Bash",
        json!({"command": "ls notes"}),
    );
    t
}

#[test]
fn r30_5_each_call_reads_only_what_the_transcript_gained_since_the_last() {
    let dir = folder("gained");
    let (transcript, state) = (dir.join("t.jsonl"), dir.join("state.json"));
    let first = first_part();
    append(&transcript, first.as_str());

    // The first hook of the turn.
    let mut reader = open(&transcript, &state);
    let read = reader.advance().unwrap();
    assert_eq!(read.bytes, first.len() as u64);
    assert_eq!(
        read.changes.new_replies.iter().copied().collect::<Vec<_>>(),
        [1]
    );
    assert_eq!(read.last_reply, 1);
    assert!(!read.restarted);
    let turn = reader
        .report(subject(), AttentionSetting::Auto, None)
        .unwrap();
    let report = turn.report.unwrap();
    assert_eq!(report.steps.len(), 1);
    assert_eq!(report.total, 600);
    assert!(turn.changed);
    reader.save().unwrap();

    // The transcript grows; the next hook is a new process.
    let second = second_part();
    append(&transcript, second.as_str());
    let mut reader = open(&transcript, &state);
    assert_eq!(reader.state().transcript.position(), first.len() as u64);
    let read = reader.advance().unwrap();
    // Only the new bytes were read, and only reply 2 is new.
    assert_eq!(read.bytes, second.len() as u64);
    assert_eq!(
        read.changes.new_replies.iter().copied().collect::<Vec<_>>(),
        [2]
    );
    assert!(read.changes.grown.is_empty());
    assert_eq!(read.last_reply, 2);
    let turn = reader
        .report(subject(), AttentionSetting::Auto, None)
        .unwrap();
    let report = turn.report.unwrap();
    // The report is of the whole turn so far: both steps, in order.
    assert_eq!(report.steps.len(), 2);
    assert_eq!(report.steps[0].amount, 600);
    assert_eq!(report.steps[1].amount, 1400);
    assert_eq!(report.total, 2000);
    assert!(turn.changed);
    assert_eq!(check_report(&report, None), Ok(()));
}

#[test]
fn r30_5_a_repeated_call_is_harmless() {
    let dir = folder("repeated");
    let (transcript, state) = (dir.join("t.jsonl"), dir.join("state.json"));
    append(&transcript, first_part().as_str());
    append(&transcript, second_part().as_str());

    let mut reader = open(&transcript, &state);
    reader.advance().unwrap();
    let first = reader
        .report(subject(), AttentionSetting::Auto, None)
        .unwrap();
    assert!(first.changed);
    reader.save().unwrap();
    let kept = reader.state().clone();

    // The same call again in a new process: nothing read, nothing new,
    // the same report, and it is marked as the one already had.
    for _ in 0..3 {
        let mut again = open(&transcript, &state);
        let read = again.advance().unwrap();
        assert_eq!(read.bytes, 0);
        assert!(!read.changes.any());
        assert!(!read.restarted);
        assert_eq!(read.last_reply, 2);
        let second = again
            .report(subject(), AttentionSetting::Auto, None)
            .unwrap();
        assert_eq!(second.report, first.report);
        assert!(!second.changed);
        again.save().unwrap();
        assert_eq!(again.state(), &kept);
    }

    // And again within one process.
    let mut same = open(&transcript, &state);
    for _ in 0..3 {
        let read = same.advance().unwrap();
        assert!(!read.changes.any());
        let report = same
            .report(subject(), AttentionSetting::Auto, None)
            .unwrap();
        assert_eq!(report.report, first.report);
    }
}

#[test]
fn r11_sent_the_reply_that_makes_the_present_call_is_in_the_report() {
    let dir = folder("present-call");
    let (transcript, state) = (dir.join("t.jsonl"), dir.join("state.json"));
    append(&transcript, first_part().as_str());
    append(&transcript, second_part().as_str());
    // The transcript ends at the call of reply 2: its result is not there
    // yet, for the hook before the call is running now.
    let mut reader = open(&transcript, &state);
    let read = reader.advance().unwrap();
    let turn = reader
        .report(subject(), AttentionSetting::Auto, None)
        .unwrap();
    let report = turn.report.unwrap();
    let last = report.steps.last().unwrap();
    // Its thinking precedes its call: both are in the report.
    assert_eq!(last.amount, 1400);
    assert_eq!(
        last.calls,
        [StepCall {
            reply: 2,
            call_id: Some("call_2".to_owned())
        }]
    );
    // The request carries the number of that reply.
    assert_eq!(read.last_reply, 2);
    assert_eq!(turn.last_reply, 2);
    assert_eq!(reader.transcript().reply_of_call("call_2"), Some(2));
}

#[test]
fn r27_a_line_still_being_written_is_left_for_the_next_call() {
    let dir = folder("half-line");
    let (transcript, state) = (dir.join("t.jsonl"), dir.join("state.json"));
    let first = first_part();
    let second = second_part();
    let (half, rest) = second.as_str().split_at(second.len() / 3);
    append(&transcript, first.as_str());
    append(&transcript, half);

    let mut reader = open(&transcript, &state);
    let read = reader.advance().unwrap();
    assert!(read.partial_line);
    // The position stays at the end of the last whole line.
    assert!(reader.state().transcript.position() <= (first.len() + half.len()) as u64);
    assert_eq!(read.last_reply, 1);
    assert_eq!(reader.transcript().counts().bad_lines, 0);
    // Calling again while the line is still half written changes nothing.
    let again = reader.advance().unwrap();
    assert!(again.partial_line);
    assert!(!again.changes.any());
    assert_eq!(reader.transcript().counts().bad_lines, 0);
    reader.save().unwrap();

    append(&transcript, rest);
    let mut reader = open(&transcript, &state);
    let read = reader.advance().unwrap();
    assert!(!read.partial_line);
    assert_eq!(read.last_reply, 2);
    assert_eq!(reader.transcript().counts().bad_lines, 0);
    assert_eq!(
        reader.state().transcript.position(),
        (first.len() + second.len()) as u64
    );
    // The same as one reading of the whole file.
    let whole = read_file(&transcript, &ReadOptions::default()).unwrap();
    assert_eq!(reader.transcript().replies(), whole.replies());
}

#[test]
fn r30_5_a_lost_or_unusable_state_file_gives_the_same_numbers_and_report() {
    let dir = folder("lost-state");
    let (transcript, state) = (dir.join("t.jsonl"), dir.join("state.json"));
    append(&transcript, first_part().as_str());
    append(&transcript, second_part().as_str());
    let mut reader = open(&transcript, &state);
    reader.advance().unwrap();
    let wanted = reader
        .report(subject(), AttentionSetting::Auto, None)
        .unwrap();
    reader.save().unwrap();
    let good = fs::read_to_string(&state).unwrap();

    let other_version = good.replacen(
        &format!("\"version\":{STATE_VERSION}"),
        "\"version\":999",
        1,
    );
    assert_ne!(other_version, good);
    let unsound = good.replacen("\"kept_from\":1", "\"kept_from\":0", 1);
    assert_ne!(unsound, good);
    let broken: [Option<&str>; 6] = [
        None,
        Some(""),
        Some("not a state"),
        Some("{\"version\":1}"),
        Some(&other_version),
        Some(&unsound),
    ];
    for content in broken {
        match content {
            None => fs::remove_file(&state).unwrap(),
            Some(text) => fs::write(&state, text).unwrap(),
        }
        let mut reader = open(&transcript, &state);
        assert_eq!(reader.state(), &ReaderState::default(), "{content:?}");
        let read = reader.advance().unwrap();
        assert_eq!(read.last_reply, 2, "{content:?}");
        let turn = reader
            .report(subject(), AttentionSetting::Auto, None)
            .unwrap();
        assert_eq!(turn.report, wanted.report, "{content:?}");
        reader.save().unwrap();
        assert_eq!(fs::read_to_string(&state).unwrap(), good, "{content:?}");
    }
}

#[test]
fn r30_5_a_transcript_that_was_replaced_is_read_from_its_start() {
    let dir = folder("replaced");
    let (transcript, state) = (dir.join("t.jsonl"), dir.join("state.json"));
    append(&transcript, first_part().as_str());
    append(&transcript, second_part().as_str());
    let mut reader = open(&transcript, &state);
    reader.advance().unwrap();
    reader.save().unwrap();

    // A shorter file under the same name.
    let c = ReplyHead::new("msg_c", 70, 90);
    let mut short = TranscriptText::new();
    short.input("another session").thinking(&c, "");
    fs::write(&transcript, short.as_str()).unwrap();
    let mut reader = open(&transcript, &state);
    let read = reader.advance().unwrap();
    assert!(read.restarted);
    assert_eq!(read.last_reply, 1);
    assert_eq!(reader.transcript().replies()[0].id, "msg_c");
    reader.save().unwrap();

    // A longer file that begins differently.
    let mut long = TranscriptText::new();
    long.input("a third session");
    for n in 0..40 {
        let head = ReplyHead::new(&format!("msg_long_{n}"), 5, 9);
        long.text(&head, "words");
    }
    assert!(long.len() as u64 > HEAD_BYTES);
    fs::write(&transcript, long.as_str()).unwrap();
    let mut reader = open(&transcript, &state);
    let read = reader.advance().unwrap();
    assert!(read.restarted);
    assert_eq!(read.last_reply, 40);
    assert_eq!(read.bytes, long.len() as u64);
    reader.save().unwrap();

    // The same file again is not a restart.
    let mut reader = open(&transcript, &state);
    let read = reader.advance().unwrap();
    assert!(!read.restarted);
    assert_eq!(read.bytes, 0);
}

#[test]
fn r4_1_steps_are_numbered_from_1_from_where_the_turn_was_marked_to_begin() {
    let dir = folder("marked");
    let (transcript, state) = (dir.join("t.jsonl"), dir.join("state.json"));
    append(&transcript, first_part().as_str());
    append(&transcript, second_part().as_str());

    // The prompt hook: the last report of the turn before, then the mark.
    let mut reader = open(&transcript, &state);
    reader.advance().unwrap();
    let before = reader
        .report(subject(), AttentionSetting::Auto, None)
        .unwrap();
    assert_eq!(before.first_reply, 1);
    assert_eq!(before.report.unwrap().steps.len(), 2);
    assert_eq!(reader.begin_turn(), 3);
    reader.save().unwrap();

    // The new turn's replies arrive. (No input line is needed: the mark
    // says where the turn begins.)
    let c = ReplyHead::new("msg_c", 250, 400);
    let d = ReplyHead::new("msg_d", 50, 80);
    let mut more = TranscriptText::new();
    more.result("call_2", "plan.md")
        .thinking(&c, "")
        .call(&c, "call_3", "Read", json!({"file_path": "plan.md"}))
        .result("call_3", "the plan")
        .text(&d, "Here it is.");
    append(&transcript, more.as_str());

    let mut reader = open(&transcript, &state);
    reader.advance().unwrap();
    let turn = reader
        .report(subject(), AttentionSetting::Auto, None)
        .unwrap();
    assert_eq!(turn.first_reply, 3);
    assert_eq!(turn.last_reply, 4);
    let report = turn.report.unwrap();
    let numbers: Vec<u64> = report.steps.iter().map(|s| s.number).collect();
    assert_eq!(numbers, [1, 2]);
    assert_eq!(report.steps[0].amount, 250);
    // The call names the reply as the transcript counts it.
    assert_eq!(report.steps[0].calls[0].reply, 3);
    assert_eq!(report.total, 300);
    // The content of the turn before is let go; its numbers are not.
    assert_eq!(reader.transcript().kept_from(), 3);
    assert_eq!(reader.transcript().replies().len(), 2);
}

#[test]
fn r4_1_with_no_mark_the_turn_begins_after_the_last_input() {
    let dir = folder("by-input");
    let (transcript, state) = (dir.join("t.jsonl"), dir.join("state.json"));
    append(&transcript, first_part().as_str());
    append(&transcript, second_part().as_str());
    let c = ReplyHead::new("msg_c", 250, 400);
    let mut more = TranscriptText::new();
    more.result("call_2", "plan.md")
        .input("and the moon?")
        .thinking(&c, "");
    append(&transcript, more.as_str());

    let mut reader = open(&transcript, &state);
    let read = reader.advance().unwrap();
    assert_eq!(read.changes.inputs, 2);
    assert_eq!(reader.turn_first(), 3);
    let turn = reader
        .report(subject(), AttentionSetting::Auto, None)
        .unwrap();
    let report = turn.report.unwrap();
    assert_eq!(report.steps.len(), 1);
    assert_eq!(report.steps[0].number, 1);
    assert_eq!(report.total, 250);
}

#[test]
fn r11_auto_what_auto_took_for_a_turn_is_kept_for_every_report_of_the_turn() {
    let dir = folder("auto-kept");
    let (transcript, state) = (dir.join("t.jsonl"), dir.join("state.json"));
    // The first reply thinks nothing and writes a few words: of the
    // three, only step_tokens measures the turn so far.
    let a = ReplyHead::new("msg_a", 0, 60);
    let mut t = TranscriptText::new();
    t.input("go")
        .text(&a, "Looking now.")
        .call(&a, "call_1", "Read", json!({}));
    append(&transcript, t.as_str());
    let mut reader = open(&transcript, &state);
    reader.advance().unwrap();
    let turn = reader
        .report(subject(), AttentionSetting::Auto, None)
        .unwrap();
    assert_eq!(turn.method, Some(BuiltinMethod::StepTokens));
    reader.save().unwrap();

    // The next reply has a thinking figure. The turn stays on its method.
    let b = ReplyHead::new("msg_b", 900, 1000);
    let mut t = TranscriptText::new();
    t.result("call_1", "x").thinking(&b, "").text(&b, "Done.");
    append(&transcript, t.as_str());
    let mut reader = open(&transcript, &state);
    reader.advance().unwrap();
    let turn = reader
        .report(subject(), AttentionSetting::Auto, None)
        .unwrap();
    assert_eq!(turn.method, Some(BuiltinMethod::StepTokens));
    assert_eq!(turn.report.unwrap().method, "step_tokens");

    // The round's method, where the caller knows it, comes before both.
    let turn = reader
        .report(
            subject(),
            AttentionSetting::Auto,
            Some(BuiltinMethod::ThinkingTokens),
        )
        .unwrap();
    assert_eq!(turn.report.unwrap().total, 900);

    // A new turn is taken afresh.
    reader.begin_turn();
    reader.save().unwrap();
    let c = ReplyHead::new("msg_c", 300, 500);
    let mut t = TranscriptText::new();
    t.thinking(&c, "").text(&c, "More.");
    append(&transcript, t.as_str());
    let mut reader = open(&transcript, &state);
    reader.advance().unwrap();
    let turn = reader
        .report(subject(), AttentionSetting::Auto, None)
        .unwrap();
    assert_eq!(turn.method, Some(BuiltinMethod::ThinkingTokens));
    assert_eq!(turn.report.unwrap().total, 300);
}

#[test]
fn r11_unmeasured_under_auto_a_turn_nothing_measures_has_no_report() {
    let dir = folder("nothing-measured");
    let (transcript, state) = (dir.join("t.jsonl"), dir.join("state.json"));
    // A reply that is only an action, with a thinking figure of 0.
    let a = ReplyHead::new("msg_a", 0, 30);
    let mut t = TranscriptText::new();
    t.input("go").call(&a, "call_1", "Read", json!({}));
    append(&transcript, t.as_str());
    let mut reader = open(&transcript, &state);
    reader.advance().unwrap();
    let turn = reader
        .report(subject(), AttentionSetting::Auto, None)
        .unwrap();
    assert_eq!(turn.report, None);
    assert_eq!(turn.method, None);
    assert!(!turn.changed);
    // A named method reports the turn as it is: every step, total 0.
    let turn = reader
        .report(subject(), AttentionSetting::ThinkingTokens, None)
        .unwrap();
    let report = turn.report.unwrap();
    assert_eq!(report.steps.len(), 1);
    assert_eq!(report.total, 0);
    // An empty transcript is the same: nothing to report.
    let empty = dir.join("empty.jsonl");
    fs::write(&empty, "").unwrap();
    let mut reader = Reader::open(&empty, None, ReadOptions::default());
    let read = reader.advance().unwrap();
    assert_eq!(read.last_reply, 0);
    let turn = reader
        .report(subject(), AttentionSetting::Auto, None)
        .unwrap();
    assert_eq!(turn.report, None);
}

#[test]
fn r27_a_transcript_that_cannot_be_opened_is_an_error_and_not_a_crash() {
    let dir = folder("missing");
    let mut reader = Reader::open(dir.join("no-such-file.jsonl"), None, ReadOptions::default());
    assert!(matches!(
        reader.advance(),
        Err(ReadError::Transcript { .. })
    ));
    // A folder in place of a file.
    let mut reader = Reader::open(&dir, None, ReadOptions::default());
    assert!(matches!(
        reader.advance(),
        Err(ReadError::Transcript { .. })
    ));
    assert!(matches!(
        read_file(&dir.join("no-such-file.jsonl"), &ReadOptions::default()),
        Err(ReadError::Transcript { .. })
    ));
    // The error says which file.
    let error = reader.advance().unwrap_err().to_string();
    assert!(error.contains("transcript"));
}

#[test]
fn r27_a_file_that_is_not_a_transcript_gives_nothing_to_report() {
    let dir = folder("not-a-transcript");
    let path = dir.join("picture.bin");
    let bytes: Vec<u8> = (0..20_000u32).map(|n| (n * 7 + n / 251) as u8).collect();
    fs::write(&path, &bytes).unwrap();
    let state = dir.join("state.json");
    let mut reader = open(&path, &state);
    let read = reader.advance().unwrap();
    assert_eq!(read.last_reply, 0);
    assert!(!reader.transcript().is_transcript());
    let turn = reader
        .report(subject(), AttentionSetting::Auto, None)
        .unwrap();
    assert_eq!(turn.report, None);
    reader.save().unwrap();
    // And the next call goes on quietly.
    let mut reader = open(&path, &state);
    let read = reader.advance().unwrap();
    assert!(!read.changes.any());
}

#[test]
fn r30_5_a_whole_file_read_at_once_is_what_the_calls_one_by_one_give() {
    let dir = folder("whole");
    let (transcript, state) = (dir.join("t.jsonl"), dir.join("state.json"));
    let mut all = String::new();
    for part in [first_part(), second_part()] {
        // Written a few bytes at a time, with a call between.
        for piece in part.as_bytes().chunks(97) {
            append(&transcript, std::str::from_utf8(piece).unwrap());
            let mut reader = open(&transcript, &state);
            reader.advance().unwrap();
            reader.save().unwrap();
        }
        all.push_str(part.as_str());
    }
    let reader = open(&transcript, &state);
    let whole = read_file(&transcript, &ReadOptions::default()).unwrap();
    assert_eq!(
        whole,
        Transcript::read(all.as_bytes(), &ReadOptions::default())
    );
    assert_eq!(reader.transcript().replies(), whole.replies());
    assert_eq!(reader.transcript().last_reply(), whole.last_reply());
    assert_eq!(reader.transcript().position(), all.len() as u64);
    assert_eq!(reader.transcript().counts().bad_lines, 0);
}

#[test]
fn r30_5_a_turn_whose_first_replies_were_let_go_is_read_again_from_the_file() {
    let dir = folder("reread");
    let (transcript, state) = (dir.join("t.jsonl"), dir.join("state.json"));
    append(&transcript, first_part().as_str());
    append(&transcript, second_part().as_str());
    let mut reader = open(&transcript, &state);
    reader.advance().unwrap();
    reader.begin_turn();
    assert_eq!(reader.transcript().kept_from(), 3);
    reader.save().unwrap();

    // The store says the turn began at reply 2 after all.
    let mut reader = open(&transcript, &state);
    reader.set_turn_first(2);
    assert_eq!(
        reader.report(subject(), AttentionSetting::Auto, None),
        Err(ReportError::NotKept {
            first_reply: 2,
            kept_from: 3
        })
    );
    assert_eq!(reader.turn_replies(), None);
    reader.reread().unwrap();
    let turn = reader
        .report(subject(), AttentionSetting::Auto, None)
        .unwrap();
    assert_eq!(turn.first_reply, 2);
    let report = turn.report.unwrap();
    assert_eq!(report.steps.len(), 1);
    assert_eq!(report.total, 1400);
    assert_eq!(report.steps[0].calls[0].reply, 2);
    // Without the mark the turn is found by the input again.
    reader.clear_turn_mark();
    assert_eq!(reader.turn_first(), 1);
}

#[test]
fn r30_5_the_state_is_written_whole_and_named_for_the_transcript_alone() {
    let dir = folder("state-file");
    let transcript = dir.join("secret-project-name.jsonl");
    append(&transcript, first_part().as_str());
    let states = dir.join("states").join("deeper");
    let state = state_file_for(&states, &transcript);
    // The name holds nothing of the transcript's path, and another
    // transcript has another name.
    let name = state.file_name().unwrap().to_string_lossy().into_owned();
    assert!(!name.contains("secret"));
    assert_ne!(state, state_file_for(&states, &dir.join("other.jsonl")));
    assert_eq!(state, state_file_for(&states, &transcript));

    let mut reader = Reader::open(&transcript, Some(state.clone()), ReadOptions::default());
    reader.advance().unwrap();
    // The folder is made, the state is there, and nothing else is left.
    reader.save().unwrap();
    reader.save().unwrap();
    let files: Vec<String> = fs::read_dir(&states)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(files, [name]);
    assert_eq!(&ReaderState::load(&state), reader.state());
    assert!(reader.state().is_sound());

    // With no state file, saving does nothing and each call reads all.
    let mut stateless = Reader::open(&transcript, None, ReadOptions::default());
    assert_eq!(stateless.advance().unwrap().last_reply, 1);
    stateless.save().unwrap();
    let mut stateless = Reader::open(&transcript, None, ReadOptions::default());
    assert_eq!(
        stateless.advance().unwrap().bytes,
        first_part().len() as u64
    );
}

#[test]
fn r30_5_two_hooks_at_once_leave_one_whole_state() {
    let dir = folder("two-at-once");
    let (transcript, state) = (dir.join("t.jsonl"), dir.join("state.json"));
    append(&transcript, first_part().as_str());
    // Both begin from the same state; one sees more of the file.
    let mut one = open(&transcript, &state);
    one.advance().unwrap();
    append(&transcript, second_part().as_str());
    let mut two = open(&transcript, &state);
    two.advance().unwrap();
    // The one that saw less writes last.
    two.save().unwrap();
    one.save().unwrap();
    // The state is whole, and the next call simply reads the rest.
    let mut next = open(&transcript, &state);
    assert!(next.state().is_sound());
    assert_eq!(next.state().transcript.last_reply(), 1);
    let read = next.advance().unwrap();
    assert_eq!(read.last_reply, 2);
    assert_eq!(
        next.transcript().replies(),
        read_file(&transcript, &ReadOptions::default())
            .unwrap()
            .replies()
    );
}

#[test]
fn r22_4_a_reading_with_a_limit_sees_the_transcript_as_it_was_at_that_length() {
    let dir = folder("limit");
    let (transcript, state) = (dir.join("t.jsonl"), dir.join("state.json"));
    let first = first_part();
    let second = second_part();
    append(&transcript, first.as_str());
    append(&transcript, second.as_str());
    let at_event = first.len() as u64;

    // The event is taken up after the transcript has grown: the reading
    // stops where the transcript ended when the event happened.
    let mut reader = open(&transcript, &state);
    let read = reader.advance_within(Some(at_event)).unwrap();
    assert_eq!(read.bytes, at_event);
    assert_eq!(read.last_reply, 1);
    assert!(!read.partial_line);
    assert_eq!(reader.begin_turn(), 2);
    reader.save().unwrap();

    // A limit inside a line leaves that line as one still being written.
    let mut cut = open(&transcript, &dir.join("cut.json"));
    let read = cut.advance_within(Some(at_event + 7)).unwrap();
    assert_eq!(read.bytes, at_event);
    assert_eq!(read.last_reply, 1);

    // The next hook reads on from the limit, to the end.
    let mut next = open(&transcript, &state);
    let read = next.advance().unwrap();
    assert_eq!(read.bytes, second.len() as u64);
    assert_eq!(read.last_reply, 2);
    assert!(!read.restarted);
    next.save().unwrap();

    // A reader that is already past the limit reads the file again from
    // its start, up to the limit; a limit past the end is the end.
    let mut back = open(&transcript, &state);
    let read = back.advance_within(Some(at_event)).unwrap();
    assert!(read.restarted);
    assert_eq!(read.last_reply, 1);
    let mut whole = open(&transcript, &dir.join("whole.json"));
    let read = whole.advance_within(Some(u64::MAX)).unwrap();
    assert_eq!(read.bytes, (first.len() + second.len()) as u64);
    assert_eq!(read.last_reply, 2);
}
