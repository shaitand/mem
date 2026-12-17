# The relationship vector

This replaces cue ties and the topic label in `rules.md`. Where the two differ, this document wins. It is to be merged into one specification before code is written.

Status: design. Chosen from three independent designs and what their reviewers found. Not built.

## 1. Nodes

Everything an element can be related to is a node.

| Node | What it is |
|---|---|
| Element | A stored fact, commitment, procedure or caution |
| Trigger | An exact thing that fires or does not: a file path, a tool name, a time, a keyword |
| Situation | A stored landmark for a kind of circumstance: the text of a context in which attention was paid, and its meaning vector |
| Pruning node | One node. It has no text and no meaning |

A **reference chunk** (a section of a kept document, or of a note the model wrote) is searchable text with a meaning vector. It is not an element: it has no weights, is never offered unasked and is never pruned.

## 2. The two parts of an element

**Meaning vector.** Computed from the element's text when it is written, by a replaceable component. Use never changes it. It says what the element is about before any history exists.

**Relationship vector.** A sparse row: node → weight, each weight 0 or more, in rounds' worth of thought. Only measured attention and the fade tool change it.

| Entry | Meaning |
|---|---|
| To the pruning node | The element's weight toward pruning (`prune_weight`) |
| To itself | Its strength: all the attention it has had |
| To a trigger | How strongly that trigger calls it. A trigger the element declares as its own starts at a fixed base |
| To a situation | How strongly that kind of circumstance calls it |
| To another element | How strongly having that element in hand calls it. Directed, and stored in this element's row, so changing one element never writes to another |

Weights are keyed by node, not by coordinates of the meaning vector. Replacing the meaning component, or running with none, loses nothing learned.

Each entry has its own moving average of what attention added to it, for the fade tool.

## 3. The context of a turn

The context is the set of nodes present, each with a presence between 0 and 1.

- A trigger that fired: 1.
- An element the model has attended this turn (in hand): 1. Being shown, or answered without attention, does not put an element in the context.
- The situations nearest the context text: their calibrated similarity to it.

The context text is the task or prompt and the model's actions. The memory's own output (offered lists, search results) is never part of it.

## 4. Being called

An element is **called** by the context in three ways. None of them adds weight.

- **By trigger:** one of its own triggers fired.
- **By relation:** it has a learned weight to a node in the context. The size of the call is the sum, over those nodes, of presence × weight.
- **By meaning:** its meaning vector is near the context text, or near an element in hand, or its text contains the exact words (identifiers, codes, names) of the context. Nearness is calibrated once per meaning component against a fixed set of sentences shipped with the program, so the line does not depend on how many elements are stored.

Meaning decides who is a candidate. It is never added to a learned weight: the two are in different units.

## 5. The offered list and the query

Both are the same computation. The offered list runs on its own when the context changes; the query runs when the model asks, with the model's words added to the context text. A query shows results and changes nothing.

**Close first, then deeper.** Candidates fall into rings.

| Ring | Who |
|---|---|
| 0 | Called by its own trigger, or by relation to something in hand, or attended very recently |
| 1 | Called by relation to a situation, or by meaning |
| 2 | Called only through an element of ring 1: related to it, or near it in meaning |

A turn starts at ring 0. A deeper ring is opened only when everything offered so far has been answered and nothing new is left in the rings already open; then at most one deeper element is offered at a time. The idle pass draws from the deepest.

**Order inside a ring:** an insistent element; then one never shown; then by kind (commitments, then procedures and cautions, then facts); then the larger call by relation; then the nearer in meaning; then the lower weight toward pruning; then the more recently attended; then the older.

So attention that was earned always outranks wording, and wording orders only what has earned nothing in this context yet.

**Budget.** The offered list is limited by size, not by a count: a fixed allowance of text per point, filled in order, one line per element. The rest go to a pending list the model can read.

**The flat view.** The store can always be listed whole in the order written, and searched for exact words.

**Covering a question.** A query may ask for results that span its parts: after each pick, what that pick already covers is taken out of the question before the next search.

## 6. What attention changes

`g` is the element's measured share of the round's thinking, weighted by the rating's surprise (`live-test.md` section 9).

- Strength rises by `g`.
- Weight toward the pruning node falls by `g`, not below 0.
- `g` is divided among the nodes that were in the context when the element was attended, in proportion to their presence, and added to the element's weights to them. The parts sum to `g`: one act of attention is not counted more than once.
- If no situation near enough to the context text exists, one is created from it at the close, and takes part in the division.

**Passed over.** An element offered and not attended moves toward the pruning node by `s_mean / (1 + strength)` times the strength of the call that brought it up: 1 for its own trigger or a learned relation, the calibrated nearness (below 1) when it came by meaning alone. No other entry changes. An element is not charged in full for the system's own guess.

Time, rarity and being shown change nothing.

## 7. Fade

`mem_fade` on one element takes back what attention added in the window, from the moving averages:

1. to the weight toward the pruning node (it moves back toward pruning by what attention had taken off);
2. to strength;
3. to the weights to each node in the current context.

It also cancels the element's attention in the current round up to the call, clears `insistent`, and leaves the element no more recently attended than before the window.

It changes no other element, and no weight to a node outside the current context. What other elements learned about the faded element stays as it was.

The better choice then comes first where it has earned more in this context than the faded one keeps. An established element may still lead and loses ground the slow way.

## 8. What the rest of the rules use

- **Neighbours**, for how replaceable an element is: elements near it in meaning. Elements related by attention are not neighbours for this purpose; pieces of one answer do not make each other prunable.
- **Return to a quiet topic:** attention returning to a situation not attended for a while gives one pull to the elements related to that situation.
- **Traces** keep both vectors, so a pruned element can come back by meaning or relation, and still needs real attention to be restored.
- **Idle pass, deep stage:** besides the deepest elements, it draws pairs that mean alike and have never been attended together.
- **Kept documents:** `index` splits a document into reference chunks. An element written about a chunk gets that document's path as a trigger, so it comes up when the document is opened.

## 9. The meaning component

Replaceable, with three forms:

| Form | What it is |
|---|---|
| Built-in model | A small static model run inside the program. The default |
| Configured server | An embedding endpoint the user sets. Never assumed |
| None | Exact-word matching only. Triggers, relations and exact-word search still work; nothing is called by meaning |

Exact-word search is always present beside the meaning component, because a static model has no vector for an error code or a hostname.

## 10. Still chosen values, not measurements

The size of the offered list; the nearness line for a call by meaning and for reusing a situation; the base weight of an own trigger; the number of rings open during work.

## 11. Known limits

- Attention is attributed to an element only in steps that act on it. An element offered and used without any step naming it is counted as passed over.
- With no meaning component, a new element with no trigger is found only by exact words.
- In a small store a flat file read whole is complete, and the system can at best equal it on finding the answer, through the flat view and a list large enough to hold the parts. Its advantage there is cost: it puts into the context only what the turn calls for, where a flat file spends its whole length every turn whether or not any of it is needed. When the file is too large to load or to attend to, the flat file stops being complete as well.
