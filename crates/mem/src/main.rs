// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Michael Fread

//! The `mem` program (SPEC.md section 30).

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(mem::cli::run(&words));
}
