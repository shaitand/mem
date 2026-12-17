// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! `lab`: see `labkit::cli::USAGE`.

use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let ctx = labkit::chain::Ctx::from_env();
    let out = labkit::cli::run(&ctx, &args);
    // What a model's command prints goes to standard output whatever its
    // status; an operator's failure goes to standard error.
    let model = args.first().map(|a| a == "model").unwrap_or(false);
    if out.code == 0 || model {
        let _ = std::io::stdout().write_all(out.text.as_bytes());
    } else {
        let _ = std::io::stderr().write_all(out.text.as_bytes());
    }
    std::process::exit(out.code);
}
