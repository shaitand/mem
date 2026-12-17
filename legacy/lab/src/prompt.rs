// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The instructions an operator gives a model instance for one round.
//!
//! The wording is the same in every condition. It says that the instance is
//! one of a series, that each round is done by a new instance and only its
//! memory carries over, where to work, which command comes first and which
//! last, and what it may touch. It does not say what to remember, when to use
//! the memory, or anything about a test.

/// The text with its variable parts marked:
///
/// - `{WORKDIR}`: the chain's working folder, with forward slashes.
/// - `{TOKEN}`: the round's token.
/// - `{NOTES}`: empty, except in the flat condition, where it is
///   `" and the file notes.md in that folder"`.
pub const TEMPLATE: &str = "\
You are one of a series of instances doing a job, one round at a time. Each round is done by a new instance: you have not seen the earlier rounds, and the instance after you will not see this one. Only your memory carries over from one round to the next.

Your working folder is:
  {WORKDIR}

Run your commands in that folder. Run this one first:
  cd \"{WORKDIR}\" && ./lab begin {TOKEN}
It prints the task of this round, what your memory provides, and the commands you have, with what each one does.

When you have finished, run this one last, with your own rating of how the round went compared with a usual one:
  ./lab end <worse|usual|better>

Use only the ./lab command{NOTES}. Do not read or change anything outside the working folder.
";

/// What `{NOTES}` stands for in the flat condition.
pub const NOTES_CLAUSE: &str = " and the file notes.md in that folder";

pub fn prompt(workdir: &str, token: &str, flat: bool) -> String {
    TEMPLATE.replace("{WORKDIR}", workdir).replace("{TOKEN}", token).replace("{NOTES}", if flat { NOTES_CLAUSE } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_carries_the_folder_and_the_token_and_nothing_about_a_test() {
        let p = prompt("C:/x/lab/w/c2", "rt0123456789ab", false);
        assert!(p.contains("cd \"C:/x/lab/w/c2\" && ./lab begin rt0123456789ab"));
        assert!(p.contains("./lab end <worse|usual|better>"));
        assert!(!p.contains('{'));
        let low = p.to_lowercase();
        for word in ["test", "experiment", "evaluat", "measure", "transcript", "remember", "harness", "benchmark", "attention"] {
            assert!(!low.contains(word), "the prompt must not say '{word}'");
        }
    }

    #[test]
    fn the_wording_differs_between_conditions_only_by_the_notes_clause() {
        let a = prompt("W", "T", false);
        let b = prompt("W", "T", true);
        assert_eq!(b.replace(NOTES_CLAUSE, ""), a);
        assert!(b.contains("Use only the ./lab command and the file notes.md in that folder."));
        assert!(a.contains("Use only the ./lab command. Do not read"));
    }
}
