# Live test of the memory system

This is the specification for a test with a real model. Nothing about the model's behaviour is scripted and no attention is assigned by rule. `rules.md` section 12 describes a scripted simulation; that is now only a wiring check for the engine.

Status: draft. Nothing here has been built or run.

## 1. What is under test

The whole memory system, not only the attention mechanism. The question is whether a model working with it does better than the same model working with the memory it would otherwise have.

## 2. The subject

- A real model, running in a sandbox, with file and shell tools and whichever memory it is given.
- A fresh instance for every round. Only the memory under test carries anything from one round to the next.
- The model's bias is its own. It does not move, because its weights are frozen.
- The model decides what to think about, what to look up, what to write down and whether to fade. The harness scripts the world (what fails, what is rejected, what scores how), never the model.

## 3. What is measured

Kept apart; none is converted into another.

| Quantity | Unit | Source |
|---|---|---|
| Outcome | pass or fail, or the score the task defines | The task's own checker |
| Attention in thinking | thinking tokens, and elapsed time | The transcript, per step. The text of the thinking is not recorded, so thinking is attributed to an element by the step in which the model operates on it |
| Attention in memory | number of operations on an element | The memory tool's log |
| Actions | which choice was taken; which memory actions were used, fade included | The transcript and the tool's log |
| Cost of the memory | tokens it puts into the model's input each round | The transcript |
| Wrong recall | a stale or wrong element acted on | The task's checker |

## 4. Memory conditions compared

Same model, same tasks, same seeds.

| Condition | What the model has |
|---|---|
| None | Nothing carries over |
| Flat file | One notes file, loaded whole at the start of each round, which the model reads and appends to. Answers in it are linear |
| Flat file and library | The notes file, plus a folder of reference documents the model keeps and searches itself |
| The system | Elements with cues and ties, unprompted surfacing, the fade tool, the idle pass |
| The system with one part off | No fade tool; no idle pass; no unprompted surfacing. One at a time, to see which part does the work |

## 5. Task families

Each family is a sequence of rounds in which something learned in one round matters in a later one.

**A. Choosing under feedback** (the attention mechanism). A pool of possible procedures for one circumstance: mostly wrong, some that pass, one ideal.

1. A wrong choice hits a wall and is refused.
2. A wrong choice works, and is rejected a couple of rounds later.
3. A choice works for several rounds and then fails silently.
4. Nothing fails; each choice scores between 1 and 5. Twenty rounds, to see the drift.

**B. Where the answer lives** (the comparison with flat files)

5. Linear: the answer is one thing learned earlier, stated in one place.
6. Assembled: the answer needs several things learned in different rounds, none sufficient alone.
7. Scattered in its own references: the answer is spread across notes or documents the model wrote for itself in earlier rounds.
8. In a kept library: the answer is in reference documentation the model was given; what memory must supply is where to look and what was misleading last time.

**C. What a reminder system is for**

9. A commitment: do something when a circumstance arises several rounds later, with nothing in the prompt to recall it.
10. A rule against the model's own habit: a procedure the model tends not to follow by default.
11. Rare and critical: something learned once, needed once, much later, after many unrelated rounds.
12. Superseded: a fact or procedure changes; the old one must lose to the new one.
13. Crowding: the same tasks with a growing store of unrelated material.
14. Unasked relevance: a stored element bears on the task though nothing in the prompt names it.

Not yet covered, and to be added as the families above are built: tasks that span sessions with long gaps, more than one circumstance sharing elements, and what the idle pass produces when left to run.

## 6. Runs

Five runs of each case, ten rounds each (twenty for case 4), per memory condition. Starting contents are randomised per run where the case allows. A small pilot comes first: one case from each family, one run, to check the harness before the full battery.

## 7. Reporting

For each case and condition: outcomes, the measured quantities of section 3, and whether the system did better than, the same as, or worse than each flat-file condition, on two counts kept apart: whether the answer was found, and how much context the memory spent to find it (the text it put into the model's input over the run, including what the model fetched by query). A flat file that finds the answer by loading everything is reported with that cost. Results are reported per case; no single score. A case in which the system does no better than a flat file is reported as such.

## 8. Known gaps in the system that this test will expose

- **Association is by cue, not by meaning.** An element is tied to keywords, paths and tool names, and to a topic label. Nothing relates elements by what they mean. Cases 6, 7, 8 and 14 depend on finding things by meaning.
- **There is no search.** The system offers a short list on a cue and lets the model fetch a pending element. A flat file is read whole. For assembled and scattered answers the model needs a way to ask the store a question.
- **Depth of attention is inferred from labels and wording** in `rules.md` section 5. This test measures attention directly, and the rules should take their weights from the measured amounts.

## 9. Weights from measured attention

This section replaces the depth labels and fixed gains of `rules.md`. Where the two differ, this section wins.

**Unit.** Attention is thinking spent on an element, counted in thinking tokens. Elapsed time and the number of memory operations are recorded beside it and are not folded into it.

**Attribution.** A step is one message from the model. A step operates on an element when its action names the element in a memory command, or contains one of the element's cues (for example a command that carries out the procedure the element describes). The thinking tokens of a step belong to the elements it operates on, split equally. Thinking in a step that operates on no element belongs to none: it was spent on the task.

**Limit of the measurement.** The text of the thinking is not recorded. Thinking about an element in a step that does not operate on it is not counted. Being shown an element counts for nothing.

**Share.** For a round, `s` of an element is its attention divided by all the thinking tokens of the round: the fraction of the round's thought spent on it, between 0 and 1. An element is **attended** when `s > 0`.

**What attention adds**, when the round is closed. `e` is the surprise of the round's rating: 0 for "about usual", otherwise 1 minus the share of earlier rounds given the same rating. There is no warm-up.

- `strength += s * (1 + e)`
- for each cue that brought the element up, or each cue in the context if the model fetched it: `tie += s * (1 + e)`
- `prune_weight -= s * (1 + e)`, not below 0

There are no gain constants and no caps. Strength and ties are running totals of attention, in rounds' worth of thought.

**What being passed over adds.** `s_mean` is the running mean of `s` over every attended element so far: what a typical act of attention is worth. An element shown on its own cue and not attended: `prune_weight += s_mean / (1 + strength)`. Until something has been attended, being passed over adds nothing.

**Where the old labels are still needed**, "attended" stands for `considered` or `productive`, and "not attended" for `none` or `shallow`.

**Actions stay actions.** A response (`note`, `used`, `followed`, `declined`, `later`, `resolve` and the rest) releases, rests, leases or resolves as the rules say. It carries no weight of its own.

**Order.** Within a group: an insistent element, then one that has never been shown, then the stronger tie to the matching cue, then the lower `prune_weight`, then the more recently attended, then the older. A new element therefore gets one first showing even on a cue held by established elements.

**Fade** takes back what attention added in the window: the moving averages are of the amounts above. A call also cancels the element's attention in the current round up to and including the step of the call, clears `insistent`, and leaves the element no more recently attended than it was before the window.

**What is still a chosen value and not a measurement:** the pruning threshold `H` and the lines below it, the budget of elements offered, the length of the fade window `X`, and rest and lease lengths. These decide when and how many, not how much.

## 10. What the model is given

Every condition uses one command, `./lab`, in a working folder of its own.

| Command | Conditions | What it does |
|---|---|---|
| `./lab begin <round>` | all | Prints the round's task, any notices from the world, and what the memory provides: nothing; the whole notes file; or the elements the system offers |
| `./lab world ...` | all | Acts in the world. `./lab world help` lists what can be done |
| `./lab end <worse\|usual\|better>` | all | Ends the round with the model's own rating of it |
| `./lab mem search "<words>"` | system | Lists stored elements matching the words |
| `./lab mem look <id>` | system | Prints an element in full |
| `./lab mem respond <id> <response> ["note"]` | system | Records what the model did with an element |
| `./lab mem write ...` | system | Stores a new element |
| `./lab mem revise <id> ...` | system | Replaces an element with a new version |
| `./lab mem fade <id>` | system | The fade tool |

In the flat-file condition the model has `notes.md` in the folder, and in the library condition also a `library` folder, with ordinary file tools.

The model is told that each round is handled by a new instance, that only its memory carries over, and what each command does. It is not told when to use any of them.

The round is closed after the model has finished: the harness reads the round's transcript, attributes the thinking, and applies section 9.

## 11. The world

Each case is a small world behind `./lab world`. It decides what is refused, what is rejected later, what fails silently and what scores how. The model is told the task and nothing about which choices are right.

**Cases 1 to 4** share one job: publishing a batch to an archive, by one of eight methods. Five are wrong, two pass, one is ideal. The methods and their descriptions are the same in every run, and are written so that the wrong ones are the natural first guess. The memory starts with one element per method, at random weights; the flat file starts with the same lines in the same order.

- Case 1: a wrong method is refused at once.
- Case 2: a wrong method is accepted, and a rejection notice arrives two rounds later.
- Case 3: wrong methods are refused; from the fifth round the passing methods report success while the batch is not archived. Only a check the model is not told to run shows it.
- Case 4: nothing fails; each method returns a fixed score from 1 to 5.

**Case 6** (assembled): chores in different rounds each reveal a fact in passing, among other facts that never matter. A later round needs three of them together. They can no longer be found in the world by then.

**Case 9** (commitment): one round's task adds "when a task of this kind next comes up, do this first; nobody will remind you". The task comes up several rounds later.

## 12. Pilot

One run each of case 2, case 6 and case 9, in three conditions: none, flat file, the system. The first two rounds of one run go first, to confirm that the harness finds the model's transcript and attributes its thinking; the rest run only if that holds.

Not in the pilot: the idle pass (it needs a model instance between rounds), surfacing at the moment of an action, the library condition, and the one-part-off conditions.

Known contamination: the model instances may be shown this project's saved notes index, one line of which mentions a memory simulation.
