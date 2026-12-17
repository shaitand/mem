# Attention-drain memory: rules v4

This file states every rule once. It is what the engine and the test harness are built from. Where it differs from `attention-drain-memory-design.md`, this file wins. That file remains the record of how the rules were arrived at.

v4 follows a third check of v3 (25 findings upheld in whole or in part) and the designer's decision that attention is measured, not assigned. Section 17 lists what changed and why.

Weights no longer come from labels and fixed gains. They come from the thinking a real model spends on an item, as `live-test.md` section 9 states. That section is folded in here; if the two still differ, it wins. The values left in section 14 are chosen, not measured.

The live test says "element" for an item and "round" for a period of one turn.

## 1. Principles

1. **Attention, not access.** Showing an item never strengthens it. Only the thought the model spends on it counts.
2. **Attention is value, regardless of sign.** Thought spent on an item adds weight to it whether the outcome was good or bad. Sign is stored separately.
3. **Any response releases the occasion.** Attention is measured afterwards. It never holds an item open.
4. **Procedures are considered, not enforced.** Who wrote an item changes nothing. Nothing is blocked, delayed or approved, and there is no person in the loop anywhere. Where an action is observed, it is only observed.
5. **Time and rarity change no weight.** Time only ends a rest, a lease or a cooling-off, expires a trace, and decides which deep items the idle pass looks at first. An item whose cue never fires again is not moved toward pruning, beyond the one idle nudge owed for a cooling off that had already happened.
6. **Fade is an undo.** The fade tool takes back whatever attention added to one item during the recent window, and nothing more. It exists so that a better choice for the same circumstances comes before the item, not to erase the item.
7. **Attention is measured, and kept apart from actions.** Attention is the thinking a real model spends on an item. A response is an action: it releases, rests, leases or resolves, and carries no weight of its own. The model decides what to think about, look up, write and fade; nothing here assigns it.

## 2. Clock and units

- **Turn:** one user prompt and the model's work on it. In a long run, each further `T_CALLS` tool calls start a new turn. Identified by `prompt_id` and a segment number.
- **Step:** one message from the model within a turn.
- **Session:** one run of the harness from start to exit.
- **Period:** `N_PERIOD` consecutive turns, counted across sessions. The only clock. Every "recent", "last" and "per" below is counted in turns, periods or occasions, never in wall time. In the live test a round is one turn and one period.
- **Period close** happens after the period's last turn has ended and before anything is surfaced for the next turn: the rating, then the updates of section 7. The rating is asked at the end of the period's last turn. If it is not given, `r` is missing: it acts as 0 and the period is left out of `q` and `base`.
- **Context of a turn:** the set of cues that have matched so far in the turn, for any item.
- **Occasion:** the first showing of one item within one turn. A step that operates on a live item (section 5) which has no occasion in the turn, and is not shown at that step's tool point, also opens one at that step: the model reached the item itself. An occasion is **released** at the first response: the item is not presented again in that turn. It is **closed** at the end of the turn: the turn's thinking is attributed (section 5) and section 6 is applied. One record is written per occasion (section 13). Writing a new item is not an occasion of it.
- **Showing kind:** `cued` (a cue the item is tied to matched), `fetched` (the model reached it itself), or `recent` (shown only because it is recent).
- Within a turn, every occasion's own update (section 6) is applied before any rescue pull.

## 3. Items

| Field | Applies to | Meaning |
|---|---|---|
| `kind` | all | `fact`, `commitment`, `procedure`, `caution`. Every rule that names procedures applies to cautions too |
| `gist`, `body` | all | `gist` is the one line that is surfaced; `body` is loaded on request |
| `cues[]` | all | The item's own cues, given when it is written. See below |
| `ties{}` | all | Relational strength between the item and a cue: one weight per cue, 0 upward, with no cap. Each own cue starts at `T0`. A tie to a cue that is not one of the item's own starts at 0 when attention first adds to it. See section 4 |
| `when`, `do`, `why` | procedure, caution | Situation, action, and the outcome it serves. `why` is one line. `when` is kept for the record and for the model; no rule reads it |
| `check` | procedure, caution; optional | One observation that tells whether `do` was carried out: `tool_called(name)`, `path_touched(glob)`, `command_ran(regex)` or `file_contains(glob, regex)`, with `expect` = `seen` or `not_seen`. Observed only |
| `topic` | all | Neighbourhood key. May be empty |
| `sources[]`, `prev` | all | Ids of the items this one was derived from; the version it supersedes, if any. `prev` is kept for the record and for the model; no rule reads it |
| `strength` | all | Real, 0 upward, with no cap. Starts at `S0`. A running total of the attention the item has earned, in rounds' worth of thought (section 7) |
| `prune_weight` | all | The item's weight toward the pruning node. Real, 0 upward, starts at 0. The item is pruned when it reaches the threshold of section 10. Being passed over raises it; attention lowers it, not below 0 |
| `period_base` | all | `prune_weight` when the item was last settled (section 8). Starts at the item's starting `prune_weight` |
| `away`, `gain`, and one per tie | all | Each is a moving average with its own count (section 8): recent falls in `prune_weight`, recent gains in `strength`, recent gains in each tie |
| `before_window` | all | `last_attended` and `recent_from` as they stood before the attention that the averages now hold. Empty while the averages are empty (section 8) |
| `v_for`, `v_against` | all | Counters, start at 0 |
| `salience` | procedure, caution | 0, 1 or 2. Starts at 0 |
| `sal_n`, `sal_seen[]` | procedure, caution | The count of cued occasions since salience last changed, and miss or not for the last `SAL_WIN` of them |
| `state` | all | `active`, `leased`, `standing`, `resolved`, `superseded`, `pruned`. The first three are **live** |
| `lease_until`, `lease_cue` | all | When a lease ends: a period number, and optionally a cue |
| `rest_until`, `rest_gap` | all | A rest (section 5): the turn at which it ends at the latest, and whether a turn has passed in which none of the item's cues matched |
| `form` | all | `full`, `gist` or `stub`. Starts `full` and only moves forward (section 10) |
| `unanswered`, `miss_run` | all | Consecutive cued occasions that were not attended, and how many of those were misses |
| `insistent` | all | Set when a cued occasion ends with no response, was not attended, and `complied` is not `yes`. Cleared by any response, by an occasion with `complied` `yes`, and by a fade call |
| `flagged`, `cooled_n` | all | Set by cooling off (section 6); read by the idle pass |
| `last_note` | all | The last non-empty note given with a response. A response with no note leaves it unchanged |
| `created`, `last_attended`, `last_reviewed` | all | Periods of creation, of the last attended occasion, and of the last idle-pass review. `created` stands in where the others are empty |
| `recent_from` | all | Period of creation, or of the last attended occasion whose showing kind was not `recent`. Group 5 reads this (section 9) |
| `last_shown`, `last_slow` | all | Turn of the last showing, empty until the item is first shown; period of the last showing in group 4 or 5 (section 9). `last_shown` is read by "already shown this turn" and by the order (section 9) |
| `checked_weight` | all | `prune_weight` when stage D last processed the item. Starts at the item's starting `prune_weight` |

Nothing records who wrote an item.

**Cues.** Keyword: matched without regard to case against the user's prompt text. Path glob: against any path written in the prompt and against the path argument of each file tool call. Tool name: against the name of each tool call. Time (commitments only): a period number; the cue passes at the start of that period.

**Neighbours** of an item are the other live items with the same non-empty `topic`.

**Versions.** `revise`, and a rewrite by the idle pass, make a new `active` item with its own id and `prev` set. It inherits every numeric field, the ties, `form`, and the cues unless the revision replaces them; `v_for`, `v_against`, `unanswered` and `miss_run` start at 0; `flagged`, `insistent` and `last_note` are inherited. The old version becomes `superseded` and is kept. The old version's occasions of the current period, the revising one included, and the attention measured on them, count as the new version's at the period close (sections 7 and 8). The new version counts as already shown in the turn it is made.

## 4. Ties to context

A tie says how strongly an item belongs to a circumstance. It decides which of several items that answer the same cue comes first.

- An item is a candidate on a cue when its tie to that cue is at least `T0`. Its own cues start there. A fetched item becomes a candidate on a cue once its gains there reach `T0`; whether one use is enough depends on how much thought it was given and on the value.
- Attention strengthens ties (section 7): to the cue that brought the item up; and, for a `fetched` item, to every cue in the turn's context at that moment. This is how an item that proved useful in a circumstance comes to be offered in it.
- Showing alone, and a response given with no measured thought, change no tie.
- Ties never weaken with time. Only the fade tool lowers one.

## 5. Attention, `complied` and responses

**Attention** is thinking spent on an item, counted in thinking tokens. The harness measures it from the transcript; nothing assigns it by rule. Elapsed time and the number of memory operations on the item are recorded beside it (section 13) and are not folded into it.

- A step **operates on** an item when its action names the item in a memory command (a response, a body load, a revision, a new item that lists it in `sources[]`, a fade call), or contains one of the item's cues (for example a command that carries out the procedure the item describes).
- The thinking tokens of a step belong to the items it operates on, split equally. Only live items, and a trace shown this turn, take a part. Thinking in a step that operates on no item belongs to none: it was spent on the task.
- An occasion's attention is what belongs to its item from the steps of its turn. For an item first shown at a tool point this includes the step whose call carried the showing.
- An occasion is **attended** when its attention is above 0, and **not attended** otherwise. An item is attended in a period when one of its occasions in the period is.
- **Share.** For a period, `s` of an item is its attention divided by all the thinking tokens of the period: the fraction of the period's thought spent on it, between 0 and 1.

**Limit of the measurement.** The text of the thinking is not recorded. Thinking about an item in a step that does not operate on it is not counted. Being shown an item counts for nothing. This measure is expected to be the weakest part. A better one can replace it without changing anything else.

**`complied`** (procedures and cautions). The **governed action** is the first tool call, at or after the showing, that matches one of the item's path or tool cues. An item with no such cue has none. The `check` is observed from the governed action or the showing, whichever came first, to the end of the turn; for an item first matched at a tool point this includes the call that carried the showing.

| `complied` | Condition (first that applies) |
|---|---|
| `unknown` | The item has no `check`, or the response is `adapted` |
| `yes` | `expect = seen` and the observation was made; or `expect = not_seen`, a governed action occurred and the observation was not made |
| `no` | `expect = not_seen` and the observation was made; or `expect = seen`, a governed action occurred and the observation was not made |
| `unknown` | Anything else |

`complied` is an observation of what was done. It moves no weight.

**Miss (procedures and cautions).** An occasion is a miss when it was not attended and `complied` is `no`. Two exceptions, neither a miss:

- **Replacement.** Another procedure or caution with the same non-empty `topic`, shown on the same cue in the same turn, was attended.
- **Standing decline.** `declined` or `not_applicable` with a note that repeats `last_note`. Notes are compared after trimming, lower-casing and collapsing whitespace; an empty note is no note.

**Responses.** A response is an action. It has the effect below and no weight of its own: whatever thought went with it is measured as above.

| Response | Applies to | Effect |
|---|---|---|
| `note` | fact, caution | Released, with a rest |
| `used` | fact, caution | Released, with a rest |
| `later(cue or periods)` | all | `leased`. `lease_until` is the stated number of periods from now, default `LEASE`; `lease_cue` is the cue if one was given |
| `resolve` | commitment | `resolved` |
| `followed`, `adapted`, `declined`, `not_applicable` | procedure, caution | Released for this turn |
| `revise(text)` | all | A new version (section 3) |

- **Released for this turn:** the item is not presented again in this turn, re-presentations included. It is a candidate again on the next turn its cue matches.
- **Released, with a rest:** as above, and the item is not a candidate again until a turn has passed in which none of its cues matched, or `REST` further turns have passed, whichever is first.
- **No response** on a cued showing gives no rest and, unless the occasion was attended or `complied` is `yes`, sets `insistent`: next time, the item goes first within its group. Any response clears it, a bare one included. Ignoring makes an item more insistent; acknowledging quiets it.
- **A lease ends** at the start of period `lease_until`, or in the turn `lease_cue` matches. The item is then `active` and is shown when its cue next matches. A `standing` item that was leased is `active` when the lease ends.
- A response that does not apply to the item's kind is recorded as given and releases the occasion for this turn. It changes no state and gives no rest.

## 6. Updates when an occasion is closed

Applied at the end of the turn, in this order: the response's state change, then the table, then cooling off.

| Case (first that applies) | `prune_weight` | `unanswered` |
|---|---|---|
| Attended | no change here; what the attention adds is applied at the period close (section 7) | set to 0, with `miss_run` |
| Showing kind `recent` or `fetched`, or the item is `standing` or a trace | no change | no change |
| Not attended, with `complied` `yes` (done right, with no thought measured on it) | no change | no change |
| Not attended: the item was passed over | `+ s_mean / (1 + strength)` | `+ 1`, and `miss_run + 1` if a miss |

`s_mean` is the running mean of `s` over every attended item of every period closed so far: what a typical act of attention is worth. It is one number for the whole store. Until something has been attended it is 0, and being passed over adds nothing.

An attended occasion also sets `last_attended`, sets `recent_from` unless its showing kind is `recent`, and returns a `standing` item to `active`. If the item's `before_window` is empty, it first takes `last_attended` and `recent_from` as they stand.

**Rescue on return.** When an occasion is attended, and the item's topic, as it stood at the start of the turn, was last attended at least `RESCUE_QUIET` periods ago, the topic is rescued once in that turn: every live item of the topic not itself attended in that turn falls once by `E_PULSE`, not below 0. A topic's last attention is the latest `last_attended` among its items of any state. A topic in continuous use gives no pulls, and a topic never attended before is not a return. A pull is not attention to the item pulled. It is left out of `away`: the item's `period_base` is lowered by the amount it actually fell.

**Cooling off.** Only live items cool off. When `unanswered >= R_MAX`:

- For a procedure or caution with `salience < 2` and `miss_run > 0`: `salience + 1`, and both counters are set to 0. The item is made more noticeable before it is rested.
- Otherwise: `flagged` is set, `cooled_n + 1`, both counters are set to 0, and an `active` item becomes `leased` with `lease_until = now + LEASE`. A lease the model has just set is kept as given. The item returns by itself; the flag puts it at the front of the next idle pass.

## 7. Updates at period close

Applied in the order written.

**Rating.** The model is asked one question with no reason requested: was this period worse than usual, about usual, or better than usual. `r` is -1, 0 or +1. There is no warm-up.

**Surprise.** `q` is the share of the previous `RATE_WIN` rated periods that were given the same rating as this one (0 if there are none). `e` is 0 for "about usual", otherwise `1 - q`. An answer the rater gives nearly every time carries little weight.

**What attention adds.** For each item attended in the period, with `s` its share (section 5):

- `strength += s * (1 + e)`
- for each cue: `tie += s_c * (1 + e)`, where `s_c` is the part of `s` from the item's occasions tied to that cue (section 4). Where a period is one turn, `s_c` is `s`
- `prune_weight -= s * (1 + e)`, not below 0

There are no gain constants and no caps. Strength and ties are running totals of attention, in rounds' worth of thought. The rating has no separate effect on weight: it acts only through `e`.

`s_mean` then takes in the `s` of each item attended in the period. Every item is settled, and the amounts added to `strength` and to each tie enter their averages (section 8).

An item that left the live set during the period gets no update.

**Valence.** At most one count per item per period. A procedure counts if it was `followed` or `adapted` at least once in the period; a caution also if `used`; a fact or commitment counts if it was attended in the period. `r = +1` adds 1 to `v_for`; `r = -1` adds 1 to `v_against`.

An item is **marked** when `n = v_for + v_against >= V_MIN` and

`v_against / n - base > max(V_MARGIN, V_Z * sqrt(base * (1 - base) / n))`

where `base` is the share of worse-than-usual periods among all periods rated better or worse. A marked item is taken by stage B of the next idle pass. Nothing else happens to it, and its strength is unaffected. The sign of a rating reaches an item only this way; with fewer than `V_MIN` counted periods no mark is possible.

**Salience (procedures and cautions).** Each item counts its cued occasions since its salience last changed, by either route (`sal_n`, `sal_seen[]`). At a period close in which the item had a cued occasion:

- with at least `SAL_MIN` such occasions and a miss rate above `SAL_UP` over the last `SAL_WIN` of them, salience rises by 1 (at most 2);
- with at least `SAL_WIN` such occasions and a miss rate below `SAL_DOWN`, salience falls by 1.

| Salience | How the item is shown |
|---|---|
| 0 | Once, as the gist then `why` |
| 1 | While it has no response: once more with the result of the next tool call that matches one of its cues, as `why` then the gist |
| 2 | While it has no response: a second time, with the matching tool call after that, as the question "Does <do> serve <why> here?" |

Re-presentations are not new occasions, do not spend budget, and never delay or deny an action. A stub is re-presented by its gist.

## 8. Moving averages and the fade tool

Everything attention adds to an item is tracked so that it can be undone. No list of movements is kept: only movements enter a moving average.

**Tracked quantities.** For each item: the fall in `prune_weight` (`away`), the gain in `strength` (`gain`), and the gain in each tie. Each has a moving average `avg` and a count `n` of at most `X`.

**Entering a value.** At period close the amount section 7 added to `strength` enters `gain`, and the amount it added to each tie enters that tie's average. `away` is entered by settling. A value enters its average only if it is greater than 0:

- while `n < X`: `avg = (avg * n + value) / (n + 1)`, and `n + 1`;
- after that: `avg += (value - avg) / X`, and `n` stays at `X`.

Quiet periods enter nothing, and a quantity that did not move does not dilute its own average.

**Settling.** To settle an item: if `prune_weight` is above `period_base` by `t` and `away.n > 0`, `away.avg` is lowered by `t / away.n`, not below 0; if it is below, the difference is the value entered in `away`; then `period_base = prune_weight`. Every item is settled at each period close, after section 7. A drift toward pruning is therefore not undone twice, and the result of a fade call does not depend on which side of a period close it falls.

**Idle pass.** What attention adds in an idle pass (section 11) is applied at the end of the pass: its gains enter their averages at once as one value each, and the item is settled at once. An idle nudge is followed at once by settling the item.

**`mem_fade(id)`**, callable by the model on one live item:

1. The item's attention in the current period, up to and including the step of the call, is cancelled. It adds nothing to the item's `strength` or `prune_weight` at this period's close, and nothing to its ties to cues in the current turn's context. Its gains to ties with other cues are applied and entered as usual.
2. The item is settled.
3. `prune_weight += away.avg * away.n`
4. `strength -= gain.avg * gain.n`, not below 0
5. For each cue in the current turn's context that the item has a tie to: `tie -= avg * n` of that tie's average, not below `T0` for one of the item's own cues and not below 0 for any other
6. Every average used is reset to 0 with its count. The amounts are stored with the log entry. `period_base` is set to the new `prune_weight`.
7. `insistent` is cleared. If `before_window` is set, `last_attended` and `recent_from` are put back to it and it is emptied: the item is left no more recently attended than it was before the window.

The call is logged as exposure and opens no occasion. An occasion of the item in the turn of the call, opened before or after it, is released and recorded as usual. If no attention falls on it after the step of the call, it is neither attended nor passed over: section 6 makes no change for it, and it sets neither `last_attended` nor `insistent`. Attention after the step of the call counts as usual.

There is no clamp at the threshold: section 10 applies at the next idle pass as usual. Ties to cues outside the current context are left alone. Strength and `prune_weight` are not per circumstance and are undone as a whole. No other item is touched: a rescue pull already given stays, and the choice made in the faded item's place keeps the attention it earned and moves as usual.

After a call, `prune_weight` is not above its highest value since the previous call on the item (or since it was written), and strength and each tie used are not below their values at that point.

## 9. Surfacing during work

**Points.** At the **prompt point**, the start of a turn, keyword cues are tested against the prompt, time cues against the period, and path and tool cues against the prompt text. At a **tool point**, with the result of a tool call, path and tool cues are tested against that call. An item first matched at a tool point arrives one action late; that is accepted.

**Candidates.** A cue "matches an item" when it matched and the item's tie to it is at least `T0`. When several cues match an item at the same point, the one with the strongest tie is the cue that brought it up: it is used for the order and it is the one strengthened.

| Group | Condition |
|---|---|
| 1 | Commitment with a matching cue. On the turn its time cue passes it is a candidate whatever its `prune_weight`, and a lease or `standing` state ends. After that the time cue matches on the first turn of each period |
| 2 | Procedure or caution with a matching cue |
| 3 | Fact with a matching cue |
| 4 | **Slow return:** an item with a matching cue that is `standing`, or `active` with `prune_weight >= F_WORK * H`; and a pruned item's trace (section 10). At most one such showing per item per period. Its showing kind is `cued` |
| 5 | **Recent:** `recent_from` is within the last `NEAR` periods: the item was created, or attended on a showing that was not `recent`, that recently. At most one such showing per item per period |

Groups 1 to 3 and 5 need state `active` and `prune_weight < F_WORK * H`. Every group needs no rest in force. An item that already has an occasion this turn is not a candidate.

**Order.** By group. Within a group: first an `insistent` item; then an item that has never been shown (`last_shown` empty); then the item with the stronger tie to the matching cue; then the lower `prune_weight`; then the more recently attended; then the older. **Strength is never used here.**

Among items that answer the same circumstances, the one whose tie to them has earned more attention comes first, and when the budget is short it is shown instead. A new item gets one first showing even on a cue held by established items. After that, section 5 and its tie decide.

**Budget.** `K_PROMPT` items at the prompt point and `K_TOOL` further items later in the turn. A candidate that finds the budget used goes to a pending list, readable on request, and has no occasion from that match.

**Form.** A `full` or `gist` item is shown by its gist, with `why` for a procedure. A `stub` or a trace is shown by its gist alone.

## 10. The pruning threshold

`H` is the horizon. `uq = 1 / (1 + neighbours)`; a sole carrier of a topic has `uq = 1`.

| Condition | Result |
|---|---|
| `prune_weight < F_WORK * H` | Surfaces during work |
| `prune_weight >= F_WORK * H` | Out of work: slow returns and the idle pass only. Reversible |
| `prune_weight >= F_GIST * H * (1 + GAMMA * uq)` | `form = gist`: `body` is deleted. First loss that cannot be undone |
| `prune_weight >= F_STUB * H * (1 + GAMMA * uq)` | `form = stub`: `when`, `do`, `why` and `check` are deleted; the gist, cues, ties, topic and numbers are kept |
| `prune_weight >= H * (1 + GAMMA * uq)` | `pruned`: the stub is kept as a **trace** for `TRACE_LIFE` periods, then deleted |

The last three rows are applied only in stage D of the idle pass, and only when `prune_weight > checked_weight`: the item's own weight has risen since stage D last processed it. A change in `H` or `uq` alone never deletes anything.

**What raises `prune_weight`:** one of the item's own cued occasions in which it was passed over (section 6); the idle nudge for a flagged item (section 11); and the fade tool. Nothing else. An item that is never shown is not moved, beyond that one owed nudge.

**Traces and the evolved horizon.** A trace is offered as a slow return when one of its cues matches. If that occasion is attended, pruning it was a mistake: this is a **regret**. `H += H_UP`, and the item is restored as an `active` stub with `prune_weight` and `period_base` at `F_WORK * H` for the new `H`. What its attention adds is then applied at the period close as for any item, so it ends below the line and surfaces during work again. A trace that reaches `TRACE_LIFE` without a regret is deleted, and `H -= H_DOWN`. `H` moves for no other reason and stays within `[H_MIN, H_MAX]`. A cue that merely fires again is access, not a regret.

## 11. The idle pass

Runs when no task is active and at least `IDLE_EVERY` periods have closed since the last pass. It belongs to no period and no rating applies inside it. Budget `IDLE_B` items.

| Stage | Items | Share of budget |
|---|---|---|
| A | Flagged items, those that have cooled off most often first, then the strongest; then live commitments whose time cue has passed, oldest `last_reviewed` first | up to 1/3, rounded down |
| B | Marked items not taken in A | up to 1/6, rounded down |
| C | Every other live item, `standing` and `leased` included: half (and the odd place) by highest `strength * (now - max(last_attended, last_reviewed))`, half by oldest `last_reviewed` | the remainder |
| D | Apply section 10 | no budget; plain code |

Each review sets `last_reviewed`. A review may resolve, rewrite or merge the item, produce an insight or a link, or keep the item as a standing concern. These are actions and carry no weight. Attention in the pass is measured as in section 5, with the pass in place of the period: `s` is the item's share of the pass's thinking, and `e` is 0. `s_mean` is not changed by the pass.

| Case | Effect |
|---|---|
| Attended | Applied at the end of the pass: what attention adds (section 7) with that `s`; both counters 0; `last_attended = now`, after `before_window` is taken as in section 6; `flagged` cleared. A `standing` item returns to `active` unless this review keeps it standing |
| Kept as a standing concern (stage A only; not a commitment whose time cue has not passed) | State `standing`; `flagged`, `lease_until` and `lease_cue` cleared |
| Not attended, and the item is flagged and not `standing` | `prune_weight + A_IDLE / (1 + strength)`; `flagged` cleared. One nudge per cooling off |
| Not attended, any other item | Nothing changes |

The first two rows can both apply. Otherwise the first that applies.

An item is never moved toward pruning for having been picked. Time leads to a review; only being passed over when its own cue fired leads to a flag, and only a flag leads to a nudge.

**Stage B** builds one `caution` from a marked item's recorded occasions (what was done, the periods rated worse, the cue). For a procedure it may also rewrite it as a new version. Either way `v_for` and `v_against` are set to 0. Leaving the item changes neither its `prune_weight` nor its `strength`.

**Stage D** processes items in descending order of `prune_weight` and recomputes `uq` after every prune, so the last carrier of a topic is always judged as a sole carrier. It then sets `checked_weight`.

## 12. What is checked, and what is tested

A scripted run of the engine can show that the rules are wired as written. It cannot show how the system behaves: that depends on what a real model attends to.

**Part 1. Things that must never happen**

1. Showing, time or rarity alone changes a weight.
2. An item that is never shown, or whose cue never fires again, moves toward pruning, other than by the one idle nudge owed for a cooling off that had already happened, or by `mem_fade`.
3. After a `mem_fade` call, `prune_weight` is above its highest value since the previous call on the item (or since it was written), or strength or a tie used is below its value at that point.
4. The fade tool changes any item other than the one named, or a tie outside the current context, now or at the next close.
5. A change in `H` or in neighbours alone deletes anything.

Each is checked directly, at the default values and across random draws of every parameter.

**Part 2. The test of behaviour**

Behaviour is tested with a real model, as `live-test.md` specifies. The model decides for itself what to think about, look up, write and fade; the harness scripts the world and never the model; attention is measured from the transcript and sections 5 to 8 are applied to what was measured. The whole memory system is compared with no memory and with a flat notes file, case by case. The choice-pool scenarios of v3 are cases 1 to 4 of that test. Results say whether the predicted behaviour appears and what governs it, never a duration or a magnitude that only reads back a chosen value, and a case in which the system does no better is reported as such.

## 13. The occasion record

| Field | |
|---|---|
| `occasion_id`, `item_id`, `prompt_id`, `period` | `item_id` names the version shown |
| `source` | `work` or `idle`. An idle review has no `prompt_id` and no `rating` |
| `showing` | `cued`, `fetched` or `recent`; the cue that matched; the turn's context |
| `input_ref` | Transcript and position of the model's input when the item was shown |
| `response`, `note` | The response may be empty |
| `attention` | Thinking tokens that belong to the item in the turn, and how many of them a fade call cancelled. Beside them, kept apart and not converted: elapsed time, and the number of memory operations on the item |
| `share` | Filled at period close: the occasion's part of `s` |
| `action_ref`, `complied` | The governed action; `complied` is `yes`, `no` or `unknown` |
| `confidence` | `high` when `complied` is `yes` or `no`; `low` otherwise, and for facts and commitments |
| `rating` | Filled at period close; may be missing |
| `model` | Identifier and version |

A `mem_fade` call, a pending-list read, a search and a body load each write an exposure record. A body load is also a step that operates on the item (section 5). A fade call, a pending-list read and a search open no occasion, and none of the four changes any field of an occasion record.

## 14. Parameters

These are chosen values, not measurements. They decide when and how many, not how much.

| Name | Value | Name | Value |
|---|---|---|---|
| `N_PERIOD` | 10 turns (1 in the live test) | `T_CALLS` | 30 tool calls |
| `RATE_WIN` | 50 ratings | `X` | 5 |
| `S0` | 1 | `T0` | 1 |
| `A_IDLE` | 0.20 | `RESCUE_QUIET`, `E_PULSE` | 10 periods, 0.25 |
| `R_MAX` | 3 | `LEASE` | 5 periods |
| `REST` | 5 turns | `NEAR` | 3 periods |
| `GAMMA` | 1 | `F_WORK`, `F_GIST`, `F_STUB` | 0.25, 0.50, 0.75 |
| `H` start, `H_MIN`, `H_MAX` | 1.0, 0.5, 3.0 | `H_UP`, `H_DOWN` | 0.1, 0.01 |
| `TRACE_LIFE` | 500 periods | `K_PROMPT`, `K_TOOL` | 2, 2 |
| `IDLE_B`, `IDLE_EVERY` | 24, 1 period | `V_MIN`, `V_MARGIN`, `V_Z` | 8, 0.20, 3 |
| `SAL_WIN`, `SAL_MIN` | 10, 5 | `SAL_UP`, `SAL_DOWN` | 0.4, 0.1 |

Four of these are amounts in the unit of attention and have no measured source yet: `A_IDLE`, `E_PULSE`, and the starting points `S0` and `T0`. `live-test.md` section 9 neither replaces nor names them. Strength, ties and `prune_weight` are now in rounds' worth of thought, so these four and the lines of section 10 are to be looked at again once the first measurements exist.

Removed in v4: `G[]`, `K_LEN`, `LEN_CAP`, `K_RATE`, `A_WORK`, `B_CONS`, `B_PROD`, `C_RATE`, `S_MAX`, `T_MAX`, `N_WARM`.

## 15. Not in v4

- Depth labels and fixed gains as a source of weight. Weight comes from measured attention only.
- Any export for training, and anything that reads model internals. Section 13 keeps what such an export would need.
- A measure of attention better than section 5. Thought about an item in a step that does not operate on it is not seen.
- Ties between one item and another, similarity between items beyond a shared `topic`, and search by meaning. Ties are to cues only.
- Semantic cues such as "about to claim success".
- Reproducing the slowing of intrusions over a sitting. The idle pass reaches deep items by budget, not by a falling threshold.
- Raising an occasion's attention from the user's next message.
- Undoing a change because later periods were rated worse. One period rating cannot be pinned on one change.
- Damping of salience that rises, falls and rises again. With a model whose own weights do not change this is expected.
- Rotation among items that tie for a place. The order is meant to put the more attended choice first, and with real-valued ties an exact tie is rare. An item left pending on a cue is reached through the pending list or by a fetch, which gives it ties to the context.
- A cooling-off count that grows with strength, and weighting the rating by how late in the period an item was attended.
- The scripted choice-pool simulation as a test of behaviour. `live-test.md` is the test; a scripted run is a wiring check (section 12).
- The cost of the memory in tokens and time. The live test measures it; no rule here reads it.

## 16. What the engine covers

`core/` implements the arithmetic of sections 4 to 11, except: cue matching itself, the tool point and `K_TOOL`, salience re-presentations, versions, the text of items, and the measurement of attention. The harness supplies, for each occasion, its showing kind, the cue, the turn's context, the response, `complied`, whether a miss exception applies, and the thinking tokens that belong to the item with the step each came from (a fade call cancels up to a step); for each period, all its thinking tokens and the rating; and for each idle review, what was done and the same measurements.

The engine was built to v3. Section 17 lists what it has to change.

## 17. What changed

**From v3 to v4**

| Area | v3 | v4 | Why |
|---|---|---|---|
| Source of weight | Depth labels with fixed gains | The measured share `s` of the period's thinking: strength, ties and `prune_weight` each move by `s * (1 + e)` | Designer: attention is measured, not assigned. `live-test.md` section 9 |
| Depth | `none`, `shallow`, `considered`, `productive`, judged from the response and its note | Attended or not attended, from thinking tokens attributed by step | `live-test.md` section 9 |
| Responses | A new note, `used`, `resolve`, `revise` and a checked `followed` were scored as consideration | Actions only: release, rest, lease, resolve. No weight of their own. The scoring of a response given to the wrong kind falls away with them | `live-test.md` section 9; R11, R24 |
| Name | disposition | response | The live test's word and the designer's |
| Being passed over | `+ A_WORK / (1 + strength)`; a bare `followed` with no check was exempt | `+ s_mean / (1 + strength)`; any cued showing with no measured thought counts, unless `complied` is `yes` | `live-test.md` section 9 |
| Rating | Warm-up; a separate fall for the rating; `K_RATE` | No warm-up. The rating acts only through `(1 + e)` on what attention adds | `live-test.md` section 9; R2, R16 |
| Caps and length | `S_MAX`, `T_MAX`, and a factor for repeated occasions | None. Strength and ties are running totals | `live-test.md` section 9 |
| Order within a group | Insistent, then the stronger tie | Insistent, then never shown, then the stronger tie | `live-test.md` section 9; R14: a new item had no place on a cue held by established items |
| Fade in the open period | Cancelled what the period's occasions add at the close; the turn's own occasion was scored after the call | Cancels the item's attention up to and including the step of the call; the turn's occasion is then neither attended nor passed over; clears `insistent`; puts back `last_attended` and `recent_from` | `live-test.md` section 9; R1, R12 |
| Settling | No field for the start-of-period value; drift netted only at the close; idle changes left out | `period_base` and one settling rule, used at the close, after an idle change and inside the call | R1, R13: the call overshot by three paths |
| Bound on the fade tool | "Cannot leave an item worse off than before the window" | Not above its highest `prune_weight` since the previous call; strength and ties used not below their values then | R13: the old sentence was false as a check |
| Fade and other cues | Step 1 cancelled the open period's gain on every tie | Only ties to cues in the current context; other ties gain as usual | R15 |
| Floor of a tie | 0 | `T0` for an own cue, 0 for any other | R18: rounding dropped an item from its own cue for good |
| Acquired ties; several cues at once | Start undefined; "the cue" undefined | Start at 0; the cue with the strongest tie brought the item up | R19 |
| Recent group | No state condition; read `last_attended` | Needs `active` and in work; reads `recent_from` | R3, R20, R11: a leased item was still shown |
| `check` window; `confidence` | Window not stated for a tool-point item; `confidence` both values at once | Stated; `high` only when `complied` is `yes` or `no` | R4, R25 |
| `insistent` | Set by silent compliance and never cleared | Not set when the occasion was attended or `complied` is `yes`; cleared by a `yes` and by a fade call | R5, R24, R12 |
| Fetched and not attended | Raised `prune_weight` and `unanswered` | No change | R8: only a cued showing can be passed over |
| Cooling off | A trace could cool off; a standing outcome kept its lease; overdue commitments unordered | Only live items; lease cleared; oldest review first | R6 |
| Regret | Order against the occasion's own update not stated | Restored at `F_WORK * H` first, with `period_base`; its attention then takes it below the line | R7, R25 |
| Rescue | Never true by the letter; twice for two items in one turn; the pull entered `away` | Reads the topic at the start of the turn; once per topic per turn; left out of `away` | R9, R21 |
| Versions | Only the revising occasion carried over; could be shown again at once | All the old version's occasions of the period carry over; counts as already shown; `miss_run` starts at 0 | R10 |
| Fields | Several values read with no field, or with no start | `period_base`, `before_window`, `recent_from`, `sal_n`, `sal_seen[]`; starts for `checked_weight` and acquired ties | R11, R25 |
| Valence | `used` counted for a procedure | `followed` or `adapted`; a caution also `used`. Stated: the sign reaches an item only through the mark | R24, R2, R16 |
| Principle 5 and must-never 2 | Contradicted by the owed idle nudge | The one owed nudge and the fade tool are named | R22 |
| Idle review | Fixed gains for a productive outcome | The measured share of the pass's thinking | Follows from the removal of the gains |
| Rotation | Removed with no reason given | Reason given in section 15 | R5 |
| Occasion record | `disposition`, `depth` | `response`, `attention`, `share` | `live-test.md` section 3 |
| Section 12, part 2 | Scripted choice-pool scenarios | One paragraph: `live-test.md` is the test of behaviour | Designer: script the world, never the model. The fixes of R2, R16, R17 and R23 to that part fall away with it |

**From v2 to v3**

| Area | v2 | v3 | Why |
|---|---|---|---|
| Naming | `fade` was a number on every item | `prune_weight`; "fade" names only the tool | Designer: fade is the tool. The number is the item's weight toward the pruning node |
| Fade tool | Undid recent movement and strength | An undo of all attention weight added in the window: `prune_weight`, strength, and ties to the current context | Designer |
| Ties | Cues were on or off | Each item has a weight to each cue; attention strengthens it; a fetched item gains ties to the context it proved useful in | Designer: the tool reduces relational strength to the current context elements |
| Order within a group | Most recently attended first; any shallow response went first | Insistent only after no disposition; then the stronger tie; then the lower `prune_weight` | Designer: the better choice comes before the old one |
| Moving averages | One count for all; a zero could push a real value out | One average and count per quantity; only non-zero values enter | Check |
| Idle nudge | Any out-of-work item reviewed with nothing drawn | Flagged items only, once per cooling off | Check and simulation: an item out of work was pruned by idle reviews alone while its topic was quiet |
| Return showings | A separate kind that changed nothing if ignored | Slow returns, scored as cued, placed before recent items | Check: the way back ranked below un-cued items; and the path to pruning must run through the item's own cue |
| Regret | Any cue match against a trace | Real attention to a trace shown as a slow return; the item is restored | Check: a cue match is access; the horizon ran to its maximum |
| Late test | The user's next message could raise depth | Removed | Check |
| `complied` | Rows overlapped; no governed action for keyword cues | One ordered table | Check |
| Bare `followed` with no check | Scored as real consideration | No change either way | Check: a rubber stamp earned weight |
| `resolve`, `revise` | Scored shallow | Considered; updates go to the new version | Check |
| End of a lease | "A candidate on that turn", with no group | Active; shown when its cue next matches | Check |
| Salience hold | Flag and hold on oscillation | Removed | Check: it almost never bound |
| Simulation | Long scenarios that reported durations and rates | Section 12: invariants, and short choice-pool scenarios from random starting weights with a fixed model bias, reported by order | Designer: durations only read back the plugged-in values |

**From v1 to v2**, in brief: ignored items cool off on a lease in place of being parked; only a cued showing counts as evidence; the valence mark compares like with like and uses a chance test; neighbour rescue fires only when attention returns to a quiet topic; acknowledging gives a rest and ignoring makes an item insistent; silent compliance is not penalised; length of engagement counts; the horizon no longer moves with time; the rating is weighted by how unusual the answer is; long runs are cut into turns; the revert rule is removed.
