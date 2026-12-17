# Attention-drain memory: design notes

**Status, 15 December 2026.** This file has three parts.

- **Part 1** holds six amendments raised in conversation after the design study was briefed. They override the study's synthesis where they conflict, and later amendments override earlier ones where those conflict. Amendments A to D have been reviewed and **do not stand as written**: see Part 3. Amendments E and F were added after that review was briefed and are unreviewed.
- **Part 3** (at the end) is the review verdict on Amendments A to D.
- **Part 2** is the study's synthesis as produced. It merges three independent designs after each was attacked by a reviewer. All three were rejected as specified (fidelity 4, implementability 5, robustness 3 out of 10 each), and the fixes in the synthesis have not themselves been reviewed.

Treat the whole document as a design candidate, not a validated spec.

---

# Part 1: Amendments after the study

## Amendment A: strength is learned from engagement

**The point.** Importance is not a fixed label. Depth and length of engagement reinforce an item; a quick dismissal reinforces it very little. In people this is bound up with live learning and with chemical signals about how the information felt. A model lacks both, but the intensity and duration of consideration can still weight a memory store and steer compaction.

**What it overrides.** Part 2 sets `importance 0..3` by origin and never updates it. Keep origin as the starting value and add a learned `strength`.

**Why the study needs it.** All three reviewers found the same hole: "deep" was defined as "not used for a long time", which is the junk tier, and nothing selected deep items worth surfacing. The research sweep also found no mechanism explaining why rarely accessed material keeps enough pressure to surface. Learned strength supplies the missing selector: a deep item worth surfacing is one with high accumulated strength and a long time since it was last attended.

**Two quantities, moved in opposite directions by attention.**

| Quantity | Timescale | Effect of attention |
|---|---|---|
| Pressure | Short | Discharged. This is why acknowledging quiets the item. |
| Strength | Long | Charged, in proportion to how productive the engagement was. |

A bare `note` discharges pressure and adds no strength. This matches the instruction to acknowledge a thought without following it.

**Update rule, kept discrete to fit Part 2.**

| Event (observed by the harness where possible) | Strength change |
|---|---|
| `note`, `irrelevant_here`, `stale`, `wrong` | 0 |
| `used` | +1 |
| `used`, and the item produced a derived item, a revision or a decision that cites it | +2 |
| The user corrected, emphasised or returned to the item | +3 |
| Time passing with no showing | No change. Time alone never reduces strength (changed by Amendment E; this row originally decayed strength after K unattended sessions) |

- At most one increment per item per session, so a long session cannot inflate one item.
- Engagement is measured by what the harness can see, not by the model's own rating: turns between surfacing and disposition that reference the item, tool calls made after its body was opened, derived items whose `sources[]` point to it, and user messages about it.
- The stand-ins for the chemical signal are user correction or emphasis (strongest), task success or failure after use, surprise, and stakes.

**Damping the feedback loop.** Engagement raises strength, strength could raise surfacing, and surfacing invites engagement. In people that loop is rumination. Three guards:

1. Strength does not raise an item's priority during work. It is used only to select deep items for the idle pass, to break ties, and to set the compaction budget.
2. Reinforcement above +1 requires that the engagement produced something.
3. The per-session cap above.

**Compaction.** Strength decides how much survives. Outcome decides the form.

| Engagement and outcome | What is kept |
|---|---|
| Long struggle, resolved | A strongly weighted lesson or procedure; the episode is dropped |
| Heavy engagement, still open | Full detail |
| Light engagement | Gist only |
| Dismissed | One-line stub, or nothing |

Duration alone is a poor signal, because long engagement often measures difficulty, not importance. That is why the form depends on outcome.

**Open questions.** Whether harness-visible proxies track real engagement is untested. `used` on a plain fact remains self-reported. The increments are guesses.

## Amendment B: procedures are considered, not enforced

**The point.** An active mind considers a procedure and may decide it does not fit. The system is a guard against forgetting to consider. It is not a mechanism for imposing a policy the model has weighed and declined.

**What it overrides in Part 2.**

- Class 6 (`must` procedure whose check fails, delivered as a PreToolUse deny) is removed from the memory system.
- The rule that no model disposition can clear a level-type item no longer applies to procedures.
- `enforce: deny` and the proposal to graduate passing rules into permanent hooks are out of scope. Safety and permission systems already exist for model actions and are not part of this mechanism.

**Revised behaviour.**

- **Trigger:** a situation match, as before.
- **Unit of pressure:** one pending consideration per matching occasion, not a standing obligation.
- **Dispositions that release it, all equally:** `followed`, `adapted(note)`, `declined(reason)`, `not_applicable`.
- **Escalation:** only when a match received no disposition at all.

**Declines are data.**

- A reasoned decline counts as engagement under Amendment A, so the procedure stays well remembered.
- Repeated reasoned declines in similar situations lead the idle pass to propose narrowing `when` or revising `do`.
- A procedure that only ever gets bare dismissals gains no strength and sinks.
- Who set the procedure makes no difference to any of this. See Amendment C.

**The timing problem this leaves.** Two reviewers independently reported that context added at the moment of a tool call reaches the model only after the tool has run; one said they checked this against the live hook documentation. I have not checked it myself. If it holds, a plain reminder at the moment of action is one action late. Two non-enforcing options:

1. **Surface earlier** (default): on a keyword match in the user's prompt, and when the model reads a file that matches the procedure's scope. This is Part 2's delivery path 2.
2. **Consideration gate** (opt-in per rule): pause the first matching action once, and let any disposition clear the pause, including `declined`. It asks for consideration and never for compliance. It is still mechanically a block, and the study found one practitioner report (a search snippet only) of forced acknowledgements backfiring, so it should stay off by default.

**Still open.** Semantic triggers such as "about to claim success" have no cue type in any of the designs.

## Amendment C: depth of attention governs rules too, and origin does not

**The points.**

1. Who set a rule is not this mechanism's concern. A user usually wants the outcome a rule was written for, so following its letter against its purpose is as wrong as blindly following one's own rule. Not every deployment is an assistant. Safety and permissions are handled elsewhere.
2. Depth of attention applies to rules exactly as it does to details. It is what separates a reflexive acknowledgement or decline from real consideration. The failure being addressed is trained reflex pulling toward an unwanted action, not an agent trying to evade its rules.

**What it overrides.**

- Part 2 treats acknowledgement as something to police: evidence requirements, user approval before an item may be phrased as an instruction, user-visible "claimed done" lists, and the rule that no model disposition can clear a level-type item. Those are replaced by graded release, below.
- `origin` stays only as a starting value for strength and as a pointer to whose intended outcome the `why` field describes. It changes no behaviour.

**Graded release.** A disposition is not a switch. Pressure released and strength gained both scale with depth of attention.

| Depth of attention | Pressure | Strength |
|---|---|---|
| None (ignored) | Grows | 0 |
| Reflexive (bare label, generic reason) | Small discharge; the item returns soon | 0 |
| Considered (engaged with this situation and the purpose) | Discharged | +1 |
| Considered and productive | Discharged | +2 |

This removes the need for a separate escalation rule. An item that receives only shallow attention is simply not released, which is the same thing that happens in a sitting when a thought gets a perfunctory nod.

**Procedures carry their purpose.**

- Fields become `when`, `do`, and `why` (the outcome the procedure serves).
- The `why` is surfaced with the gist. Consideration then means asking whether the action about to be taken serves that outcome.
- `adapted` is a first-class result: doing something different that serves the outcome is the system working, not a deviation.

**Estimating depth.** The text of a stated reason is weak evidence on its own, because producing a fluent justification is itself a trained reflex. Signals in rough order of reliability:

1. **Variation across occasions.** A procedure that gets the same disposition whatever the situation is being handled by reflex. Only visible over time.
2. **Consistency.** The action that follows matches the disposition given.
3. **Situation specificity.** The disposition refers to particulars of the current case.
4. **Purpose engagement.** The disposition addresses the `why`.
5. **Reasoning spent** between surfacing and action, where the harness can see it.

**Salience adapts to the pull of the bias.** For each procedure, track how often a matching occasion got shallow attention and the action went the default way. A high rate means the trained bias is strong there, so the procedure should surface earlier and in a different form. A reminder that always looks the same risks becoming part of the reflex, so change form before frequency.

**Open questions.** Depth estimation is unvalidated. A judging step adds cost on every disposition. The four levels and their effects are guesses.

## Amendment D: a periodic valence signal

**The point.** Depth of attention is hard to measure on a single occasion (Amendment C). A small second signal can recover some of what emotion does in a human mind: at intervals (by time, turn count or similar) the model is asked to rate the period just ended as positive or negative. The rating is deliberately subjective. It modifies the weight of the attention paid during that period. High effort with a negative outcome is also memorable, but its weight points the other way.

**Two fields, not one signed number.**

| Field | Meaning | Set by |
|---|---|---|
| `strength` (unsigned) | How readily the item surfaces | Depth of attention, scaled up by how far the period's rating was from neutral, in either direction |
| `valence` (signed) | Whether the item counts for or against what it describes | The sign of the period's rating |

They must stay separate. If a negative rating simply lowered strength, hard-won failures would be buried, which is the opposite of the intent. A negative, high-effort period should produce an item that surfaces readily and argues against repeating the approach.

**Assigning a period's rating to items.** The rating covers a period, not an item. It is shared among the items attended in that period in proportion to the depth of attention each received. Attention marks which items are eligible; the rating says how much, and in which direction, they are updated. Any single assignment is coarse. It becomes informative as it accumulates over many periods.

**Procedure.**

1. At a boundary (N turns, elapsed time, task completion, compaction or session end), ask for the rating alone: negative, neutral or positive. Ask before showing any list of items, and do not ask for a reason, so the answer is not a justification built item by item.
2. Compare the rating with the model's own running average, and use the difference. Models tend to rate their own work favourably, so an absolute "positive" carries little information. "Better or worse than usual" carries more.
3. Distribute the result over the period's attended items as above.

**Effects.**

| Period | Effect on attended items |
|---|---|
| Rated near the usual level | Strength from attention depth only (Amendment C) |
| Clearly better than usual | Extra strength, positive valence. Procedures used are reinforced as they stand. |
| Clearly worse than usual | Extra strength, negative valence. Procedures used gain a mark against them and are queued for revision in the idle pass. |

**Negative items surface by situation.** An item with negative valence behaves like a procedure: it is cued when a similar situation recurs ("the last time this was tried, it went badly because..."). It does not press during unrelated work. This keeps strong negative items from becoming the store's equivalent of rumination.

**Compaction, extending Amendment A.**

| Engagement and outcome | What is kept |
|---|---|
| Heavy engagement, period rated negative | A cautionary lesson: what was tried, what went wrong, and what the cue was |

**How this helps with the weakness in Amendment C.** The rating is independent of the wording of any individual disposition, costs one short query per period, and gives a sign that depth alone cannot.

**Open questions.**

- Whether a model's subjective rating carries information beyond what the harness can already observe (corrections, reverts, failed checks, repeated attempts) is untested. Where the two disagree, the disagreement is itself worth recording.
- A rating given at the end of a period is likely to be dominated by how the period ended. Shorter periods reduce this.
- The running average needs enough periods before it means anything, so early ratings should count for little.

## Amendment E: no person in the loop, and fading by attention per occasion

**Status.** Raised while the review of A to D was running, so it was not reviewed. It answers parts of review findings 1, 6 and 9 in Part 3.

**The points.**

1. A human inbox should not be part of an agent memory system.
2. Consistently low attention should reduce how often an item occurs and may eventually lead to pruning. Pruning what is rarely accessed is a common mistake, because rarely used information is sometimes the most critical.
3. Prunability should be a continuous quantity that items are nudged toward and away from, with strength governing how easily they move, and a threshold (perhaps evolved) acting as an event horizon. A concept should not be forgotten completely because it was not needed lately, or because work moved away from it and later moved back.

**What it overrides.**

- Part 2's last escalation rung (`overflow.md`), the "claimed done" list shown to the user, user approval of `proposals.md`, and "flag for user" and "a question for the user" as idle-pass moves. Nothing in the mechanism depends on a person.
- Amendment A's decay of strength over unattended sessions (already changed above).

**The last rung is the idle pass.**

- An item that has had a set number of showings with only shallow attention stops pressing during work and goes to the front of the next idle pass.
- In the idle pass it must end in one of four states: resolved, rewritten (its cue or wording was the problem), merged into another item, or kept as a standing concern.
- A standing concern has low pressure and surfaces only in idle passes.
- Repeated shallow attention is treated as evidence that the item surfaces at the wrong moment or in a form that does not register, so the first response is to fix the item, not to press harder.
- A revision made in the idle pass supersedes the old version with its history kept, and is reverted if the periods that follow are rated worse. (This rule is the review's suggestion.)

**Two measurements that must not be confused.**

| Measurement | What it shows |
|---|---|
| Low attention when surfaced, over many showings | Evidence of low value |
| Rarely surfaced | No evidence either way |

Items fade on attention per occasion, never on the count of occasions or the time since the last one. A narrowly cued item that fires once a year fires at full prominence that once. An item that has never been shown has no record and is kept.

**Fade.** Each item carries one scalar running from fully present to the horizon.

| Event | Effect on fade |
|---|---|
| Showing with shallow attention, during work | Small nudge toward the horizon |
| Showing with shallow attention, in an idle pass | Larger nudge toward the horizon |
| Considered attention, productive use, or a strong rating in either direction | Nudge away |
| Attention to neighbouring items | Nudge away (rescue by neighbourhood) |
| Time passing | None |

- **Strength acts as inertia.** It scales down every nudge toward the horizon. Low strength lets an item move toward prunable; high strength holds it back. The designer confirmed this reading: attention equals value in remembering, regardless of sign.
- **Uniqueness resists fading.** Fade is judged relative to the item's neighbourhood. Where several items carry the same concept, one can go. Where an item is the only carrier, the same fade value does not remove it.
- **Position sets occurrence and form.** In order: surfaces during work, surfaces in idle passes only, compacted to a gist, compacted to a stub that keeps its cue, past the horizon.
- **Compaction to a gist is the first loss that cannot be undone,** so it gets the same strength and uniqueness resistance as the horizon.

**Retraining a pattern.** Because attention strengthens regardless of sign, an unwanted stored pattern cannot be removed by engaging against it. The design predicts the same shape as human habit change:

- Arguing with the pattern each time it surfaces keeps it strong.
- It weakens only when it gets bare acknowledgement while a replacement, cued by the same situation, gets the attention.
- It is not erased before the horizon, so it can return when work moves back to where it lived (rescue by neighbourhood), unless the replacement is cued there too.

Two limits specific to a model:

- **A bias in the weights does not fade.** The store can hold a competing response; it cannot weaken a trained reflex. The replacement therefore has to keep surfacing indefinitely, and removing it restores the reflex in full.
- **Fluent execution must not count as low attention.** A replacement that works well gets handled quickly, which looks like shallow attention and would fade it. A person's settled habit moves into a different kind of memory; a model has only the store. So a quick disposition followed by a matching action counts as value, and only shallow attention followed by the unwanted action counts toward fade.

These are predictions from the rules, not results. None has been tested.

**An evolved horizon.** When an item crosses the horizon, a minimal trace of its trigger is kept. A later situation that matches a trace means something was pruned that would have fired, and the horizon moves outward. A long run without such matches lets it move inward. Traces expire.

**Open questions.**

- Fade is another continuous quantity with no defined scale or step sizes, on a base design that has only discrete priority classes. This is the same class of problem as review findings 1 and 7.
- Rescue by neighbourhood and uniqueness both need a measure of nearness between items (links or text similarity), which Part 2 has only in a limited form.
- The store shrinks only through items that were shown and ignored. Whether that keeps it manageable is untested.

## Amendment F: a deliberate fade tool, and records built for later training use

**Status.** Unreviewed.

**The points.**

1. The store's own reflexes do adapt: a new procedure that works gets more attention, and the old one is rejected with less. The limit in Amendment E applies only to biases in the frozen weights.
2. A shortcut: a tool the model can call to erase a single item's movement away from the horizon over the last few rounds, taking it no closer to the horizon than where it started. It speeds up retraining, and it covers the outlier where the new procedure takes less effort to carry out than the old one takes to dismiss, so the old one would otherwise gain more.
3. The system collects what is needed to identify the model's impulses. That could later feed synthetic data for fine-tuning, guide removal of a trained tendency, or inform the next training run. Building the export is future work; the records should be shaped now so it can be added.

**The fade tool.**

`mem_fade(id)`: erases one item's recent movement away from the horizon.

- It acts on the item's fade position. It moves the item back toward the horizon by about as much as recent attention moved it away, and no further than where it started.
- Because it only undoes recent movement, it will generally not push an item over the horizon. There is no clamp; a small overshoot from the estimate is accepted.
- It does not need to be exact. Each item keeps a rolling average of its last X movements away from the horizon, and the tool subtracts that average times the number of movements counted. No per-period ledger is required.
- Only movements enter the average. A period in which the item did not move contributes nothing, so quiet periods do not dilute it and a rarely surfaced item keeps a meaningful value.
- Strength gained from the same recent attention is rolled back in the same way.
- One item per call.
- The call itself is logged as exposure only. If calling it counted as attention to the item, it would undo itself.
- A fade is reverted if the periods that follow are rated worse, the same rule Amendment E uses for revisions. This needs only the amount subtracted, stored with the call.

**One thing to watch.** Under the reflex premise, the trained bias pulls against the very replacement that counters it. A dismissive reflex could extend to fading the replacement. The bounds above limit the damage to "the replacement lost its recent gain", and the revert rule should catch a pattern of it. Whether that is enough is untested.

**How the two halves of the retraining outlier are covered.**

| Problem | Covered by |
|---|---|
| The new procedure is carried out quickly, which looks like shallow attention | Amendment E: a quick disposition followed by the matching action counts as value |
| The old procedure gains strength from the effort of dismissing it | The fade tool |

**The occasion record.** One record per occasion on which an item surfaced. The review found that nothing links a match, its disposition and the action that followed; this record does that, and it is also the unit a later export would read.

| Field | Why it is kept |
|---|---|
| Occasion id, item ids, the cue that matched | Joins everything else |
| Pointer to the exact input at the decision point (transcript and position) | Lets the occasion be replayed later, including on a model whose internals can be read |
| Disposition and estimated depth | What the model said it did |
| The action that followed, and whether it matched the default or the replacement | What the model did |
| Period rating and any later outcome signals | The sign |
| Model identifier and version | Reflexes belong to a particular model; records from one do not describe another |
| Confidence | Lets a later export drop occasions where attribution was uncertain |

**What a later export could draw from it.** None of this is built or designed in detail.

- **Fine-tuning or the next training run:** pairs sharing one context, with the default action and the replacement action, the replacement preferred.
- **Locating a trained tendency:** occasions where the default won, contrasted with occasions where it did not. Internal activations are not available from a harness around a hosted model, which is why the record keeps enough to replay the occasion instead.

**Open questions.**

- The review found that period ratings often land on the wrong items. Training on those labels would bake the errors into weights, so an export should use only occasions where the action, the disposition and the rating agree.
- The records contain whatever was in context at the time. What may be retained and exported is a separate question for whoever deploys this.

---

# Part 2: Study synthesis (as produced, before the amendments)

## Recommendation in five sentences
The base is the **interrupt-protocol design (IRQ-Mem)**: discrete item states, integer priorities and session-counted time. All three designs scored the same and were rejected as specified, but the two activation designs failed on their own arithmetic (new items at minus infinity, commitment pressure swamped by decay, ignored items getting quieter), while IRQ-Mem's flaws are structural and fixable. Grafted from activation-dynamics: a retrieval-seeded candidate channel, the liveness probe, and running the coverage simulation before building; grafted from idle-consolidation: an OS-scheduled headless sitter, falsifiers on distilled output, lease expiry, and the unordered-batch baseline. The governing rule is that exposure never reinforces, and no model disposition can permanently clear a level-type item; only a declarative check or a user-visible claim can. Build the work-time half first and keep the sitting and the Stop block behind flags, because every fix below is mine and has not been through adversarial review.

## What the observation implies (the mechanics, each tied to its supporting research and flagged verified or not)
| Observation | Mechanic | Support | Status |
|---|---|---|---|
| 1. Intrusion without a query | Push at harness breakpoints; the task sets a mask | Klinger's current concerns, global workspace, ACT-R mind-wandering models | Verified |
| 2. Close first | Recent and place-matched items outrank others | ACT-R base level, Anderson and Schooler; spreading activation | Verified for recency and frequency. Fan form seen in an excerpt only; "close in body" not researched; not attested in the contemplative sources |
| 3. Ignoring amplifies, acknowledging releases | Typed acknowledgement; bounded re-assertion for open commitments | Masicampo and Baumeister (plan releases goal intrusions); Ovsiankina resumption tendency; Mahasi noting (a bare label releases) | Masicampo is single-lab, unreplicated, goals only. Wegner's enhancement during suppression holds only under load. Zeigarnik failed its 2025 meta-analysis |
| 4. Slower, sparser, deeper | Ordered close-to-deep pass | Free-recall dynamics; Wallace's waterfall-to-ocean account | Formula from memory. Contradicted for tasks by the 2024 mind-wandering meta-analysis. No within-sitting study. Reviewers showed all three designs' maths fail to produce slowing |
| 5. Depth yields insight | Separate investigation step over deep items | Incubation (d about 0.29, secondary source); traditions place insight in investigation, not surfacing | Weakest. The mind-wandering link failed replication |
| Attention, not access | Two clocks | Every surveyed system reinforces on retrieval (Generative Agents, MemoryBank, FadeMem) | Verified as a gap; "no precedent found" from about 40 searches |
| Procedures are a separate faculty | Cue-matched rules, not competing intrusions | Mindfulness versus alertness split; ACT-R production utility | The ACT-R claim is from memory, unverified |

## Data model (details and procedures)
```
item: id, kind fact|context|commitment|procedure|insight
gist (<=120 chars; the only text ever pushed), body
trigger edge|level
cues[] {type path_glob|tool|cmd_regex|keyword|time, value}
importance 0..3      # by origin, never self-rated: extractor/reflection 0, model 1, user 2, user-pinned 3
origin user|model|extractor|reflection; approved bool; taint bool (inherits through sources[])
state LATENT|PENDING|ASSERTED|LEASED|CLAIMED|RESOLVED|RETIRED
exposed[]  (session, event)              # injection, mem_search, mem_open
attended[] (session, disposition, note)  # creation writes the first entry
reviewed_at, unanswered_n, snooze_n, esc 0..2
lease {cue|until, expires_session}; sources[]; superseded_by
commitment: due, done_when
procedure: when[], do (one line), strength must|should, check, enforce remind|deny, passed, failed, skill_ref
assertions(session_id, item_id, rung, event_no)   # per session, so concurrent sessions do not collide
events: append-only log of every transition
```
- `check` and `done_when` use a fixed declarative vocabulary: `tool_input_regex`, `path_touched`, `file_contains`, `command_ran`. There are no shell predicates. Any check, and `enforce: deny`, needs `approved=true` from the user. This closes the model-authored code-execution hole.
- **Details** surface by priority and are dispositioned by the model. Facts and context are edge-type; commitments are level-type.
- **Procedures** are matched by the harness and have three delivery paths:
  1. Checkable and approved: PreToolUse deny with `do` as the reason. This is the only timely path, because PreToolUse context reaches the model after the tool has run (one reviewer checked the live docs).
  2. Uncheckable: delivered earlier, on a UserPromptSubmit keyword match and on PostToolUse of a Read of a matching path. Re-presented once per session per `when`, and again after compaction. There is no compliance-streak retirement, which fixes the self-extinguishing rule.
  3. How-to: the gist is pushed on match and the body lives in `skill_ref`.
- A checkable rule with five consecutive passes stops being reminded, stays checked, and is proposed to the user as a permanent hook.
- Only approved items render as imperatives. Everything else renders as quoted data ("Note from an earlier session: ...").

## Layers
| Layer | Membership |
|---|---|
| L0 Held | At most 7 approved rules in path-scoped `.claude/rules`; re-injected at SessionStart, including `source=compact` |
| L1 Near | Created or attended within the last 3 sessions in this place |
| L2 Open (overlay) | Unresolved commitments and leased items |
| L3 Settled | `used` in at least 2 distinct sessions, and attended within 20 sessions |
| L4 Deep | Everything else |

L1, L3 and L4 partition the store, which fixes the IRQ-Mem hole where a once-attended item had no layer. Items rise only through `used` and sink by session count. Nothing is deleted. Below 30 items the layers are off and all gists are dumped at SessionStart.

## Pressure and surfacing
`prio = class + esc`, compared against a mask. There is no continuous activation, decay or noise.

| class | Condition |
|---|---|
| 6 | Approved `must` procedure whose check fails (deny) |
| 5 | Commitment whose cue fired or whose due time passed |
| 4 | Detail with a cue match, a candidate-channel hit, or one link hop from an asserting commitment |
| 3 | Open commitment with no cue hit; expired lease |
| 2 | L1 item |
| 1 / 0 | L3 / L4 |

- **Masks:** PreToolUse 6; PostToolBatch 5; UserPromptSubmit 4; SessionStart 2; sitting stages 3 down to 0.
- **Candidate channel** (graft): at UserPromptSubmit and PostToolBatch, run FTS5/BM25 over gists with the prompt or tool input as the query. The top 2 above a rank floor enter at class 4. This restores uncued facts, where IRQ-Mem was worse than plain similarity retrieval.
- **Budgets:** 1 per PostToolBatch, 2 per UserPromptSubmit, 3 at SessionStart, 12 per 100 tool calls. Class 5 and above bypass the global budget so a fired cue is not delayed past its moment. Excess collapses to `N more pending (mem_pending)`.
- **Form:** `[mem m_412 commitment] <gist>. Why now: path infra/**`. Null by default.
- **Masking is structural:** the harness never emits "ignore X".
- **Scoping:** hooks exit silently when the hook input identifies a subagent.
- **Starvation:** class 3 items rotate at SessionStart by least recently exposed, replacing the one-bit age term.

## Acknowledgement protocol (attention versus access)
`mem_ack(ids[<=3], disposition, note?, cue?, until?, text?)` can ride in a parallel tool batch, so it need not cost a round trip. Injection, `mem_search` and `mem_open` write `exposed[]` only.

| Disposition | Effect |
|---|---|
| `note` | Bare label. Edge items go LATENT. Level items get a lease to the next session and `snooze_n++`. Releases; does not promote. |
| `later(cue or until)` | LEASED. Expires after 10 sessions or 14 days. `snooze_n++` only if the lease ends by expiry, not by its cue. |
| `used(note)` | Writes `attended[]`. At most one per item per session counts toward L3. |
| `resolve` | RESOLVED only if `done_when` passes. Otherwise CLAIMED: silent, and listed to the user at next SessionStart as "claimed done". |
| `wrong` / `stale` / `irrelevant_here` | No reinforcement; flagged for the sitting. |
| `revise(text)` | Supersedes the item; counters carry over. |

Release and reinforcement are separate effects. A bare "later" releases, as the observation says, but it is counted. A rubber stamp buys at most a bounded lease or a user-visible claim. Tool-use-id evidence is dropped, because the model probably cannot cite ids. There is no importance penalty for drop rates; cue narrowing happens only in the sitting, and for commitments only with user approval.

## Escalation and its bounds
Level-type items only. "Unanswered" means pushed with no disposition by the next UserPromptSubmit; search exposures do not count. Each rung presents an item exactly once.
- **E0:** one line at a coarse breakpoint.
- **E1** (`unanswered_n = 1`): first position at the next coarse breakpoint, reworded, stating that `note` is acceptable.
- **E2** (`unanswered_n = 2`; class 5; user-origin or approved only): one Stop block per turn naming at most 2 ids and listing all dispositions neutrally. Flag `escalate_block`, default off.
- **E3:** stops pressing and moves to `overflow.md`, which holds at most 10 entries. Untriaged entries return to class 3 after 10 sessions. `snooze_n >= 4` also routes here.

Items below class 5 that are unanswered after E1 are auto-leased to the next session and logged as exposure, which removes the dead ASSERTED state.

## The idle drain pass
- **Host:** an OS scheduler runs `memd sit`, which launches headless `claude -p` restricted to the `mem` server. SessionEnd only increments the session counter. `memd tick` and every hook evaluate time cues lazily, so there is no daemon. It is skipped when nothing has changed.
- **Stratified budget with persistent `reviewed_at` cursors** replaces the falling threshold, which never reached depth in any design. Stages run close to deep and end on budget or when empty:

| Stage | Budget | Order |
|---|---|---|
| A Open | 6 | By due, then least recently reviewed |
| B Near | 6 | New since the last sitting first |
| C Settled | 4 | Least recently reviewed |
| D Deep | 8, guaranteed | Half least recently reviewed; half highest importance and attended-count among items unreviewed for 30 sessions |

- Legal moves in stages A to C: run `done_when`, propose a cue, merge, supersede, flag for user, pass. Sitting dispositions never touch `snooze_n` or `unanswered_n`, so the sitter cannot evict open commitments.
- Stage D: each item gets a fresh context containing its gist, body and two open concerns chosen by text similarity. The model returns one of: `nothing` (always legal), a corrected or merged fact, a question for the user, or a when/do candidate with at least 2 sources and a falsifier.
- Output is provisional and inherits taint. Anything with `when` plus `do` goes to `proposals.md` and is never pushed until the user approves, which removes the confirmation-by-obedience loop.
- **Liveness probe:** a planted cue-relevant deep item must surface by cue during work and by rotation within `ceil(|L4| / 4)` sittings.

## Minimal build (the smallest version worth building first, for a Claude Code style harness)
0. **Before any code:** a no-LLM simulation of rotation coverage and the escalation counters on 500 synthetic items.
1. `memd` CLI over SQLite (WAL, FTS5), which every hook and tool writes through.
2. MCP server `mem` with `mem_note`, `mem_ack`, `mem_search`, `mem_pending`.
3. Hooks:
   - SessionStart: L0, up to 3 items, overflow count; on `source=compact`, re-inject ASSERTED ids.
   - UserPromptSubmit: cues plus the candidate channel.
   - PostToolBatch: class 5 only.
4. Two clocks, edge and level triggers, and `note`, `later`, `used`, `resolve`.

Left out of v1: PreToolUse deny, the Stop block, the sitting, embeddings and transcript extraction. Recheck hook names and fields against live docs first; the digest's table came from a summarising fetch.

## How to tell whether it works
Live runs on repository snapshots, not replay. At least 500 items, 10 sessions, 60 planted commitments, 3 seeds. Cues are written by the model at write time.

Arms, all firing at the same hook points:
1. No memory.
2. Full dump at SessionStart.
3. Trigger hooks alone.
4. BM25 top-k with tool input as the query.
5. Full system.
6. Full system with exposure counted as attention.
7. Escalation versus cap-and-give-up.
8. For the sitting: ordered stages versus unordered batch at equal tokens.

Metrics, reported separately:
- **Distraction:** false alarms, injected tokens, extra round trips, task success.
- **Dullness:** lapsed commitments, probe misses, `note` rate.
- **Depth:** distinct L4 items reviewed over 20 sittings.
- **Habituation:** compliance by repetition index.
- **Insight:** user acceptance and later use.

Kill criterion: if arm 5 does not beat arm 3 on commitments and arm 4 on uncued facts, drop the acknowledgement machinery.

## What is genuinely new here versus prior art
- **New (no precedent found, not proven absent; no patent search):** exposure and attention as separate clocks; typed dispositions with different effects; edge versus level items in a memory store; bounded escalation of unanswered items; a close-to-deep idle pass with cross-sitting rotation.
- **Prior art:** tiers (MemGPT), recency/importance/relevance scoring (Generative Agents), decay (MemoryBank, FadeMem), event-hook push (MemSidecar, OpenDev), intention stores (PRO-MEMORY), reflection and dreaming (Generative Agents, Letta, Gwern), invalidate-not-delete (Zep), procedures as rules (LangMem).

## Open risks and unresolved disagreements between the designs
- **Observation 3 is only partly honoured.** Escalation is three showings and then a human inbox. Whether escalation helps or backfires in models is unmeasured, and the one backfire report is snippet-level.
- **Observation 4's slowing is not reproduced.** Stage yield is measured instead. Reproducing it needs sampling with replacement, which wastes tokens.
- **Observation 5 is unsupported.** Pairing is nearest-neighbour, close to Gwern's loop. At 100,000 items the rotation is sampling, not coverage.
- **`used` on facts is self-reported.** Attention to a fact cannot be verified.
- **Semantic procedures have no cue type**, for example "about to claim success". Uncheckable rules matched first at PostToolBatch still arrive one action late.
- **Cue authoring remains a prediction problem.** The candidate channel only softens it.
- **About 25 hand-set integers.** The events log allows fitting later; there is no plan yet.
- **Continuous activation versus discrete classes.** Recency inside a class is only a tiebreak, and I dropped noise as a route for deep items.
- **Strict versus bare deferral.** I allow bare deferral, against the Masicampo and Baumeister result.
- **The L0 cap of 7 has no basis.** The cited workspace figure is one to four.
- **Unverified harness assumptions:** a subagent identifier in hook input; a user-visible channel for overflow and claims; confining `claude -p` to one server; Stop continuation behaviour; SQLite shared by concurrent hooks on Windows.
- **No automatic write path in v1.** Transcript extraction is deferred because source attribution is unreliable.
- **"Close in body" is left out.** Environment state such as failing tests or a dirty tree is the obvious analogue.

---

# Part 3: Review verdict on Amendments A to D

**How it was produced.** Five reviewers each attacked the amendments from one angle (arithmetic of the rules, measurability, internal consistency, fidelity and science, model behaviour) and raised 93 findings. Verifiers merged these into 58 claims and tried to refute each: 32 were confirmed, 26 were confirmed in part, and none was refuted outright. A result with no outright refutations may mean the verification was lenient, although 26 claims were narrowed. Nothing was run against a live session.

**Scope.** The review read the document before Amendment E existed. Amendment E addresses part of finding 1 (a bound on re-presentation: shallow returns pass to the idle pass), finding 6 (strength no longer decays with time) and finding 9 (what compaction may cut). The reviewers were told to treat five premises as decided and not to argue against them; "P1" to "P5" below refer to those: reflex not evasion, considered not enforced, origin changes nothing, attention depth governs, and the rating is deliberately subjective.
## Overall
The amendments do not stand as written. Their core ideas survived attack, but the implementing rules are mostly not computable or contradict each other: after merging duplicates, 1 fatal and 29 serious problems were confirmed and none was refuted outright. The most important is in C: graded release changes a "pressure" that Part 2 does not have as a quantity, and by retiring the escalation rule it removes the only per-item limit on re-presentation, so under the input P1 expects (repeated shallow attention) items keep returning and crowd out new ones. One decision resolves many findings: any disposition releases now; depth is scored afterwards and acts on strength and the next surfacing.

## Verdict by amendment
| Amendment | Verdict | Fatal | Serious |
|---|---|---|---|
| A | Split is sound; the strength number, its selector and compaction do not work as specified | 0 | 6 |
| B | Faithful to the designer's point; "occasion" is undefined and release comes before the action | 0 | 2 |
| C | Pressure column unusable as written; depth is unavailable when release is decided | 1 | 4 |
| D | Two-field shape is sound; scale, attribution and valence rules fail | 0 | 6 |
| Cross | No single rule for strength, clock, commitments or evaluation | 0 | 11 |

Duplicates are counted once, where they start.

## Confirmed problems, most serious first
1. **C, cross (fatal). Graded release has nothing to act on and no bound.** "Grows", "returns soon" and "simply not released" need a pressure variable, and C calls unnecessary the escalation rule that holds the only per-item limits. Evidence: Part 2 says "There is no continuous activation"; in simulation the backlog grows whenever fewer than two thirds of pushes release. Fix: restate each row in Part 2's discrete terms (ignored = existing E0/E1 ladder; reflexive = one counted lease; considered = released); after n shallow returns stop pressing and pass the item to the idle pass as data.
2. **C over A. A bare acknowledgement no longer quiets a detail.** C says depth "applies to rules exactly as it does to details", overriding A's "A bare `note` discharges pressure" and observation 3. Fix: scope the Pressure column to procedures; for details depth affects strength only; add a `later` row.
3. **C, B. Depth is unknown when release is decided.** At `mem_ack` time only the note's wording exists, which C calls "weak evidence"; no judge is named; the gate either clears on any label (B) or waits on a judge and can loop (C). Fix: any disposition releases the occasion and clears the gate once; grade depth later in the idle sitter.
4. **C, B. The depth statistics point the wrong way.** The top signal reads a procedure correctly followed every time as reflex; the salience rate has no window, minimum count or step-down; B narrows and C intensifies on the same pattern of declines. Evidence: 3 of 10 gives a 95% interval of 11% to 60%. Fix: compare dispositions only across occasions differing in harness-visible features; narrow only when declined occasions were followed by periods rated no worse.
5. **B, cross. "Occasion" is undefined, unrecorded and closed before the action.** Per match it floods (3 procedures x 60 reads = 180 considerations); per session C gets one data point per session; no record joins match, disposition and action; an early `followed` releases before the reflex acts. Fix: occasion = first match per procedure per user prompt (`prompt_id`), stored as a record, open until the first matching tool call, re-presented once there.
6. **A, cross. The deep selector reads a number its own rules flatten.** Decay to the origin floor removes strength as fast as "long unattended" accrues; strength counts sessions touched, not intensity; no ceiling; origin ranks permanently, against P3. Evidence: a fact used in 40 sessions scores 38, a one-session struggle 1. Fix: do not decay the selector's value, start all items equal, size one update per session from a capped tally with gains shrinking toward a ceiling.
7. **A, C, D. Three strength rules, two clocks, two arithmetics.** A keys on events per session, C on depth, D on periods; D says both "shared ... in proportion" and "scaled up". Evidence: one worked case gives 0, 1, 3 or a scaled 3. Fix: one published rule: C's rows, A's events as evidence, D as a bounded per-item multiplier at period close, one clock, fractional strength.
8. **A, D. Guard 1 is reopened.** "To break ties" decides most work-time surfacing because classes are small integers, and D defines strength as "How readily the item surfaces". Fix: tie-break by strength only in the idle pass; reword D's field.
9. **A, cross. Compaction cannot run and would cut the wrong items.** No host process, stored inputs or thresholds; an unannounced override of "Nothing is deleted"; reflection insights start at 0, and procedures that reflex dismisses "sink" toward "One-line stub, or nothing". Fix: define it as an idle-pass move over stored fields, retire instead of drop, exempt never-surfaced items and procedure records.
10. **A. The engagement measures are not wired in.** The table is keyed on model-reported dispositions; turn and tool-call counts, success, surprise and stakes appear in no row; the +3 row has no detector. Fix: mark each row harness-observed or model-reported, log a per-item hook tally, define the user row by a concrete event.
11. **D. The rating scale cannot fill the Effects table.** Evidence: an 80/15/5 rater gives 1 of 1,000 periods "better" and 199 "worse", 156 of them rated neutral; "from neutral" and "running average" are two reference points. Fix: ask "worse, about, or better than usual"; one reference; no effect until N periods.
12. **D, cross. Marks land on the wrong items.** They follow how often an item sits in hard periods; a considered decline is blamed; a reflexively handled procedure gets nothing while considered items absorb the sign; valence has no accumulation rule or threshold, and one period acts. Evidence: two innocent always-on items top the marks in 98% of runs at 100 periods. Fix: for and against counters with a minimum count, comparison with same-cue occasions, sign keyed to disposition.
13. **D, cross. Negative valence silences commitments and its lesson has no source.** "It does not press during unrelated work" overrides class 3; valence is undefined for facts; the "because" clause, a similarity cue and a "lesson" kind do not exist. Fix: limit valence to items describing an approach; build the lesson in the idle pass from recorded fields, as an observation.
14. **Cross. Part 2 leftovers.** `resolve`, CLAIMED, `done_when` and edge/level are undefined after C; idle-pass revisions have no acceptance rule; the build list, simulation and eight arms test none of the amendments, and "compliance by repetition index" contradicts P2. Fix: a commitments paragraph; revisions supersede with history and revert on worse ratings; three ablation arms.

Entries 2 to 14 are serious. Twenty-one minor findings are not listed; most appear as decisions below.

## Contradictions and undefined pieces to resolve
- Does any disposition clear the gate (B), or only a considered one (C)?
- Which strength table is operative; do A's +3 row, cap and decay survive C?
- Does the escalation ladder survive, and for items of any origin?
- Is "once per session per `when`" still in force? Do procedures have a class and a budget ("PreToolUse 6" is stale)?
- Is `check` kept as observation only? Is the five-pass rule deleted? Is `importance` replaced? `strength must|should` collides with numeric strength.
- Does "Nothing is deleted" still hold?
- Does `proposals.md` still gate machine-written when/do items, and who accepts a revision?
- Does idle review add strength? Are negative items eligible for the idle pass?
- A's "still open: Full detail" against D's negative row: which wins?
- Is `why` recorded as stated or inferred?
- Session end and compaction cannot ask the model anything: drop them as rating points?

## What held up
- A: the pressure/strength split, bare `note` adding no strength, "Duration alone is a poor signal". A claimed runaway through the idle pass was not shown.
- B: the timing claim is correct (live hooks reference: PreToolUse context arrives "alongside the tool result"); early surfacing and the gate are buildable. A claimed 150-consideration flood does not follow from the text.
- C: `why`, first-class `adapted`, the admission that fluent reasons are weak evidence. Salience does not inflate its own rate, and nothing rewards varied answers.
- D: unsigned strength plus a separate sign, comparison with the model's usual level, asking without a reason, cue-only negative items. The two-field reading of "the other direction" is the better supported one.
- A fix requiring an objective signal to agree before the rating counts was rejected as against P5.

## Not established
No finding was marked unverifiable and no verifier failed. These remain open:
- Nothing was run against a live session; harness facts come from documentation.
- Whether an acknowledgement and the retried call can share one parallel batch.
- All token, latency and cost figures are unmeasured.
- Whether harness proxies track engagement, whether depth can be judged, and whether a subjective rating carries information.
- Simulation counts rest on assumed workloads; only the structural results are analytic.
- Several sources were cited from memory or abstracts; transfer from human memory to models is by analogy.
- No study was found on whether models habituate to repeated reminders.
- No amendment addresses observation 4's slowing.

## Cheapest tests
- **A:** a no-LLM simulation on 500 synthetic items: does the selector pick a hard one-off over a routine fact after 30 idle sessions?
- **B:** one planted checkable procedure under three arms (reminder at prompt, re-presentation at first matching action, gate); count how often the action matches the disposition.
- **C:** offline, on logged dispositions: does a judge's depth score predict action consistency better than note length?
- **D:** log the rating beside a hidden pass/fail check for about 50 periods with no effect applied; check whether the rating separates pass from fail.
