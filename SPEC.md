# Memory and reminder system: specification

This is the whole specification. The system is coded and tested from this document alone.

Status: specification. Nothing here has been built or measured. Section 24 lists every value that is chosen and not measured. Section 25 lists every point this document decided where its sources were open. Section 30 gives the interface of every part.

## 1. What the system is

A layered semantic memory and reminder system for language models. It holds details (facts, commitments) and procedures (procedures, cautions). It is modelled on what meditation shows about the mind.

| What is seen in the mind | What the system does |
|---|---|
| Thoughts intrude without a query | The offered list is computed whenever the context changes. Nothing has to ask |
| The first intrusions are close in time, place and body | Ring 0: a trigger that fired (a path, a tool, a time, a word), what is in hand, what was attended very recently |
| Ignoring an intrusion makes it more intrusive; acknowledging it releases it, even if only to say "later" | No response makes an element insistent. Any response releases the occasion at once. `later` puts the element on a lease |
| Intrusions then come more slowly and from deeper | A deeper ring opens only when everything offered has been answered, and then gives one element at a time |
| Eventually deep material surfaces, and insight comes from there | The idle pass reviews what no context calls, and pairs that mean alike and were never attended together |

The system is a finished product, not an experiment. It stands alone: it needs no service on the machine and assumes none.

## 2. Principles

1. **Attention, not access.** Showing an element never strengthens it. Only the thought the model spends on it counts.
2. **Attention is value, regardless of sign.** Thought spent on an element adds weight to it whether the outcome was good or bad. Sign is stored apart (section 14, valence).
3. **Any response releases the occasion.** Attention is measured afterwards. It never holds an element open.
4. **Procedures are considered, not enforced.** Who wrote an element changes nothing and is not recorded. Nothing is blocked, delayed, approved or denied. There is no person in the loop and no inbox. Where an action is observed, it is only observed and recorded: no rule reads the observation. An unwanted pattern is retrained by replacement: a better choice earns attention and comes first.
5. **Time and rarity change no weight.** Time only ends a rest, a lease or a cooling off, expires a trace, and decides which deep elements the idle pass looks at first. An element that is never called again is not moved toward pruning, beyond the one idle nudge owed for a cooling off that had already happened.
6. **The fade tool is an undo.** It takes back whatever attention added to one element during the recent window (section 15), and nothing more. It exists so that a better choice for the same circumstances comes before the element, not to erase the element.
7. **Attention is measured, and kept apart from actions.** Attention is thinking a real model spends on an element. A response is an action: it releases, rests, leases or resolves, and carries no weight. An action in the world never counts as attention. The model decides what to think about, look up, write and fade.
8. **Meaning decides who may be called; attention decides who comes first.** A declared trigger also decides only who may be called. A nearness in meaning and a learned weight are in different units. They are never added together and never compared with each other.
9. **Replacing the meaning component loses nothing learned.** Learned weights are keyed by node. Replacing the component, or running with none, leaves every one of them as it is.

## 3. Words

One vocabulary is used throughout.

| Word | Meaning |
|---|---|
| Element | A stored fact, commitment, procedure or caution |
| Node | Anything an element can be related to: an element, a trigger, a situation, or the pruning node |
| Trigger | An exact thing that fires or does not: a keyword, a path, a tool name, a time |
| Situation | A stored landmark for a kind of circumstance: the text of a context in which attention was paid, and its meaning vector |
| Pruning node | One node. It has no text and no meaning |
| Reference chunk | A section of a kept document or of a note. Searchable text with a meaning vector. Not an element |
| Note | A file the model writes inside the allowed folders and indexes (section 18) |
| Meaning vector | A vector computed from text by the meaning component. Use never changes it |
| Relationship vector | An element's row of weights, keyed by node. Only measured attention and the fade tool change it, with the named exceptions for the weight toward the pruning node (section 23, rule 3) |
| `prune_weight` | The weight toward the pruning node |
| Strength | The weight of an element toward itself: all the attention it has had |
| Context | The nodes present in a turn, each with a presence from 0 to 1 |
| In hand | An element with measured attention in this turn, as of the latest report, that has not been answered as not used in it (section 7.3) |
| Call | The context calls an element by trigger, by relation or by meaning, or through ring 1. Recency is not a call. A call adds no weight |
| Full call | A call in which one of the element's own triggers fired or `rel` is above 0 (section 8) |
| Ring | How deep a call is: 0, 1 or 2 |
| Round | The unit that is rated: `N_ROUND` turns of one session |
| Occasion | The first showing of one element within one turn, or the model reaching the element itself |
| Response | An action the model takes on an element. It carries no weight |
| Attention | Thinking spent on an element, measured |
| Measured | An occasion with attention above 0, whether or not a fade call cancelled it |
| Attended | An occasion with attention that counts above 0 (section 13, step 3); an element in a round with such an occasion |
| Passed over | Called, offered, and not attended |

"Fade" names only the tool `mem_fade`.

What three older words became: a *cue* is a trigger. A *tie* is one weight in the relationship vector. A *topic* is gone: how replaceable an element is comes from its neighbours by meaning, and what a returning circumstance pulls back comes from weights toward a situation.

## 4. Clock and units

- **Step:** one reply of the model within a turn (section 11, Reading a transcript). Steps are numbered from 1 within the turn. One step can make several commands and actions.
- **Turn:** one input and the model's work on it. In a long run, each further `T_CALLS` actions start a new turn with the same input text. A turn belongs to one session. Turns are numbered across the whole store in the order they open; the store process gives the number from a counter it rebuilds at start as the largest stored turn number plus 1. Opening a turn first closes any turn the session still has open.
- **Action:** something the model does in the world: a tool call that is not a memory command.
- **Memory command:** any operation of this program asked for by the model (write, look, search, respond, revise, fade, list, pending, rate, index, idle). Section 30 says how one is told from an action.
- **Point:** a moment in a turn at which the offered list is computed. There are three: the **prompt point** (the turn opens), an **action point** (before each action), and a **response point** (the reply to each response).
- **Session:** one run of a harness from start to exit.
- **Round:** `N_ROUND` consecutive turns of one session. The round carries the rating, the surprise `e` and the reach of a fade call's cancel. In section 29 a round is one turn. Rounds are numbered across the whole store in the order they close. `now` is `rounds_closed + 1`.
- Every "recent", "last" and "per" below is counted in turns, rounds or occasions, never in wall time. The one use of wall time is closing a turn its session abandoned (section 22).
- **Occasion:** the first showing of one element within one turn. A memory command that names a live element which has no occasion in the turn also opens one at that step: the model reached the element itself. An action never opens an occasion. An occasion is **released** at the first response: the element is not presented again in that turn. It is **closed** at the end of the turn (section 13). One record is written per occasion (section 21). Occasions, rests, being in hand and every other per-turn condition are keyed by `node`, not by version.
- **Showing kind:** `called` (the offered list brought it; the ring and the way are recorded), `fetched` (the model reached it itself: by a look, a response, a revision, a write or a fade call that names it), or `recent` (offered through recency).
- **Attention is in thinking tokens.** A **share** is a fraction of the thinking of the occasion's own turn, from 0 to 1. Every learned weight is a running total of shares: it is in turns' worth of thought, whatever `N_ROUND` is.
- **Numbers.** Every weight, average and share is an IEEE 754 double. Thinking amounts are whole numbers. Wherever several values are accumulated the order is fixed (section 20.1). The export writes a double as the shortest decimal that reads back to the same value.
- **Characters.** A character is one Unicode scalar value. A cut never splits a combining sequence.

## 5. What is stored

Everything is in one store (section 22). Each quantity below has one home.

### 5.1 Nodes

| Node | Identity | Stored with it |
|---|---|---|
| Element | `node`: an id shared by all versions of the element (section 19) | Section 5.2 |
| Trigger | Its type and pattern | Section 5.4 |
| Situation | An id | Section 5.5 |
| Pruning node | One fixed id | Nothing |

### 5.2 Element fields

| Field | Applies to | Starts | Meaning, and what changes it |
|---|---|---|---|
| `id`, `node` | all | given | `id` names one version; `node` names the element across versions. An id of a superseded version given in any command is taken as the node's current version |
| `kind` | all | given | `fact`, `commitment`, `procedure`, `caution`. Every rule that names procedures applies to cautions too |
| `gist`, `body` | all | given | `gist` is the one line that is offered, at most `GIST_MAX` characters, with no line break; `body` is loaded on request, at most `BODY_MAX` |
| `triggers[]` | all | given | The element's own triggers (section 5.4), at most `TRIGGERS_MAX` |
| `when`, `do`, `why` | procedure, caution | given | Situation, action, and the outcome it serves. `why` is one line of at most `WHY_MAX` characters. `when` is read by no rule apart from the meaning vector (section 6.2) and the exact-word index (section 6.4) |
| `check` | procedure, caution; optional | given | One observation that tells whether `do` was carried out (section 12), with `expect` = `seen` or `not_seen`. Observed and recorded; no rule reads the result |
| `sources[]`, `prev` | all | given | What this element was derived from: for an element, its node; for a reference chunk, its identity (section 18) and the hash of its text when this element was written or revised. `prev` is the version it supersedes; it is for the record and no rule reads it |
| `meaning`, `meaning_by` | all | computed at writing | The meaning vector and the id of the component that made it (section 6). Changed only by a revision of the text or a change of component |
| Relationship vector | all | section 5.3 | The row of weights |
| `settle_base` | all | starting `prune_weight` | `prune_weight` when the element was last settled (section 15) |
| `before_window` | all | empty | `last_attended` and `recent_from` as they stood when the first attention since the last fade call on the element, or since it was written, was counted (sections 13, 15) |
| `v_for`, `v_against` | all | 0 | Counters (section 14, valence) |
| `salience` | procedure, caution | 0 | 0, 1 or 2 (section 14) |
| `sal_n`, `sal_seen[]` | procedure, caution | 0, empty | Called occasions since salience last changed, and miss or not for the last `SAL_WIN` of them |
| `state` | all | `active` | `active`, `leased`, `standing`, `resolved`, `superseded`, `pruned`. The first three are **live**. Apart from `superseded`, the state belongs to the node |
| `lease_until`, `lease_trigger`, `lease_c` | all | empty | When a lease ends: a round number, and optionally a trigger. `lease_c` is set only by cooling off (section 13) |
| `form` | all | `full` | `full`, `gist` or `stub`: what stage D has deleted and a revision has not since given back (sections 16, 19) |
| `unanswered`, `unanswered_c`, `unanswered_top`, `miss_run` | all | 0 | Consecutive called occasions that were not attended; the sum of their call strengths; the largest of them; how many of them were misses (section 13). "The counters" below means these four |
| `insistent` | all | no | Set when a `called` occasion ends with no response and was not attended. Cleared by any response, by a fade call and by an attended occasion |
| `flagged`, `flag_strength`, `cooled_n` | all | no, 0, 0 | Set by cooling off (section 13); read by the idle pass |
| `na_run` | all | 0 | Answers that say the element was not used, one after the other: `not_applicable`, `note`, or an answer that does not fit its kind (section 12). Kept by seat, with the fields of the view (section 31.4) |
| `na_warned` | all | no | Set when the element's run of such answers was shown to the model to look back at, alone or in a pattern (section 14.1). Cleared by a fade call on it, by a judgment of an answer to it, and by any answer to it that says it was used. While it is set, an answer of `not_applicable` or `note` given to it together with others gives it no rest (section 12). Kept by seat |
| `supposed` | all | none | The situations it is tied to by an example the model gave, and that have not yet been met (section 14.2). Kept by seat |
| `last_note` | all | empty | The last non-empty note given with a response |
| `created`, `last_attended`, `last_reviewed` | all | `now`, empty, empty | Rounds of creation, of the last attended occasion, of the last idle review. `created` stands in where the others are empty |
| `recent_from` | all | `now` | Round of creation, or of the last attended occasion whose showing kind was not `recent` and whose answer did not say the element was only seen (section 13) |
| `last_shown`, `last_slow` | all | empty | Turn of the last showing of any kind; round of the last showing as a slow return or as `recent` (section 9) |
| `time_fired` | commitment | empty | Round in which its time trigger last fired |
| `checked_weight` | all | starting `prune_weight` | `prune_weight` when stage D last ran (section 16) |
| `pruned_at` | all | empty | The round in which stage D made the element `pruned`. Emptied by a regret |

Nothing records who wrote an element.

### 5.3 The relationship vector

A sparse row: node, weight. Each weight is in turns' worth of thought, with no cap. Each weight is 0 or more, except the weight toward the pruning node, which may be below 0: attention moves an element away from the pruning node without limit. Each entry has its own moving average `(avg, n)` of what attention added to it, with a mark `passed` (section 15).

| Entry | Name | Starts | Raised by | Lowered by |
|---|---|---|---|---|
| To the pruning node | `prune_weight` | 0, or a value given at writing | A charge on a called occasion (section 13); the owed idle nudge (section 17); the fade tool | Attention (section 14); a pull on return to a quiet situation (section 13), which never takes it below 0. Its average, `away`, holds falls, not gains |
| To itself | strength | `S0` | Attention | The fade tool, not below 0. Its average is called `gain` |
| To a trigger | | 0. Made when the element is written or revised for one of its own, or when attention first adds to it | Attention | The fade tool, not below 0 |
| To a situation | | 0, made when attention first adds to it | Attention | The fade tool, not below 0 |
| To another element | | 0, made when attention first adds to it | Attention | The fade tool, not below 0 |

The entry to another element is directed and lives in this element's row. Changing one element never writes to another's row. An entry to a node that no longer exists is left in place and does nothing. Rows can be found by the node an entry points at (section 22.1, rule 11).

### 5.4 Triggers

A trigger is identified by its type and pattern. Elements that declare the same trigger share one node. A declared trigger says where the element may be called. It carries no weight of its own.

| Type | Pattern | Fires when |
|---|---|---|
| Keyword | A word or phrase | It appears in the turn's input text as whole words, without regard to case. Tested at the prompt point |
| Path | A glob, or a literal path | It matches a path written in the input text (prompt point), or a path of an action (that action's point) |
| Tool | A tool name | It equals the name of an action (that action's point) |
| Time | A round number. Commitments only | `now` has reached it. It fires in the first turn opened after that, and then in the first turn opened in each later round. `time_fired` records the round |

A trigger that fired stays in the turn's context to the end of the turn.

**Paths.**

- A path is stored and compared in normal form: absolute, taken against the session's working folder, `.` and `..` removed by text alone, `/` as separator, and on Windows compared without regard to case. No link is followed and no file is looked for.
- The paths of an action: the configuration maps each tool to the names of its path arguments (`path_args`, with defaults for the packaged harness). In addition every run of non-space characters in an action's argument values that holds `/` or `\` is tried as a path of that action.
- In input text, a run of non-space characters that holds `/` or `\` is a path.
- Globs: `*` within one segment, `**` across segments, `?` one character. Nothing else is special.
- A trigger made from a document's path (section 18) is a literal path, compared for equality.

### 5.5 Situations

| Field | Starts | Changed by |
|---|---|---|
| `id` | given at creation | never |
| `input_text`, `action_text` | The two parts of the context text it was made from (section 7). One made from an example (section 14.2) has the example as its input part and no action part | never |
| `vector`, `vector_by` | Computed at creation | A change of meaning component only (section 6.6) |
| `created` | `now` | never |
| `last_attended` | `now` | Section 13, step 8 |

A situation is never moved, merged or deleted.

### 5.6 Reference chunks and documents

Section 18. A reference chunk has its text, a hash of its text, a meaning vector with the id of the component that made it (`meaning_by`), and a place in a document. It has no relationship vector. A document has its path, a hash of the whole file, whether it lies in a kept folder, and a mark set by an action that touched it.

### 5.7 Store-wide values

All in one row of the store.

| Value | Starts | Changed by |
|---|---|---|
| `H`, the horizon | 1.0 | A regret, and a trace that expires with none (section 16). Nothing else |
| `s_mean`, `s_count` | 0, 0 | Section 14, step 4 |
| `spoken_mean` and its count | 0, 0 | The close of a measured turn that carries words of the user's own (section 11, "Share"). Kept by seat, beside `s_mean` |
| `rounds_closed` | 0 | Each round close adds 1 |
| `seq` | 0 | Section 22.1, rule 7 |
| `rated_better`, `rated_worse` | 0, 0 | Each rated round |
| `last_idle` | 0 | `rounds_closed` at the end of the last idle pass |
| `meaning_by` | set at install | A change of meaning component |
| The rating window | empty | The last `RATE_WIN` ratings, oldest dropped |
| Calibration | per component | Section 6.3. For a configured server, also the vectors of the first eight calibration sentences (section 6.1) |

### 5.8 Session, turn, round, rest and pass records

| Record | Fields |
|---|---|
| Session | `id`; turn count (starts 0); its open round; ended or not; the wall time of its last request (read only by section 22.1, rule 9); whether it has been told in full how to answer (`told`), and `heard`: the turns that left an element unanswered since, whether it has read the rating question and the look-back instruction in full, and the rounds asked for a rating and closed with none since (sections 9.3 and 14). Each of the three is set when a point that carried the full text is confirmed shown (section 9.4), and the point keeps which it carried |
| Turn | Number; session; input id and segment; `input_text`; the list of actions (name and argument text, in order); each point, with its id, the context (each node and its presence) at it and whether it was confirmed shown; the context at the close; the elements called while at rest; total thinking; measured or not; the attention method; whether it counts toward its round (`worked`, section 14); whether it went on with the input the session already had (`went_on`, section 12); how many of its showings were dropped as not shown (section 9.4) |
| Round | Number (given at its close); session; its turns, and how many of them count toward `N_ROUND` (`worked`; a round opened before 0.2.9 has no such count, and every turn of it counts); a rating held until its last turn closes; rating; `e`; total thinking; the four counts of section 14.1 |
| Rest | Element node; session; `rest_until`: that session's turn count at which the rest ends. One per element and session |
| Pass | An id; the stored selection, in order; the reviews done; open or ended; the turn set aside, if any |

### 5.9 Pairs

| Field | Starts | Changed by |
|---|---|---|
| The two nodes | given | never |
| Nearness | computed | A recompute |
| `last_drawn` | empty | The round of the pass that drew the pair |

The pair set is made as section 17 says.

## 6. Meaning

### 6.1 The meaning component

A replaceable function from text to a unit vector, with an id. Three forms.

| Form | What it is |
|---|---|
| Built-in | A small static table of token vectors, shipped with the program and checked against its recorded hash when loaded. Text is split into tokens, their vectors are averaged, and the result is scaled to length 1. This is the default |
| Configured server | An embedding endpoint the user sets. No address is built in. The program contacts no address that is not written in its configuration |
| None | No meaning vectors |

A returned vector that is not finite, or not of the component's length, is refused and treated as missing.

**The configured server.**

- It is called with `POST <address>` and the body `{"model": <name>, "input": [<text>, ...]}`, at most `EMBED_BATCH` texts, and must answer `{"data": [{"embedding": [..]}, ...]}` in the same order within `EMBED_TIMEOUT`.
- A key, if any, is read from the environment variable the configuration names. It is never stored or logged.
- A failure is: no answer in time, a status other than 200, a wrong count, or a vector that is not finite or not of the stored length.
- The component id is the address, the model name and the vector length. For the built-in table it is the table's hash.
- The vectors of the first eight calibration sentences are stored at install. When the store process starts, and every `MEANING_CHECK` rounds, they are asked for again. A cosine below 0.999 to a stored one is a change of component: the system runs as with none until `mem recompute` is run.

### 6.2 What gets a meaning vector

| Thing | Text used |
|---|---|
| Element | `gist`, then `when`, `do`, `why` where it has them. Not `body`. A stub or trace keeps the vector it had when its text was cut; on a change of component it is recomputed from the text it still has |
| Reference chunk | Its heading path and its text |
| Situation | Section 7.2 |
| Context of a point | Section 7.2 |
| Query | The words of the query |

### 6.3 Calibrated nearness

Cosines differ from one component to another, so no rule reads a cosine. Every rule reads a **nearness** from 0 to 1.

The program ships a fixed calibration file of `CAL_PAIRS` pairs of sentences. The two sentences of a pair say the same thing in different words. Different pairs are about different things. The file is part of the release and is checked against its recorded hash.

When a component is installed or replaced:

1. Compute the vector of every sentence in the file.
2. `c0` is the `CAL_PCT` percentile of the cosine between sentences of different pairs: the level that unrelated sentences rarely reach.
3. `c1` is the median cosine between the two sentences of a pair: the level a paraphrase usually reaches.
4. If `c1 - c0 < CAL_MIN_GAP`, the component cannot tell meanings apart. It is refused, and the system runs with none until another is set.
5. `c0`, `c1`, the component id and the file's hash are stored.

`near(a, b) = clamp((cos(a, b) - c0) / (c1 - c0), 0, 1)`. Two vectors made by different components are never compared: nearness is then 0.

The lines below are fixed numbers on this scale. They do not depend on how many elements are stored.

| Line | Used for |
|---|---|
| `NEAR_CALL` | A call by meaning; a situation being present; a pair that means alike |
| `SIT_REUSE` | Reusing a situation |
| `NEAR_ALIKE` | Being a neighbour (section 16) |
| `NEAR_QUERY` | Being a result of a query |

### 6.4 The exact-word index

Always present, whatever the component, because a static table has no vector for an error code or a hostname.

- **Words.** Text is lower-cased and split into words: unbroken runs of letters, digits and `_`. Words in the shipped stop list are dropped.
- **Identifying words.** An unbroken run of non-space characters, with punctuation trimmed from its ends, of at least `ID_MIN` characters, is an identifying word when it has an inner `_ - . / \ : @ #`, or a capital after a lower-case letter, or both a letter and a digit, or is all capitals, or is a run of at least `ID_DIGITS` digits, or is one run written between backticks. A shorter run of digits is not one. Words between double quotes are not, for that reason alone. A stop-list word never is. Examples: `ERR_CONN_42`, `db-prod-03.internal`, `src/auth/login.rs`, `parseHeader`, `HNSW`, `404`.
- **What is indexed.** For an element: `gist`, `body`, `when`, `do`, `why`. For a reference chunk: its heading path and text. The index maps each word and each identifying word to the elements and chunks that hold it. An identifying word is indexed whole and also by its words.
- **Unasked.** An element is called by exact words when an identifying word of the context text (section 7.1) is, as the same whole run compared without regard to case, an identifying word in the element's own text. Its parts do not count. Ordinary words do not call an element unasked.
- **Asked.** A query matches every word and identifying word it contains (section 10).

**How exact words combine with meaning.** A call by exact words counts as a call by meaning with nearness `EXACT_NEAR`. The nearness of an element at a point is the largest of: its nearness to the context vector, its nearness to each element in hand, and `EXACT_NEAR` if exact words call it. That one number decides candidacy against `NEAR_CALL` and is one key in the order. It is never added to a learned weight.

### 6.5 Each form of the component

| Form | Behaviour |
|---|---|
| Built-in | Everything in this document |
| Configured server | The same. If the server fails at a point (section 6.1), that point runs as with none. An element written while it is down has no meaning vector until `mem recompute` fills it in. No weight changes because of a failure |
| None | Nothing is called by meaning except by exact words. No situation is found or created; stored situations and the weights toward them are kept and do nothing. Triggers, relations to triggers and to elements in hand, the exact-word index, the query by exact words, the flat view, and every rule about attention work as written. No element has neighbours, so every element is treated as a sole carrier (section 16). The idle pass draws no pairs |

### 6.6 Replacing the component

What changes: nothing learned. Every relationship vector and every moving average stays as it is, bit for bit. So does every store-wide value except the component id and the calibration. Charges already made from the old component's nearness stay as they are.

What is recomputed, by `mem recompute`, in this order:

1. The calibration (`c0`, `c1`) and the component id, written first.
2. The vector of every situation, from its stored `input_text` and `action_text`.
3. The meaning vector of every element and trace, from its present text.
4. The meaning vector of every reference chunk, from its stored text.
5. The pairs that mean alike (section 17). The pair set is replaced; a pair that is still in it keeps its `last_drawn`.

Until a vector has been recomputed it belongs to the old component and has nearness 0 to everything new. If `mem recompute` stops part-way, the vectors not yet recomputed keep the old id, and running it again recomputes only those.

While any stored situation has a `vector_by` different from the store's `meaning_by`, no situation is found or created: the turn close runs as with no component for situations. The health check reports a recompute that is owed.

Which situations a context is near may shift after a replacement; the weights toward each situation do not.

## 7. The context of a turn

### 7.1 The context text

The context text has two parts.

| Part | What it holds |
|---|---|
| Input text | The text the turn was opened with: the prompt, the task, a notice from the world. Whatever the harness passes when it opens the turn. Cut to its first `CTX_INPUT` characters |
| Action text | For each of the last `CTX_ACTIONS` actions of the present turn, the action at the present point included: the tool's name, then each scalar argument value in the order the harness gives them, values only, separated by one space, with no quoting added. Cut to `CTX_ACTION` characters each |

Never part of the context text:

- anything this program printed: offered lists, the pending list, results of a query or a look, replies to memory commands;
- memory commands and their arguments, the words of a query included. An invocation of this program inside another command line is cut out of the action text;
- the results of actions;
- the model's thinking and its prose;
- any text the configuration lists under `context_strip`.

Everything this program prints for the model is wrapped in a frame (section 9.3). Before text is taken into the context text, and before any cut, every framed block found in it is removed: each opening marker, wherever it stands, through the next closing marker. An opening marker with no closing marker is left as text. So the memory's own output cannot enter even if a harness passes it back.

### 7.2 The context vector

`u_in` is the meaning vector of the input text. `u_act` is the meaning vector of the action text. The context vector is `u_in + u_act` scaled to length 1. A part that is empty is left out. If the two parts together hold fewer than `SIT_MIN_WORDS` words, or the component is none, there is no context vector at that point: nothing is called by nearness to the context and no situation is found.

A situation's vector is made the same way from its two stored parts.

### 7.3 The nodes present

The context is the set of nodes present, each with a presence from 0 to 1. A node once present stays to the end of the turn.

| Node | Presence | From when |
|---|---|---|
| A trigger that fired | 1 | The point at which it fired |
| An element in hand | 1 | The moment both hold: a step that operates on it has been reported with an amount above 0 (section 11), and the command by which that step names it has been applied. Being shown, or answered without attention, does not put an element in hand. A fade call does not take it out. An element answered `not_applicable` in the turn is not in hand from that answer on, whatever thought the answer took: it has no bearing on the work, so it is no part of what the work is, and it calls no other element to mind. Nor is an element in hand by an occasion that a judgment of section 14.1 opened: that thought is about an earlier turn. The same holds for an element answered `note`, or with an answer that does not fit its kind (section 12): it was seen, and is no part of the work |
| A situation | Its nearness to the context vector, taken at each point; the largest so far in the turn is kept | The first point at which that nearness reaches `NEAR_CALL` while fewer than `SIT_K` situations are present |

A further situation becomes present only while fewer than `SIT_K` are present. Candidates are taken nearest first, the lower id first where two are equally near. The situation reused or created at the close (section 7.4) is added beyond `SIT_K`. The nearest situations are found by comparing the context vector with every stored situation vector.

The pruning node is never in a context.

### 7.4 Reusing and creating a situation

At the close of a turn in which at least one occasion is measured, and there is a context vector:

1. Find the stored situation nearest the closing context vector.
2. If its nearness is at least `SIT_REUSE`, it is reused: it is present in the turn's final context with the larger of its presence so far and this nearness, whether or not it was among the `SIT_K`.
3. Otherwise a new situation is created from the closing context text. It is present in the turn's final context with presence 1.

A situation is therefore created only where attention was paid, and only where no stored situation already stands for the circumstance.

## 8. Being called

An element is called by the context in three ways, and in a fourth through ring 1. None adds weight. Calls are worked out for every stored element and trace, whatever its state.

| Way | Condition | Size |
|---|---|---|
| By trigger | One of its own triggers fired, or a trigger fired to which its row has a weight above 0 | The sum of the row's weights to the triggers that fired |
| By relation | The row has a weight above 0 to an element in hand or to a situation present | The sum of presence × weight |
| By meaning | Its nearness (section 6.4) is at least `NEAR_CALL` | Its nearness |

For an element `i` at a point:

- `own_i` holds when one of its own triggers has fired in the turn.
- `trig_i` = the sum of `row_i[k]` over fired triggers `k`.
- `hand_i` = the sum of `row_i[j]` over elements `j` in hand, `j` not `i`.
- `sit_i` = the sum of `presence_S × row_i[S]` over situations `S` present.
- `rel_i = trig_i + hand_i + sit_i`: what the element has earned in this context.
- `near_i` = its nearness.
- The call is **full** when `own_i` holds or `rel_i > 0`.
- The element is **recent** when `recent_from >= now - RECENT`.

**Recency is not a call.** An element is called at a point when one of the three ways holds for it, or when it is in ring 2. Rings are given to every element that is called or recent: each is in the first ring whose condition it meets.

| Ring | Who |
|---|---|
| 0 | `own_i`; or `trig_i > 0`; or `hand_i > 0`; or, with none of these, it is recent and `last_slow < now` (an empty `last_slow` counts as earlier) |
| 1 | `sit_i > 0`; or `near_i >= NEAR_CALL` |
| 2 | Not in ring 0 or 1, and called through an element of ring 1: its row has a weight above 0 to one of the first `RING1_FRONT` elements of ring 1, or its meaning vector is at least `NEAR_CALL` near to one of them. The first `RING1_FRONT` are counted in the order of section 9.2 over all called elements of ring 1, whether or not they can be offered. For the order, the `rel` of a ring 2 element is the sum of those weights and its `near` is the largest of those nearnesses |

An element in ring 0 by recency alone is shown with kind `recent`. Such a showing cannot be passed over. If nothing calls the element, it keeps no rest alive.

**Call strength.** Each showing has a strength `c`, used only for the charges of section 13. First that applies.

| The showing | `c` |
|---|---|
| Kind `recent` or `fetched` | 0 |
| A full call: the element declared this place or has earned attention in this context | 1 |
| Ring 1 by meaning alone | `MEANING_CHARGE × near_i` |
| Ring 2 | 0 |

An element is not charged in full for the system's own guess.

## 9. The offered list

The offered list runs on its own at every point.

### 9.1 Who can be offered

An element that is called or recent can be offered at a point when all of these hold:

- it has no occasion in this turn;
- no rest is in force for it in this session;
- it is `active`, and in work: `prune_weight < F_WORK × H`.

Four exceptions:

- **Slow return.** A called element that is `standing`, or `active` and out of work, or a trace (section 16), can be offered at most once per round (`last_slow`). It keeps the ring its call gives it and comes last in that ring.
- **Recent.** Recency adds one showing per round and takes none away. A showing made through recency has kind `recent` and `c = 0`, whatever else calls the element, and sets `last_slow = now`. For the rest of that round recency is ignored: the element is placed by its calls like any other, with showing kind `called` and the `c` of that call.
- **A commitment whose time has come.** On the turn its time trigger first fires it can be offered whatever its `prune_weight`, and a lease or `standing` state ends.
- **A cooled-off element.** An element whose lease has `lease_c` below 1 can be offered at a point where its call is full. The lease then ends and it is `active`. Being passed over on the system's own guesses does not silence an element where its own trigger, an element in hand or a situation it has earned calls it. A lease with `lease_c = 1`, or one set by `later`, holds against every call.

**A turn a notice opened is held.** A turn that carries no words of the user's own (section 11) and has made no action is *held*. At a point of a held turn an element can be offered only where a trigger of its own fired, as a `called` showing; every other element waits, whatever ring it is in, and so do the frames that follow the list at a prompt (section 9.3). The turn's first action releases it: the point of that action has the allowance of a prompt point and carries those frames. A command of the memory's own is no action and releases nothing.

- The reason. A session that runs for long is opened again and again by notices that ask for no work: a job finished, a message arrived. A list offered there is called by the words of the notice and by what was lately attended, not by any work, and each element of it still asks for an answer. Where most turns are notices, most of what the memory costs is spent on turns in which nothing is done.
- What a trigger of its own calls is kept, because a notice can be the very occasion an element was written for: "say nothing when a background job reports" is of use only there.
- Nothing is lost by the wait. What was held is offered at the first action, when there is work for it to bear on; a turn that makes no action closes with nothing charged, since nothing was shown.
- `mem why` says of an element held this way that the turn is held (section 33.1).

### 9.2 Order inside a ring

First that differs decides.

1. An element that is not a slow return, before one that is.
2. An insistent element.
3. An element never shown (`last_shown` empty).
4. A commitment whose time trigger fired in this turn.
5. The larger `rel`.
6. By kind: commitments, then procedures and cautions, then facts.
7. The nearer in meaning (`near`).
8. The lower `prune_weight`, a value below 0 counting as 0.
9. The more recently attended.
10. The older, then the lower id.

Strength is never used here. Keys 5 and 7 are compared one after the other, never added. So attention that was earned always outranks kind and wording; these order only what has earned the same in this context. A new element gets one first showing even where established elements hold the context. An insistent element goes first until any response releases it: that is key 2, and it stands above what was earned.

### 9.3 The frame and the allowance

**The frame.** Everything this program prints for the model is inside a frame. A frame opens with `<memory KIND>` and closes with `</memory>`, each on a line of its own. `KIND` is one of `offered`, `pending`, `search`, `look`, `list`, `review`, `answers`, `rate`, `idle`, `reply`, `why`. A frame marks its lines as stored notes to be considered; the lines in which the program itself tells the model what to do are marked as that (below, and sections 12, 14 and 14.1). Before stored text is printed inside a frame, every `<` in it is written `&lt;`, and in a one-line field line breaks and control characters become one space.

**The allowance.** The offered list is limited by size, not by a count. At the prompt point the allowance is `ALLOW_PROMPT` characters; at any other point, `ALLOW_POINT` characters.

- One line per element: its id, its kind, its gist, and for a procedure or caution its `why`. A stub or a trace is its gist alone. A line is cut to `LINE_MAX` characters.
- Lines are taken in order while they fit. The first line that does not fit ends the list; no later, shorter line is taken in its place.
- The list is printed in a frame of kind `offered`. The frame is not counted.
- When the pending list (section 9.5) is not empty, a last line inside the frame, not counted in the allowance, reads `<n> more wait their turn and need no answer; mem pending lists them`. The line is printed with a list, and where a turn's work opens also where nothing is offered: at the prompt point of a turn that is not held (section 9.1), and at the first action of one that was. At any other point a frame that would hold this line alone is not printed: how many wait was said where the work opened, and a frame at every call that says only that is read for nothing.

**The instruction on how to answer.** An offered frame that carries at least one element to answer opens with one line of the program's own, before the elements and not counted in the allowance. In full it reads:

```
Harness system instruction (you must follow it): answer each element here with mem_respond, in the reply where you weigh it, and answer truly. `not_applicable` only when it has no bearing on this work; `later` when it bears on the work and you want it back without breaking off now; `declined` when it applies and you choose otherwise. One that keeps coming up where it has no bearing: fade it with mem_fade. A missing or untrue answer teaches this memory wrongly, and you learn less from your own experience.
```

**Said once, then shortly.** The line is printed in full in the first offered list of a session that reaches the model: the list of a point confirmed shown (section 9.4). From there the session is `told`, and the line is printed as:

```
Harness system instruction (you must follow it): answer each with mem_respond, truly.
```

The full line returns in two cases, and is short again once the list that carries it has reached the model.

- **After `TOLD_AGAIN` misses.** A turn that closes with an element offered for an answer and left with none is a miss, and the session counts them (`heard.missed`) from the last time the line reached the model in full. At the `TOLD_AGAIN`th the session is no longer `told`. A turn in which everything was answered does not set the count back: what is counted is how often the short line was not enough. One miss is not a sign that the instruction is lost, and the whole line after every one was the noise the short line was made to end; a model that keeps missing has lost it, and is told again. A turn closed as abandoned says nothing either way.
- **After a compaction.** When the harness says that it has shortened the session's context (`compacted`, section 30.5), what was said in full may no longer be in front of the model. The session is not `told`, and everything it had `heard` is forgotten: the counts of this section and of section 14 start again, and the line that an idle pass is due may be said once more. The full line is longer than the whole allowance of an action point, and it was printed with every list: the model read more of the program than of the memory. The short line keeps the opening words that make it an instruction. Every rule of answering stays in front of the model for the whole session in what the tool server says (section 30.6), and an answer that is wrong in kind is put right in the reply to it (section 12).

**Shown for recall.** An element shown as `recent` (section 8) is called by nothing in the work: it is among what the work was lately about. It is printed after the elements to answer, under a line of its own:

```
Shown for recall, no answer needed:
```

A frame that holds only such elements has no instruction line. No answer is asked for because none was ever needed: a `recent` showing left with no answer is charged nothing, is never `insistent`, holds back nothing of ring 1 (section 9.4), and does not bring the full instruction back. An answer given to one is taken as any answer is.

- The full line says four things: that it is an instruction of the harness and must be followed, which answer is the true one where answers are most often given wrongly, that an element which keeps coming up where it does not belong is to be faded (section 15) and not only set aside each time, and what a wrong or missing answer costs the model itself. A frame that offers nothing, the pending note alone, has no such line: nothing in it asks for an answer.
- What must be followed is the answering: that each element is answered, in the step where it is weighed, with the answer that is true (section 12). What a procedure or caution says is still something to weigh and not an order (section 2), and `declined` is one of the true answers.
- Every line in which the program itself tells the model what to do opens with `Harness system instruction (you must follow it): `. No stored text can pass for such a line. In an offered frame each line of an element opens with its id and kind. Wherever else stored text is printed, a body in a `look` frame or a part of a document, a line of it that opens with the words `harness system instruction`, in any case and whatever stands before them that is neither a letter nor a digit, is printed with `(stored text) ` in front.
- The tool server says the same once for the session, with every answer and when it is the true one (section 30.6).

Three other frames can follow the offered list at the point where a turn's work opens, which is the prompt point of a turn that is not held and the point of the first action of one that was (section 9.1), in this order. None is counted in the allowance, and none waits for anything: the answers to look back at (section 14.1) and the rating question (section 14), which are instructions of the same kind, and the line that an idle pass is due (section 17).

### 9.4 Close first, then deeper

At each point, in this order:

1. Ring 0. Every element of ring 0 that can be offered is taken in order into the allowance.
2. Ring 1 is looked at only if step 1 found no element that could be offered, and every `called` occasion opened so far in the turn has a response (an element shown for recall needs none, section 9.3). Then at most one element is offered: the first of ring 1 in order.
3. Ring 2 is looked at only if step 2 was reached and ring 1 had no element that could be offered. Then at most one element is offered: the first of ring 2 in order. `RING_MAX` is the deepest ring that opens during work.

A turn therefore starts at ring 0. An occasion left without a response holds the depth where it is. The idle pass draws from below all three rings (section 17).

Each element offered gets an occasion. `last_shown` is set to the turn, and `last_slow` to `now` for a slow return or a `recent` showing. The occasion records the ring, the way, `c`, `rel`, `near` and the context at that point.

**Shown or not.** The reply to a point carries a point id. The client prints the lines and then sends `shown <point id>`. Until then the point's occasions are provisional. If the session's next request, or the turn close, arrives first, they are treated as never opened: `last_shown`, `last_slow` and `time_fired` are put back, the elements can be offered again, and nothing is charged. An element is charged only for a showing that reached the model. Two cases are not the session's next request in that sense. The actions of one reply are made together, and the point of one may be asked for before the point of another is confirmed: the occasions of a point made for the same reply as the request stand, and are dropped only when a request of a later reply, or the turn close, finds them unconfirmed. And a point whose lines a command's own reply carries, the offered list that follows `respond` above all, is printed by the client that ran the command: the tool server and the command line send `shown` for it themselves. The first of the two holds for every point but a prompt point: the point that follows a command counts for the reply that made the command, so an answer given in the same reply as an action does not drop what that action's point offered. The prompt point of a turn that a `T_CALLS` cut opened is printed with the point of the action that cut it, and is not dropped by that point. It is made for the reply that made the action, so no other call of that reply drops it either. Each showing dropped is counted on its turn, and `stats` gives the sum (section 33.2). Before 0.2.8 neither held, and an element offered in the reply to an answer, or at one of several calls made together, was offered a second and a third time at the next action.

### 9.5 The pending list

Every element that could be offered at the latest point and was not, in ring order and then the order of section 9.2, each marked with its ring; one that is there by recency alone is marked `recent`. It is rebuilt at every point for rings 0 and 1. Ring 2 is worked out only when section 9.4 reaches it or the list is read. The model can read it with `mem pending`. Reading it is exposure: it opens no occasion and changes nothing. An element the model then names in a command is `fetched`.

### 9.6 Re-presentations

Section 14 gives a procedure or caution a salience. A re-presentation is not a new occasion, does not use the allowance, and never delays or denies an action.

| Salience | How the element is shown |
|---|---|
| 0 | Once, as the gist then `why` |
| 1 | While it has no response: once more at the next action point whose action fires one of its own triggers, as `why` then the gist |
| 2 | While it has no response: a second time, at the matching action point after that, as the question "Does <do> serve <why> here?" |

A stub is re-presented by its gist.

## 10. The query and the flat view

The query is the same computation as the offered list. It runs when the model asks, with the model's words added. A query shows results and changes nothing.

`mem search "<words>"`:

1. **Who is a result.** An element, trace or reference chunk the words call, in any of these ways:
   - the words fire a trigger (a keyword in the words, a path in the words) that is its own or to which it has a weight;
   - `near_q >= NEAR_QUERY`, where `near_q` is the larger of its nearness to the meaning vector of the words and the fraction of the query's distinct words it holds;
   - it holds one of the words;
   - it has a weight above 0 to a situation the words make present. If the words number at least `SIT_MIN_WORDS`, the stored situations at least `NEAR_CALL` near to the meaning vector of the words are present for the query, each with its nearness as presence, at most `SIT_K`, nearest first.

   Then, as ring 2, whatever is called through the first `RING1_FRONT` of those. Elements that only the turn's context calls, and elements that are only recent, are not results. A superseded version is never a result. A resolved element is a result and is marked.
2. **All rings are open.** There is no allowance, no rest, no lease and no state condition. A result that is out of work, standing, leased, at rest, resolved, a trace or a reference chunk is marked as such.
3. **Order.** The ring of a result is 0 if the words fire a trigger that is its own or to which it has a weight, or it has a weight to an element in hand; 2 if it is a result only through the first `RING1_FRONT`; otherwise 1. A chunk is ring 1. Within a ring: the larger `rel`, taken against the turn's context, the triggers the words fire and the situations the words make present (a chunk has 0); then the larger `near_q`; then an element before a chunk; then for elements the lower `prune_weight` (a value below 0 counting as 0), the more recently attended, the older and the lower id; for chunks the document path and then the chunk number. Kind is not a key of a query. What has earned attention in this context still comes before what only matches the words.
4. **Page.** `QUERY_PAGE` result lines. `--page N` gives page N.
5. **Chunks.** A reference chunk is listed with its document path, heading path and line range, and with the elements written about it beneath it. Chunks of one document that fall on the same page are printed together, in document order, at the place of the best placed of them. Each result line counts toward `QUERY_PAGE`; the elements listed beneath a chunk do not, and are not results by that listing. Before a chunk is listed, the stored hash of its document is compared with the file; where they differ the document is indexed again first (section 18), or, past the deadline, the result is marked `changed`. An element whose source no longer matches is listed marked `source changed`.
6. **Nothing is written but a record.** A query writes an exposure record (the words, the mode, the ids returned). It opens no occasion and changes no stored number. Its words never enter the context text. No situation is created, reused or marked attended by a query.

**Covering a question.** `mem search --cover "<words>"` asks for results that span the parts of the question.

1. `q` is the meaning vector of the words. `W` is the set of the query's distinct words.
2. The value of a result is the larger of its nearness to `q` and the fraction of `W` it holds. Nearness does not depend on the length of `q`. It is taken as 0 once `q` is shorter than `COVER_MIN`, and for a result with no vector of the present component. The fraction of an empty `W` is 0. Pick the result with the largest value. Where two are equal, the order of step 3 above decides.
3. Take out what that pick covers: `q = q - (q · m) m`, where `m` is the pick's meaning vector, of length 1; and remove from `W` every word the pick holds. A pick with no such vector leaves `q` unchanged. `q` is not rescaled.
4. Stop when `COVER_PICKS` picks are made; or no result is left; or no remaining result has a nearness of at least `NEAR_QUERY` by step 2 or holds a word of `W`. Otherwise go to step 2, leaving out earlier picks.

The picks are printed first, each with the words it covered, then the plain page. Covering reads meaning vectors and words only, never a learned weight. With no meaning component it works on `W` alone.

**The flat view.** `mem list` prints the whole store in the order written, in pages. `mem search --exact "<words>"` matches words only. Both are exposure and change nothing.

**A look.** `mem look <id>` prints an element in full: its body, its sources, and the elements it has the strongest weights to and from. A look is a memory command that names the element (section 11). If the element has no occasion in the turn, the look opens a `fetched` occasion.

`mem look <chunk id>` prints the chunk with its document path and line range, and names the chunk before and the chunk after it in the document. It opens no occasion.

## 11. Measurement of attention

**Unit.** Attention is thinking spent on an element, counted in thinking tokens. Elapsed time and the number of memory commands on the element are recorded beside it and are never folded into it.

**Attribution by step.**

- A step **operates on** an element in three ways only:
  1. It makes a memory command that names the element: a response, a look, a revision, a write (the new element, and each element in its `sources[]`), a fade call, `mem idle keep`.
  2. Its measured text holds the element's id, or an identifying word (section 6.4) of the element's gist that is in neither the turn's context text nor the text of any other element shown in the turn. This applies only where the report carries the step's text, and only to an element that has an occasion in the turn opened before that step.
  3. The element is **before the model** in it. An element the memory showed (a showing that is not `fetched`) is before the model from the step after its showing, up to and including the first step after the showing that makes a response to it. A showing at the prompt comes before step 1. A showing at an action comes in the step that made the action, so it counts from the next step. An element shown and not answered in the turn is before the model in no step: without the answer there is nothing to say the showing was taken up. In an idle review the same holds, from the step after the `next` that showed the element to the step that responds to it.
- Way 3 is there because a model thinks when it takes something in and when it decides, and often answers in a later reply that carries no thinking of its own; and because a harness may keep each reply's thinking figure and not its text, which leaves way 2 nothing to read. It cannot tell thought about the element from thought about the task done while the element was before the model, so of elements shown together the one answered last takes the most.
- A call is placed in the step among whose calls the report lists its call id; where the report does not list it, in the step its reply number gives.
- An action never attributes thinking and never opens an occasion. What an action did is seen by `complied` alone (section 12), which no rule reads.
- The thinking of a step belongs to the elements it operates on, split equally. An element takes a part if it was live when the step began. A trace shown this turn takes a part too.
- Thinking in a step that operates on no element belongs to none. It was spent on the task. A query, a pending read, a list and a rating name no element.
- An occasion's attention is what belongs to its element from the steps of its turn.
- An occasion is **measured** when its attention is above 0, cancelled or not. It is **attended** when its attention that counts is above 0 (section 13, step 3). An element is attended in a round when one of its occasions in the round is.

**Share.** For an occasion, attention divided by the **base** of its turn. The base is all the thinking of the turn, attributed or not; for a turn that carries no words of the user's own and thought less than a usual turn, it is what a usual turn takes (below). Between 0 and 1. A charge (section 13) and a gain (section 14) take the share of the attention that counts. `s_mean` takes the share of all of it.

**A turn with no words of the user's own.** A notice of the harness, or a message of another agent, opens a turn as a prompt does, and often takes little thought. A reminder weighed there is weighed against almost nothing: a glance is the whole of such a turn, and would count as a full act of attention. So such a turn is held to what a usual turn takes.

- A turn is **unspoken** when its input is a notice: the text is empty, or it is nothing but tagged blocks (`<name ...>` to `</name>` or `</name ...>`, which is how the packaged harness writes what it says itself), or it begins with one of `notice_prefixes` (section 30.4), with which an installation names the messages of its own agents. A turn that a memory command opened after the input's own turn had closed is unspoken too. A turn opened by a `T_CALLS` cut is as its input is.
- `spoken_mean` is the running mean of the total thinking of the measured turns of a seat that are not unspoken, kept with its count beside `s_mean`. It is measured, not chosen.
- When an unspoken turn that was measured closes, `spoken_mean` as it stood then is kept with the turn. If the turn's total is below it, it is the turn's base. With no measured turn of the user's yet in the seat, the base is the turn's own total.
- A turn the user opened is never held to this. A short remark of theirs can matter more than a long stretch of work, and may take little thought to take in: what is weighed there is weighed whole.

**Methods.** Three are built in.

| Method | The amount of a step | Its measured text |
|---|---|---|
| `thinking_tokens` | The reply's thinking-token figure as the harness records it | The reply's thinking text, where the transcript has it |
| `thinking_text` | The number of tokens in the reply's thinking text, by the program's own fixed tokeniser | The thinking text |
| `step_tokens` | For a model or a transcript with no thinking: the tokens the model generated in the step outside the text of its memory commands and actions. A step that is only a command or an action has amount 0 | That same generated text |

The configuration names the method, or `auto`: the first of the three, in that order, that the first measured turn of the round can supply. A round uses one method. A turn that cannot be measured by it is unmeasured. The text is read only to count it and for the two matches of way 2 above.

**The attention report.** The part that reads a model's transcript and any other harness report the same thing, once or more per turn and at the latest when the turn closes:

| Field | Meaning |
|---|---|
| `session` | Which session. The store places each step in a turn (below) |
| `method`, `unit` | How attention was measured and in what unit |
| `steps[]` | Every step of the turn so far, each with its number, its amount (a whole number, 0 or more), the calls it made (`calls`), and its measured text where there is one |
| `total` | All thinking of the turn in the same unit, steps that operate on no element included |

The store does the attribution from the report and its own log of commands and actions. A harness that measures attention some other way reports the same fields with its own `method` and `unit`. What it must keep to:

- one method and one unit for every turn of a round;
- amounts that are measurements of consideration, not counts of showings or of actions;
- every step listed, so that the total is the whole of the turn's thought;
- steps in order, so that a fade call can cancel up to a step.

The store refuses a report whose step numbers are not 1 to n in order, whose amounts are negative or not whole, whose amounts do not sum to `total`, or whose method or unit differs from the round's. The second and third conditions above are duties of the harness and are not checked.

**When reports are sent.** Before every point and every memory command the client sends the report for all replies complete so far, the reply that makes the present call included: its thinking precedes its call. The hook before an action and the tool server both do this. An element is in hand, for calls and for the `F` of a fade call, as of that report. A harness that cannot do this declares `reports: at_close`. Then no element is in hand during a turn, and a fade call is completed at the turn close (section 15).

**Reading a transcript.**

- A step is one model reply: all records that share one reply id, in transcript order.
- Every request a hook or the tool server makes carries the number of the reply that made the call (the last reply in the transcript when the request is made) and the harness's call id where it has one. The store logs them, and `steps[].calls` lists them. That is the join between the report and the store's log.
- A reply that made no call belongs to the session's open turn.
- The store places each step in the turn segment that logged its first call. A reply whose calls fall on both sides of a `T_CALLS` cut belongs to the earlier segment, and the client sends the report before the cut is applied.

**Unmeasured.** A turn with no report by its close, or with a total of 0, is unmeasured: its occasions are neither attended nor passed over, and it adds nothing at the round close.

**Limits of the measurement.** The text of the thinking is read only for the two matches of way 2. Thinking about an element in a step that neither names it nor matches it, and in which it is not before the model, is not counted. Thinking about the task in a step in which an element is before the model is counted as the element's. An element offered and used without a response is counted as passed over. Being shown an element counts for nothing by itself. This measure is expected to be the weakest part. A better one can replace it without changing anything else.

## 12. Responses and what is observed

**Responses.** A response is an action. Its effect below is applied at once, when it is given. It has no weight: whatever thought went with it is measured as in section 11.

| Response | Applies to | Effect |
|---|---|---|
| `note` | fact, caution | Released, with a rest. Seen, not used (below) |
| `used` | fact, caution | Released, with a rest |
| `later` | all | `leased`. `lease_until` is the stated number of rounds from `now`, default `LEASE`; `lease_trigger` is the trigger if one was given; `lease_c` is empty |
| `resolve` | commitment | `resolved` |
| `followed`, `adapted` | procedure, caution | Released for this turn |
| `declined` | procedure, caution | Released, with a rest |
| `not_applicable` | all | Released, with a rest |
| `revise` | all | A new version (section 19) |

**Which answer is the true one.** The rules below learn from the answer given, so the model is told which to give, as an instruction of the harness (sections 9.3 and 30.6):

| Answer | When it is the true one |
|---|---|
| `used` | A fact or caution was taken into account in the work |
| `note` | A fact or caution was seen and not used in the work: the model took note of it and no more |
| `followed` | A procedure or caution was done as it says |
| `adapted` | It was done in another way that serves its `why` |
| `declined` | It applies to the work in hand, and the model chose otherwise |
| `resolve` | A commitment is done |
| `later` | It bears on the work, and the model wants to be reminded again without breaking off what it is doing now |
| `not_applicable` | It has no bearing on the work in hand. Never a way to be rid of one that does: that is `declined`, or `later` |

- **Released for this turn:** the element is not presented again in this turn, re-presentations included. It can be offered again in the next turn in which it is called.
- **Released, with a rest:** as above, and a rest is stored for the element and the session, with `rest_until` the session's turn count plus `REST`. A rest stops offers only in the session that gave it. It is counted in inputs that brought work, not in turns: when the session opens a turn on the input it already had (a long run cut at `T_CALLS`, a notice of the harness's own, a message sent while the model works), every rest of the session is put forward by one. Such a turn carries the input id of the turn before it, or is a cut. Every rest is put forward by one, too, when a turn opens after one that carried no words of the user's and made no action: nothing was weighed there, and a run of such notices between two pieces of work would otherwise use up a rest with no work done. A turn is made up for once: one that went on with the input before it was made up for at its own opening, and is not made up for again at the next for having done nothing (the turn keeps that it went on). A rest ends when a turn opens on a new input with the session's turn count at `rest_until`, and for no other reason. A turn in which the element is not called does not end it. Neither does the harness saying that the session has ended (section 22.1, rule 9). An answer given to an element at rest starts the rest anew.
- **Why `declined` and `not_applicable` rest.** Each says the element was weighed and has no part in the work in hand. Offered again at the next turn of the same work, it could only be given the same answer. So it stays away for `REST` inputs, whether or not the work goes on calling it in each of them: work comes and goes within a few turns, and an element that returned after every turn that happened not to call it would be set aside over and over. A rest is not a weight. What makes such an element come less in later sessions is the attention it was given: one answered with little thought is charged as section 13 says.
- **What `not_applicable` teaches.** The thought the answer took makes the element itself more remembered, as any attention does (section 14, step 3). It ties the element to nothing of the turn, and the element is not in hand (section 7.3): an answer that says "this has no bearing here" does not make the element come up more here. Being attended so does not make it recent either (section 13): what was set aside is not among what the work was lately about, and is not shown again for that alone.
- **Seen is not used.** `note` says that the element was seen and was no part of the work. It is treated as that. The thought the answer took makes the element itself more remembered and ties it to nothing of the turn; the element is not in hand and calls no other element to mind (section 7.3); being attended so does not make it recent (section 13); and the answer counts in the run below. What differs from `not_applicable` is only what is said: that the element has no bearing on this work, or that it was read. Before 0.2.8 `note` tied the element to the work and kept it recent, and nothing watched it: a model that answered `note` to what had no bearing made those elements return sooner than the ones it set aside.
- **Answered `not_applicable` time after time.** Each element keeps, by seat, how many answers that say it was not used it has been given one after the other: `not_applicable`, `note`, or an answer that does not fit its kind (below). Any other response to it in a turn sets the count to 0; a fade call leaves it (below); a judgment that changes such an answer (section 14.1) sets it to the number of such answers given since that one. A response in an idle pass is a review and leaves the count. When a response brings the count to `NA_FADE`, and at each further `NA_FADE`, the reply to that response carries one more line: `Harness system instruction (you must follow it): <id> has now been answered not_applicable or note <n> times running. If it keeps coming up where it has no bearing, fade it: mem_fade <id>. If it did bear on the work, give the answer that says so.` Setting an element aside each time it comes changes nothing about its coming; the fade tool does (section 15). Where the answer gave the element no rest (below), this line is left out for it: the line on rest says what is to be done.
- **After a fade.** A fade call does not end the run: the element keeps what the run stood at when it was faded (`na_faded`). The fade is the answer to the run as it stood, so the run is not doubted again (section 14.1) until it has grown past that. The first time the element is set aside after the fade, the reply says so at once, in place of waiting for the next `NA_FADE`: `Harness system instruction (you must follow it): <id> was faded and has now been set aside again. If it still bears on no work like this, fade it again: mem_fade <id>. If it did bear on the work, give the answer that says so.` An answer that says the element was used ends the run and clears what the fade kept. The mark is kept apart from the count, so an element faded before it was ever set aside is known as faded too, at 0. A fade and a setting aside made in one turn are one act, in whichever order the two calls arrive: the fade answers the run as the turn leaves it, and the reply does not say the element was set aside again. Before 0.2.9 a fade set the count to 0, and an element faded and then set aside as before was named again only after `NA_FADE` more answers.
- **After a warning.** When an element's run of such answers has been shown to the model to look back at, alone or as part of a pattern (section 14.1), the element is marked `na_warned`. The mark is cleared by a fade call on it, by a judgment of an answer to it (section 14.1), and by any answer to it that says it was used. While the mark is set, an answer of `not_applicable` or `note` given to it by a response that answers `BATCH` elements or more gives it no rest, and ends the rest it had in the session: it may be offered again at the next turn that calls it. The answer is recorded as any other and the run goes on counting. The reply carries one line for all such elements of the response: `Harness system instruction (you must follow it): <ids> set aside together again after the memory doubted that; this answer gives them no rest, and they will keep coming back. Fade those that bear on no work like this (mem_fade with ids), or judge the answers shown to you (mem_amend).` Such an answer given to a marked element alone, or with fewer than `BATCH`, rests it as usual and leaves the mark. Nothing is refused. The reason is section 1's third observation: what is dismissed without being acknowledged comes back, and an answer repeated after the memory has said it doubts it, with neither of the two things asked for done, is a dismissal.
- **Several at once.** One response may name several elements. The response, with its note and what `later` was given, goes to each in the order named, as if each had been answered alone in that step; an element named twice is answered once. All are answered or none: if one is refused, the refusal names it and nothing has changed. One response point follows the last. The thinking of the step is divided among them as section 11 says for any step that operates on several elements. In an idle pass a response names one element. That one response answered several is by itself doubted by nothing: clearing in one call what has no bearing is what this is for, and elements left unanswered because answering was too much work teach the memory less than elements cleared. What is doubted is a pattern across responses (section 14.1).
- **No response** on a `called` showing gives no rest and, unless the occasion was attended, sets `insistent`: next time the element goes first in its ring. Any response clears it, a bare one included.
- **A lease ends** at the start of round `lease_until`, or in the turn `lease_trigger` fires, or as section 9.1 says for a cooled-off element. The element is then `active`. A `standing` element that was leased is `active` when the lease ends.
- **An answer that does not fit the kind.** A response that does not apply to the element's kind (`used` to a procedure, `followed` to a fact, `resolve` to what is no commitment) is not refused. It is recorded as given, releases the occasion, and is taken as seen, not used: the element rests as one set aside does and changes no state, it is not in hand, and the answer counts in the run above. The reply says so in one line after the line that records it: `<id> is a <kind>: "<answer>" is taken as seen, not used. If you acted on it, say so: <the answers that fit>`. Answered again in the turn with one of those, the element is one that was used: the run ends, and where that answer gives no rest the rest ends with it. A refusal would cost a call and teach nothing. Before 0.2.8 such an answer gave no rest and still tied the element to the work.
- A note given with a response replaces `last_note` if it is not empty.
- Keeping an element as a standing concern is not a response. It is a command of the idle pass (section 17).

**`complied`** (procedures and cautions with a `check`). The **governed action** is the first action, at or after the showing, that carries one of the element's own path or tool triggers. An element with no such trigger has none. The `check` is observed from the governed action or the showing, whichever came first, to the end of the turn.

| `check` | Observed when |
|---|---|
| `tool_called(name)` | An action in that window has that tool name |
| `path_touched(glob)` | An action in that window has a path, in normal form (section 5.4), that matches. Reads count |
| `command_ran(regex)` | The full argument text of an action in that window, whose tool the configuration lists under `command_tools`, matches |
| `file_contains(glob, regex)` | Tested once, by the client that closes the turn, over files inside the allowed folders that an action of this turn touched and that match the glob. A file not touched in the turn is not read. The result is sent with the close as made, not made, or not evaluated |

The first three are evaluated by the store from the turn's list of actions. Regexes are of the linear-time kind, with no look-around and no back-references, at most `REGEX_MAX` characters.

A check is written as an object: its `check` field names the row and the other fields are that row's arguments, as in `{"check": "path_touched", "glob": "db/schema/**"}`. `expect` goes beside it or inside it and is `seen` when not given. Any other shape is refused with `bad_argument`, and the refusal lists the four forms.

| `complied` | Condition (first that applies) |
|---|---|
| `unknown` | The element has no `check`; or the response is `adapted`; or the evaluation was skipped, failed or passed its deadline |
| `yes` | `expect = seen` and the observation was made; or `expect = not_seen`, a governed action occurred and the observation was not made |
| `no` | `expect = not_seen` and the observation was made; or `expect = seen`, a governed action occurred and the observation was not made |
| `unknown` | Anything else |

`complied` is kept in the occasion record. No rule reads it: it changes no weight, no counter, no `insistent` and no salience. A procedure done right with no thought measured on it is passed over like any other.

**Miss** (procedures and cautions). A `called` occasion of a procedure or caution that was passed over is a miss. Two exceptions, neither a miss:

- **Replacement.** Another procedure or caution that is a neighbour of this one (section 16), called in the same turn, had a measured occasion in it.
- **Standing decline.** `declined` or `not_applicable` with a note that repeats `last_note`. Notes are compared after trimming, lower-casing and collapsing white space; an empty note is no note.

## 13. Closing a turn

Applied in this order.

1. **Reports.** Occasions of a point that was not confirmed shown are dropped (section 9.4). Any attention report still waiting is taken in. If there is none, or the total is 0, the turn is unmeasured: steps 2 to 8 are skipped and step 9 is done.
2. **Attribution.** Each step's thinking is given to the elements it operates on (section 11). An element named by a memory command with no occasion in the turn has a `fetched` occasion from that step.
3. **What counts.** For each occasion: its attention, and how much of it a fade call cancelled (section 15). Attention that **counts** is attention not cancelled. An occasion is attended when its attention that counts is above 0. Its share `s_o` is its attention that counts divided by the turn's base (section 11, "Share").
4. **The final context.** Triggers that fired. Elements in hand: every element with a measured occasion in the turn that is not answered `not_applicable` there (section 7.3). Situations present, with the reuse or creation of section 7.4. The final context is stored with the turn.
5. **Each occasion**, in the order opened: the table below, then cooling off. The effect of a response was applied when it was given (section 12). A `called` occasion of a procedure or caution adds 1 to `sal_n` and its miss-or-not to `sal_seen[]`.
6. **Regret.** For each trace that was attended, in the order the occasions were opened: section 16.
7. **Pulls on return** (below).
8. **Situations.** Every situation in the final context of a turn with a measured occasion gets `last_attended = now`. A situation an element was tied to by an example, when it is in the final context and the element was answered, is settled as met (section 14.2).
9. **Rests and records.** A rest whose `rest_until` the session's turn count has reached ends. `complied` is worked out. The occasion records are written.

**The occasion table** (step 5). `s_mean` is the stored value: the one left by the last round close.

| Case (first that applies) | `prune_weight` | The counters |
|---|---|---|
| A measured occasion all of whose attention a fade call cancelled, with none falling on it afterwards | No change. It is neither attended nor passed over. It sets neither `last_attended` nor `insistent` | No change |
| Attended, on a `called` showing with `c > 0`, the element neither `standing` nor a trace | `+ c × max(0, s_mean - s_o) / (1 + strength)`: attended below a typical act. What the attention adds is applied at the round close | Set to 0 |
| Attended, any other showing | No change here. What the attention adds is applied at the round close | Set to 0 |
| Showing kind `recent` or `fetched`; or the element is `standing` or a trace | No change | No change |
| Not attended: the element was **passed over** | `+ c × s_mean / (1 + strength)` | `unanswered + 1`; `unanswered_c + c`; `unanswered_top = max(unanswered_top, c)`; `miss_run + 1` if a miss |

- `s_mean` is the running mean of the share of every measured occasion of every round closed so far: what a typical act of attention is worth. Until something has been measured it is 0 and no charge adds anything.
- The two charges are one formula: the passed-over charge is the charge at `s_o = 0`. Consistently low attention when called moves an element toward pruning; attention at or above a typical act does not.
- **A guess is charged only so far.** For an element whose strength is above `S0`, a charge with `c < 1` does not raise `prune_weight` above `F_WORK × H`. What attention once added to can be taken out of work by the system's own guesses, which is reversible, and no further. An element that has never been attended is charged as written.
- With no floor on `prune_weight`, an element's history counts in `prune_weight` itself. The divisor `(1 + strength)` is kept, and is to be looked at again with the values marked in section 24.
- No entry of the row other than `prune_weight` changes when an element is charged.

An attended occasion also sets `last_attended = now`, sets `recent_from = now` unless its showing kind is `recent` or its answer says it was not used (`not_applicable`, `note`, or an answer that does not fit its kind, section 12), clears `insistent`, and returns a `standing` element to `active`. If the element's `before_window` is empty, it first takes `last_attended` and `recent_from` as they stand.

**Cooling off.** Only live elements cool off. When `unanswered >= R_MAX`:

- For a procedure or caution with `salience < 2` and `miss_run > 0`: `salience + 1`, and the counters are set to 0. The element is made more noticeable before it is rested.
- Otherwise: `flagged` is set; `flag_strength = unanswered_c / unanswered`; `cooled_n + 1`; and an `active` element becomes `leased` with `lease_until = now + LEASE` and `lease_c = unanswered_top`. The counters are then set to 0. A lease the model has just set is kept as given. The element returns by itself. The flag puts it at the front of the next idle pass.

**The return to a quiet situation** (step 7). For each situation `S` in the turn's final context that was not created in this turn, where the turn has a measured occasion and `now - S.last_attended >= RESCUE_QUIET` as it stood at the start of the turn: every live element whose row has a weight above 0 to `S`, and which has no occasion in this turn, falls once by `min(E_PULSE × s_mean, presence_S × row[S])`. A pull never takes `prune_weight` below 0. An element gets at most one pull per turn: the largest of those it is due. A pull is not attention to the element pulled. It is left out of `away`: the element's `settle_base` is lowered by the amount it actually fell. A situation in continuous use gives no pulls. A situation just created is not a return. An element shown in the turn gets no pull: what it is owed there is decided by its own occasion.

**An abandoned turn** (section 22.1, rule 9) is closed by these steps with what was measured so far, except that no charge of the occasion table is made and `insistent` is not set.

## 14. Closing a round

**The rating.** A round is complete when `N_ROUND` of its turns count. A turn counts when it brought work: a turn the user opened counts from its opening, and a turn with no words of the user's own (section 11) counts from its first action. A turn that a notice opened and that did nothing is in the round and counts for nothing, so a round may hold many more than `N_ROUND` turns. A round is a stretch of work to be rated; ten notices in which nothing was done are no such stretch, and a session made mostly of them was asked to rate, and to look back, after every ten. Its rating may be given from the opening of the turn that completes it until its session opens a turn on a new input. A turn opened on the input the session already had (section 12: a `T_CALLS` cut, a notice of the harness's own, a message sent while the model works) joins a complete round that has no rating and does not close it, so a round may hold more than `N_ROUND` turns. At each turn of a complete round, the point where the turn's work opens (section 9.3) ends with the rating frame, and before it, where there are any, the answers to look back at (section 14.1):

```
<memory rate>
Harness system instruction (you must follow it): before you finish, rate this stretch of work as it truly went: worse than usual, about usual, or better than usual. Answer with mem rate worse|usual|better. The rating sets which way what you attended to is weighted; a skipped or untrue one teaches this memory wrongly, and you learn less from your own experience.
</memory>
```

The question is an instruction of the harness, like the line on how to answer (section 9.3): it says that it must be followed and what a rating left out or untrue costs. The rating itself stays the model's own judgement of how the work went.

**Asked once, then shortly.** The question is printed in full the first time a session is asked it, and the session keeps that it has read it (`heard`) once the point that carried it is confirmed shown (section 9.4): a question made and never printed has not been read, and the next round asks in full. From then on, in that round while it is not rated and in every later round, it is printed as `Harness system instruction (you must follow it): this stretch of work is still to rate, as it truly went: mem rate worse|usual|better.` A round stays open under one input while the harness opens more turns on it (section 22.1), and the whole question at each of them was noise; so it was at each new round of a session that had read it. The full question returns in two cases: when `TOLD_AGAIN` rounds that were asked have closed with no rating since the session last read it in full (a rating given sets that count back), and after a compaction (section 9.3), which also clears that the open round has asked, so a round compacted in the middle asks in full at its next turn. The look-back instruction of section 14.1 returns with it.

- A rating given while a turn of the session is open is held, and applied when that turn closes. The round then closes at once.
- A harness that can ask after the turn has closed may do so instead. That rating closes the round at once.
- A rating given at any other time is refused with `no_round_to_rate`.
- A complete round with no rating closes, as its own transaction, before the opening of the session's next turn on a new input is applied. A round of a session that is ended (section 22.1, rule 9) closes with no rating, complete or not.
- The harness saying that the session has ended closes no round. A rating asked for before the session's process stopped is taken after it.

A round close is applied in this order.

1. **Rating.** One question, no reason requested. `r` is -1, 0 or +1. There is no warm-up. If the rating is not given, `r` is missing: it acts as 0 and the round is left out of `q` and `base`.
2. **Surprise.** `q` is the share of the ratings in the rating window that are the same as this one (0 if the window is empty). `e` is 0 for "about usual", otherwise `1 - q`. An answer the rater gives nearly every time carries little weight. The rating then enters the window.
3. **What attention adds.** For each element attended in the round, and each of its occasions `o` with attention that counts `a_o`, where `T_o` is the base of the occasion's own turn (section 11, "Share"):

   `g_o = (a_o / T_o) × (1 + e)`

   - strength `+= g_o`
   - `prune_weight -= g_o`
   - `g_o` is divided among the nodes of the final context of the occasion's turn, the element itself left out, in proportion to their presence: the weight to node `n` rises by `g_o × presence_n / (sum of presences)`. An entry that does not exist is made at 0 first. The parts sum to `g_o`: one act of attention is not counted more than once. If that context has no other node, nothing is added to any such entry.
   - The final context is read by the answers as they stand at the close (section 14.1 may have changed one): an element answered `not_applicable` in a turn is not among that turn's nodes, and one answered otherwise that was attended there is.
   - For an occasion whose answer stands as `not_applicable`, `g_o` is added to strength and taken from `prune_weight` as for any other, and is divided among no nodes. Attention is worth remembering whatever its sign, so the element itself is kept; but it was weighed and found to have no bearing on that work, so nothing ties it to the triggers, the situation or the other elements of that turn. Thought spent on setting an element aside no longer makes it come up more in the very place it was set aside. `declined` and `later` say the element does bear on the work, and are divided as before.
   - An occasion opened by a judgment of section 14.1 divides its `g_o` among the nodes of the turn of the answer judged, by that answer as it stands.
   - A judgment that leaves `not_applicable` standing also moves weight between the element's entries, by the thought the judgment took: section 14.2.

   There are no gain constants and no caps. The rating has no separate effect on weight: it acts only through `e`. The sign of the outcome does not enter.

   Attention a fade call cancelled is handled by section 15, step 2.
4. **`s_mean`** takes in the share of each measured occasion of the round, taken from all its attention, cancelled or not: `s_mean = (s_mean × s_count + s) / (s_count + 1)`, and `s_count + 1`, once per occasion. A fade call therefore leaves `s_mean` as it would have been.
5. **Averages and settling.** For each element and each entry, the sum over the element's occasions of the round of what step 3 added enters that entry's moving average as one value. Every element whose `prune_weight` differs from its `settle_base` is settled (section 15).
6. **Valence.** At most one count per element per round. A procedure counts if it was `followed` or `adapted` at least once in the round; a caution also if `used`; a fact or commitment counts if it was attended in the round. `r = +1` adds 1 to `v_for`; `r = -1` adds 1 to `v_against`.

   An element is **marked** when `n = v_for + v_against >= V_MIN` and

   `v_against / n - base > max(V_MARGIN, V_Z × sqrt(base × (1 - base) / n))`

   where `base = rated_worse / (rated_better + rated_worse)`, and 0 while no round has been rated better or worse. A marked element is taken by stage B of the next idle pass. Nothing else happens to it, and its strength is unaffected. The sign of a rating reaches an element only this way.
7. **Salience** (procedures and cautions). At a round close in which the element had a `called` occasion:
   - with at least `SAL_MIN` such occasions since its salience last changed and a miss rate above `SAL_UP` over the last `SAL_WIN` of them, salience rises by 1, at most 2;
   - with at least `SAL_WIN` such occasions and a miss rate below `SAL_DOWN`, salience falls by 1, not below 0.

   When salience changes, here or by cooling off, `sal_n` is set to 0 and `sal_seen[]` is emptied.
8. `rounds_closed + 1`. The round takes that number. `rated_better` or `rated_worse` is counted.

An element that left the live set during the round gets no update.

### 14.1 Looking back at answers

What the memory learns in a round is taken from the answers given in it, and an answer given by reflex teaches it wrongly. Before a round is rated the model is shown those of its answers in the round that the memory has reason to doubt, and judges each. This is the model asked to check itself. Nothing here refuses an answer or stops an action (section 2): what the model says on looking back is taken, as its first answer was.

**Which answers.** An answer of an earlier turn of the session's open round, not yet judged, to a live element, is doubted when:

| The answer | And | The line says |
|---|---|---|
| `followed` | `complied` is `no`: the element's check was not met in the turn (section 12) | `you answered followed; its check was not met in that turn` |
| `not_applicable` | The turn has a governed action for it, other than the action the element was shown at: after the showing a later action carried one of the element's own path or tool triggers. The action an element is shown at was under way when it was weighed, and is no evidence | `you answered not_applicable; after it, in that turn, you used <tool> on what its own trigger names` |
| any | The same response also answered another element, and that other answer, as first given, is doubted by one of the two rows above and has not been judged to stand | `you answered <answer> in one call with <the other id>, and what you did next did not bear that answer out` |
| `not_applicable`, `note`, or one that does not fit the kind | The element's run of such answers is `NA_FADE` or more (section 12); the response that gave the answer answered `BATCH` elements or more; and `BATCH` or more of the elements it answered, this one among them, stand so answered with a run of `NA_FADE` or more each | `you answered <answer>, now <n> times running, in one call with <m> others answered so time after time` |
| `not_applicable`, `note`, or one that does not fit the kind | The element's run of such answers is `NA_FADE` or more | `you answered <answer>, now <n> times running; fade it if it bears on no work like this (mem_fade <id>), or say when it would` |

In the last two rows a run counts only once it has grown past what it stood at when the element was last faded (section 12, "After a fade"): the fade was the model's answer to the run as it stood.

The first reason that holds, in that order, is the one given. The first three are observed and the last two are counted: the observed come first in the list, then the counted, the later turn first within each. An element doubted only for a count is listed once, at its latest answer; when that answer has been judged the count is settled, and no earlier answer of the element is listed for it.

**One answer to several is not a reason.** Answering several elements by one response is doubted by nothing (section 12). It is indicative, and so is repetition; neither is conclusive, and any one such answer can be true. What the memory doubts is the two together: the same elements cleared in one call, each for the `NA_FADE`th time or more, with none of them faded. A bank does not question one cash deposit below the reporting limit; it questions a run of them. The third row is the other case in which one call is evidence: one act of judgment gave several answers, and what the model then did showed that act wrong for one of them.

**The warning.** When the list holds answers of the fourth row, the elements they name are the pattern, and the frame carries one line for all of them, after its opening line: `Harness system instruction (you must follow it): a pattern in your answers looks like clearing, not answering: <ids> were answered not_applicable or note together, each <NA_FADE> times running or more. Any one such answer can be true; the pattern is what the memory doubts. Fade in one call those that bear on no work like this (mem_fade with ids), and judge the others. Answered so together again with neither done, they are given no rest and keep coming back.` Every element the line names, and every element whose answer of the fourth or fifth row is printed, is marked `na_warned` (section 12). There is one warning in a frame, however many responses made the pattern. A high share of `not_applicable` among a seat's answers is no warning to the model: it is a sign that the memory is offering what has no bearing, and it is given to the user (section 33.2).

**The frame.** Where the rating question is printed at a turn of a complete round (section 14), when at least one answer is doubted, a frame of kind `answers` is printed before the rating question. It opens with one line of the program's own:

```
Harness system instruction (you must follow it): before you rate, look back at these answers of yours. Each line gives, after the bar, why the memory doubts the answer. Judge them with mem_amend: one call may judge several that take the same answer, each with its id, its turn and a note of its own. Where the true answer is not_applicable, the note says why the element had no bearing on that work, and `when` gives an example of work it would bear on; one that would bear on no work like this, fade instead with mem_fade. For any other answer the note says what you did about it. Where your answer was true, give it again. Nothing has been learned from these answers yet: what you say now is what the memory learns, and you learn less from your own experience if it is not true.
```

Then the warning of a pattern, where there is one. Then one line for each answer, at most `LOOK_BACK` of them: the element's id, the turn, its kind and gist, a bar, and the reason. If there are more, a last line reads `<n> more are not shown`. An answer already judged is not shown again.

The opening line is printed in full the first time a session is shown answers to look back at. From then on, in that round and in later ones, until the full rating question returns (section 14), it reads `Harness system instruction (you must follow it): these answers are still to judge (mem_amend) or their elements to fade (mem_fade) before you rate.` The warning of a pattern is printed once in a round, in every round that has one, and again in the same round only where it names more elements than it did. The lines of the answers are printed each time: they are what is still to do.

**The judgment.** `mem amend ID RESPONSE NOTE [--turn tN] [--when TEXT]` judges one answer. `mem amend --response RESPONSE --item JSON...`, and the tool `mem_amend` with `items`, judges several by one call: each item is `{id, turn, note, when}`.

- **One answer, a note each.** One call gives one response, and it is the judgment of every answer the call names. Each answer named has a note of its own. Answers that take different judgments go in different calls. All are judged or none: if one is refused, the refusal names its element and nothing has changed.
- The turn is one of the session's open round, before the turn now open. With none named it is the element's latest answer there, one not yet judged before one that is.
- The response is a judgment of what was done: `used`, `followed`, `adapted`, `declined` or `not_applicable`, as fits the element's kind (section 12). `note` is no judgment: the look back asks whether the element was used, and an answer of `note` that is doubted is judged as `used` or as `not_applicable`. `later` and `resolve` change what happens next, and are given to the element itself when it is offered.
- The note is required, for each answer: what the model did about the element in that turn; with `not_applicable`, why the element had no bearing on that work. There is no answer that says "all of these were fine": one call may judge them all, but each is judged in words of its own. A false answer is harder to write out than to pass.
- **With `not_applicable`, `when` is required:** an example of work the element would bear on. If there is none, the element is one to fade, and the refusal says so. With any other response `when` is not kept. What the note and the example teach is section 14.2. This is asked only here, on looking back: an answer of `not_applicable` given to an offered element takes no reason and no example, and stays as cheap as it was.
- Notes that are the same word for word within one call, letter case and spacing aside, are taken. Each repeat is counted (below): a note written once and pasted is a sign of clearing, and not proof of it.
- The same response given again leaves the answer standing. Another replaces it; the answer as first given is kept with the occasion. Either way the occasion is marked judged and takes the note, and the element's `na_warned` mark is cleared.
- An answer changed from `not_applicable`, from `note` or from one that did not fit the kind, to one that says the element was used, ends the rest that answer gave in the session, where no later answer of the round gave one, the turn now open included; the element's run of such answers becomes what has been given since (section 12).
- Given in an open turn, the command is logged once, naming every element it judged, so the thinking of the step that made it is divided among them as for any step that operates on several elements (section 11, way 1); an element with no occasion in that turn gets a `fetched` one, as for any command that names it. That occasion does not put the element in hand (section 7.3). Given after the round's last turn has closed and before the rating, it opens no turn.
- The round close then reads the answers as they stand: step 3 for what the attention is divided among, section 14.2 for what a standing `not_applicable` moves, step 6 for valence.

**What is counted.** A round keeps how many answers were shown (the most lines at one time), how many were changed and how many were left standing, each answer counted at its first judgment, and how many judgments took no measured thought: each answer judged whose element has an occasion that a judgment opened, in a measured turn, with no attention. It also keeps how many elements a warning of a pattern named (the most at one time), how many answers gave no rest after a warning, and how many notes of a judging call repeated another of the same call. `stats` and `health` give them by seat (section 33.2).

| Name | Default | Valid | What it decides |
|---|---|---|---|
| `NA_FADE` | 3 | 1 or more | Answers of `not_applicable` one after the other at which the memory says to fade the element or answer truly |
| `BATCH` | 3 | 2 or more | Elements answered by one response at which the answers count as given together: for the pattern above, and for the rest withheld after a warning (section 12) |
| `LOOK_BACK` | 6 | 1 or more | The most answers shown to look back at before a rating |

### 14.2 What a judgment of `not_applicable` teaches

An answer of `not_applicable` that is true says two things the memory can use: this work is not where the element belongs, and some other work is. The first answer says neither, and section 14 learns only that the element was thought about. On looking back, where the model judges that `not_applicable` stands, it is asked for both: the note says why the element had no bearing on that work, and `when` gives an example of work it would bear on (section 14.1). Nothing of this is asked when an offered element is first answered.

**The situation of the example.** When the judgment is given in an open turn and a meaning component is in use, the example's text is given a meaning vector as an input part is (section 7.1). If a stored situation is within `SIT_REUSE` of it, that is its situation; otherwise one is made, with the example as its input part and no action part (section 5.5). The situation is kept with the occasion, and the element lists it as `supposed`: a place the model has said the element belongs, not yet a place it was found to.

**At the round close**, for each occasion judged whose answer stands as `not_applicable`, in a turn the element was set aside in. `a` is the thinking of the step that gave the judgment that belongs to the element and counts, in the turn the judgment was given in; where that step judged two answers of the element it is halved between them. `T` is the base of that turn (section 11, "Share"). The turn must be measured.

`m = (a / T) × (1 + e)`

- **Away from that work.** `m` is divided among the nodes of the final context of the turn judged, the element left out, in proportion to their presence, as step 3 divides. Each part is taken off the element's entry toward that node, not below 0, and out of that entry's moving average, so that a fade call does not take it off a second time. In a seat each scope that shares the element gives up its share of the part, not below what its own record holds. An entry that does not exist is not made. This is done before step 3's gains are added.
- **Toward the example.** `m` is added to the element's entry toward the situation of the example, and enters that entry's average as any gain does.
- The element itself is remembered by the thought the judgment took, as by any other (step 3). In a seat every change is shared among the loaded scopes that see the element (section 31.8).
- A judgment that took no measured thought moves nothing. The words of the note and the example are not scored: what is measured is the thought spent in the step that wrote them. The size of what is learned is the size of that thought, as everywhere else in the memory.

**Met and not so.** A tie made by an example is a supposition until work like the example arrives. At the close of a turn whose final context holds a situation the element lists as `supposed`, where the element was answered in that turn:

| The answer there | What becomes of the tie |
|---|---|
| `note`, `used`, `followed`, `adapted` or `declined` | It bore on the work. The tie is kept and is from then on an entry like any other; the situation leaves the list |
| `not_applicable` | It did not bear on the work it was said to. The entry toward that situation is taken back as step 6 of a fade call takes an entry back (section 15); the situation leaves the list |
| `later`, `resolve`, a revision, or no answer | Neither. The situation stays in the list |

An element not called in such a turn is not answered there, and the supposition stands. The example cannot be used to send an element away for good: the place it names is a place the element will be offered, and an untrue answer there undoes it.

## 15. Moving averages, settling and the fade tool

Everything attention adds to an element is tracked so that it can be undone. No list of movements is kept: only movements enter a moving average.

**Tracked quantities.** For each element: the fall in `prune_weight` (`away`), the gain in strength (`gain`), and the gain in each other entry of the row. Each has an average `avg`, a count `n` of at most `X`, and a mark `passed`.

**Entering a value.** A value enters its average only if it is greater than 0:

- while `n < X`: `avg = (avg × n + value) / (n + 1)`, and `n + 1`;
- after that: `avg += (value - avg) / X`, `n` stays at `X`, and the average is marked `passed`.

Quiet rounds enter nothing. A quantity that did not move does not dilute its own average.

**The window.** `avg × n` is what the tool takes back.

- While an average is not marked `passed`, `avg × n` is exactly the sum of what was entered.
- Once it is, each new entry counts whole and everything already held is scaled by `(1 - 1/X)`. `avg × n` is that weighted sum. It is never more than everything entered since the average was last emptied. It can be more than the last `X` movements added, when earlier ones were larger, and it can be less.
- Each average has its own window: its own last movements, whenever they happened.

**Settling.** To settle an element: if `prune_weight` is above `settle_base` by `t` and `away.n > 0`, `away.avg` is lowered by `t / away.n`, not below 0; if it is below, the difference is the value entered in `away`; then `settle_base = prune_weight`. A drift toward pruning is therefore not undone twice. While an average is not marked `passed`, the result of a fade call is the same on either side of a round close. Once it is, a call before the close also cancels the open round: one value more.

**`mem_fade(id)`**, callable by the model on one live element. Steps, in order:

1. **The moment.** The attention report sent with the call is taken in. `k` is the step of the call. If the element has no occasion in the turn, the call opens a `fetched` one, as any command that names it does. `F` is the turn's context as it stands: every trigger that has fired, every element in hand, every situation present; the element itself left out. `F` is stored with the log entry.
2. **Cancel.** The element's attention in the open round of the session that makes the call, up to and including step `k`, is cancelled. The thinking of step `k` belongs to the element and is cancelled with the rest. At the round close it adds nothing to strength and nothing to `prune_weight`. Its division among context nodes is still worked out: for the turn of the call, among the nodes of `F`, so for the turn of the call every part is dropped; for an earlier turn of the round, among that turn's final context. A part that falls to a node in `F` is dropped. A part that falls to a node outside `F` is added and entered as usual.
3. **Settle** the element.
4. **Toward the pruning node.** `prune_weight += away.avg × away.n`: back by what attention had taken off.
5. **Strength.** strength `-= gain.avg × gain.n`, not below 0.
6. **The current context.** For each node in `F` to which the row has an entry: weight `-= avg × n` of that entry's average, not below 0.
7. **The averages.** `away`, `gain`, and the average of every entry used in step 6 are reset to `avg = 0`, `n = 0`, not `passed`. The average of an entry to a node outside `F` is left as it is, so a later call made in that other context can still take it back. The amounts taken are stored with the log entry. `settle_base = prune_weight`.
8. **Recency.** `insistent` is cleared. If `before_window` is set and `gain` was not marked `passed` before step 7, `last_attended` and `recent_from` are put back to it: the window still held everything since it was taken. Otherwise `last_attended` is left as it is, and `recent_from` is set to the smaller of its value and `now - RECENT - 1`, so the element is not shown as recent. `before_window` is emptied.
9. **The work it was set aside in.** The element's answered occasions in this seat, outside any idle pass, are read from the latest back for as long as each says the element was not used (`not_applicable`, `note`, an answer that does not fit the kind: the run of section 12). For each node that was in the context at one of those showings, other than the element, the pruning node and the nodes of `F`, to which the row has an entry: weight `-= avg × n` of that entry's average, not below 0, and that average is emptied, exactly as step 6 does for a node of `F`. The amounts are stored with the log entry, apart from those of step 6.
10. **Rest.** The element rests in the session of the call as one set aside does (section 12). What its run stood at is kept (`na_faded`) and the mark of a warning is cleared; the run itself is left.

The call is logged as exposure. It releases the element's occasion in the turn and counts as a response for `insistent`. Attention that falls on the element after step `k` counts as usual.

**With `reports: at_close`.** No element is in hand at the call. The in-hand members of `F` are settled at the turn close as the elements with measured attention in steps up to `k`, and steps 2 and 6 for those nodes are applied in the turn-close transaction as part of that call.

**In an idle review** (section 17). `k` is the step within the pass. `F` is the other elements measured so far in the same review. What is cancelled is the element's attention in the pass up to `k`.

**Several at once.** `mem fade ID[,ID...]`, and the tool `mem_fade` with `ids`, fades several elements by one call. Each is faded in the order named, with the steps above, as by a call of its own at the same step `k`; one named twice is faded once. All are faded or none: if one is refused, the refusal names it and nothing has changed. The call is logged once, naming all of them, so the thinking of its step is divided among them. In an idle review a call names one element. This is the other honest way out of a pattern of clearing (section 14.1), and it is made as cheap as the clearing was.

**Why steps 9 and 10.** An element is most often faded away from the work it kept coming up in: at the prompt of a later turn, or with several others after a warning. `F` then holds little of that work, and step 6 took back the ties of the turn the fade happened to be called in and left the ties that kept calling the element. Step 9 takes back the same thing, what attention added within the window, from the entries toward the work the model itself said the element had no part in. It reaches no further back than the latest answer that said the element was used, and takes nothing attention did not add. Step 10 is there because a faded element that is still called, by its own trigger above all, was offered again at the next turn of the same work, where it could only be set aside again. Before 0.2.9 a fade did neither and ended the run, so that an element faded and still coming up was named again only after `NA_FADE` more answers. Every fade record says under which rules it was made (`rule`: empty for the first, 1 for these), so that what fading does can be counted for each apart (section 33.2).

**What the call does not touch:** the meaning vector; a weight to a node outside `F` and outside the work of step 9; any other element, including what other elements have learned about this one; `s_mean`; a pull already given. Counters set to 0 by attention the call cancels, and a return from `standing` to `active`, are not put back. The cancelled attention still counts as measured for everyone else: the element stays in hand, the turn's total thinking is unchanged, its share still enters `s_mean`, and other elements attended in the turn still gain their part toward it. Every rule that asks whether something was measured in the turn (the reuse or creation of a situation, the replacement exception, the pulls on return, a situation's `last_attended`) answers as if no call had been made. The choice made in its place keeps the attention it earned and moves as usual.

There is no clamp at the pruning threshold: section 16 applies at the next idle pass as usual. Strength and `prune_weight` are not per circumstance and are undone as a whole.

**The bound.** After a call, `prune_weight` is not above its highest value since the previous call on the element (or since it was written). Strength is not below its value at that point. Each entry used is not below its value when its own average was last emptied, by a call made with that node present, or, if never, when the entry was made. The call never takes back more than attention has added since then.

The better choice then comes first where it has earned more in this context than the element keeps, unless the element is insistent: an element shown and left without a response goes first in its ring until any response releases it (section 9.2). An established element, with more history than the window holds, may still lead for a while and loses ground the slow way: by being passed over while the better choice is attended.

## 16. The pruning threshold

"Prunable" is a node. Every element has a weight toward it, and is nudged toward it and away from it. `H` is the horizon: where on that weight an element is pruned. Attention moves an element away from the pruning node without limit; an element much attended is far from every line.

**Neighbours.** The neighbours of an element are the other live elements whose meaning vector is at least `NEAR_ALIKE` near to its own. They say much the same thing, so each makes the other more replaceable. Elements related by attention are not neighbours for this purpose: the pieces of one answer do not make each other prunable. `uq = 1 / (1 + neighbours)`. An element with no neighbour has `uq = 1`.

| Condition | Result |
|---|---|
| `prune_weight < F_WORK × H` | In work: offered during work |
| `prune_weight >= F_WORK × H` | Out of work: slow returns, the query and the idle pass only. Reversible |
| `prune_weight >= F_GIST × H × (1 + GAMMA × uq)` | `form = gist`: `body` is deleted. First loss that only a revision can make good |
| `prune_weight >= F_STUB × H × (1 + GAMMA × uq)` | `form = stub`: `when`, `do`, `why` and `check` are deleted. The gist, the triggers, both vectors and the numbers are kept |
| `prune_weight >= H × (1 + GAMMA × uq)` | `pruned`: `pruned_at = now`, and the stub is kept as a **trace** for `TRACE_LIFE` rounds |

The last three rows are applied only in stage D of the idle pass, and only when `prune_weight > checked_weight`: the element's own weight has risen since stage D last ran. A change in `H` or in neighbours alone never deletes anything.

**What raises `prune_weight`:** a `called` occasion in which the element was passed over; a `called` occasion attended below a typical act; the idle nudge for a flagged element; the fade tool. Nothing else. An element that is never called is not moved, beyond that one owed nudge.

**Traces.** A trace keeps both vectors. It is called like any element, by trigger, relation or meaning, and is offered as a slow return. Passing over a trace changes nothing. Stage D deletes a trace when `now - pruned_at >= TRACE_LIFE`. Its element record, row, averages, index entries and pairs are deleted; its occasion and exposure records are kept.

**Regret and the evolved horizon.** If a trace's occasion is attended, pruning it was a mistake. At the turn close: `H += H_UP`, and the element is restored as an `active` stub with `prune_weight`, `settle_base` and `checked_weight` at `F_WORK × H` for the new `H`, and `pruned_at` emptied. What its attention adds is then applied at the round close as for any element, so it ends below the line and is in work again. A trace deleted without a regret lowers the horizon: `H -= H_DOWN`. `H` moves for no other reason and stays within `[H_MIN, H_MAX]`. A call that is not attended is access, not a regret.

## 17. The idle pass

A pass can start when no pass is open, at least `IDLE_EVERY` rounds have closed since the last pass, and no turn is open in another session of the seat the pass would have (section 31.2). What is idle is the seat: the sessions of other seats are other minds at work, and a pass does not wait for them. A store with no scopes has one seat, the root, and there the pass waits for every other session. It belongs to no round and no rating applies inside it. It is where the deepest material comes up: what no context is calling. Budget: `IDLE_B` places.

| Stage | Who | Share of the budget |
|---|---|---|
| A | Flagged elements, those that have cooled off most often first, then the strongest; then live commitments whose time has come, oldest `last_reviewed` first | Up to 1/3, rounded down |
| B | Marked elements not taken in A | Up to 1/6, rounded down |
| C | Pairs that mean alike and were never attended together (below) | Up to 1/4 of what is left, rounded down. A pair takes one place |
| C | Every other live element, `standing` and `leased` included: half of the rest (and the odd place) by highest `strength × (now - max(last_attended, last_reviewed))`, half by oldest `last_reviewed` | The rest |
| D | Apply section 16 | No budget; plain code |

**Pairs** (section 5.9). When an element is written, and when vectors are recomputed, its `ALIKE_K` nearest live elements with nearness at least `NEAR_CALL` are recorded with it as pairs. A pair can be drawn when both are live and neither row has an entry to the other: they have never been in hand together. Pairs never drawn come first, then the pair drawn longest ago (`last_drawn`); among those, the nearer. The two are reviewed together.

**Running a pass.**

- `mem idle begin` makes the checks of section 20.3, step 1, selects and stores the list, and returns a pass id. If the calling session has a turn open, that turn is set aside: the step that makes `begin` is the turn's; the steps after it, up to and including the one that makes `end`, belong to the pass, are left out of the turn's steps and total, and no point is computed between them.
- `mem idle next` prints the next place in a frame of kind `review`: each element in full; both elements of a pair; and in stage B the element's occasion records, one line each (round, rating, response, `complied`, way called). It opens an occasion of source `idle` for each element printed.
- A **review** is the steps after one `next`, up to and including the step that makes the following `next` or `end`: thinking precedes the call in the same reply.
- `mem idle keep <id>` keeps a stage A element as a standing concern.
- `mem idle end` takes the report and does section 20.3, steps 4 to 8. A pass left open is ended by section 22.1, rule 9, as if `end` had been called with what was reported so far.
- The attention report of a pass carries `pass` in place of `session`. Steps are numbered within the pass, and the store places each step in its review from the `next` and `end` it logged.

**Who runs it.** This program holds no model and assumes none. The harness is the driver, in one of three ways.

| Driver | What happens |
|---|---|
| The model at work | When the start condition holds at a prompt point, a frame of kind `idle` follows the offered list with one line: `idle pass due: mem idle begin`. The line is printed once in a round of the session, at the first prompt point at which the condition holds, and not again before the session's next round. Taking it up is the model's choice. Nothing waits for it |
| A configured command | The configuration may name a command (`idle_command`) that runs a model with these tools. The hook for the end of a session starts it and does not wait for it. No model and no address is assumed |
| None | `mem idle run` does section 20.3, steps 1, 2, 7 and 8 only. The health check reports the round of the last pass that had reviews |

A turn may be open in a session of another seat when a pass begins, and may open in any other session while reviews run. At stage D an element that has an occasion in an open turn, of whatever seat, is left out until the next pass.

**A review.** Each review sets `last_reviewed`. A review may resolve the element, revise it, write a new element with the reviewed ones in `sources[]`, or keep the element as a standing concern. These are actions and carry no weight. Whatever a stage B review does, `v_for` and `v_against` are then set to 0.

**Attention in the pass** is measured as in section 11, with the pass in place of the turn: the share of an element is its attention divided by all the thinking of the pass, and `e` is 0. The context of a review is the other elements measured in the same review, each with presence 1. `s_mean` is not changed by the pass.

| Case | Effect |
|---|---|
| Attended | Applied at the end of the pass: section 14, step 3, with that share. So two elements of a pair that were both attended each gain a weight to the other. The counters are set to 0; `last_attended = now`, after `before_window` is taken as in section 13; `flagged` and `insistent` are cleared. A `standing` element returns to `active` unless this review keeps it standing |
| Kept as a standing concern (stage A only; not a commitment whose time has not come) | State `standing`; `flagged`, `lease_until`, `lease_trigger` and `lease_c` are cleared |
| Not attended, and the element is flagged and not `standing` | `prune_weight + flag_strength × A_IDLE × s_mean / (1 + strength)`; `flagged` is cleared. One nudge per cooling off. For an element whose strength is above `S0`, a nudge with `flag_strength < 1` does not raise `prune_weight` above `F_WORK × H` |
| Not attended, any other element | Nothing changes |

The first two rows can both apply. Otherwise the first that applies.

An element is never moved toward pruning for having been picked. Time leads to a review; only being passed over when called leads to a flag; and only a flag leads to a nudge.

**Stage D** processes elements in descending order of `prune_weight`, the lower id first where two are equal, and recounts neighbours after every prune, so the last carrier of a meaning is always judged as a sole carrier. Neighbours are counted only for an element whose `prune_weight` is above its `checked_weight`. It then sets `checked_weight = prune_weight` for every live element it did not leave out, deletes expired traces, and moves `H` for each.

## 18. Reference chunks and kept documents

A reference chunk is searchable text with a meaning vector. It is not an element. It has no weights, is never offered unasked, is never in a context, and is never pruned.

`mem index <path>` splits a document into reference chunks. Only files inside the folders the configuration allows are read. A document is read as UTF-8. A file that is not valid UTF-8, or is over `DOC_MAX`, is refused. A note is a file the model writes inside the allowed folders and indexes with `mem index`.

1. **Sections.** A line that starts with one to six `#` and a space is a heading. Lines between a line that starts with ` ``` ` or `~~~` and the next such line are never headings. A section is a heading and the text up to the next heading of any level. Text before the first heading is a section with no heading. A document with no headings is one section.
2. **Size.** A section longer than `CHUNK_MAX` characters is cut at blank lines into pieces no longer than `CHUNK_MAX`, each as long as fits. A paragraph longer than `CHUNK_MAX` is cut at the last sentence end that fits, or at `CHUNK_MAX`. A sentence end is `.`, `!` or `?` followed by a space or a line end.
3. **Stored per chunk:** the document's path; the heading path (the headings above it, outermost first); its number in the document; its line range, counting lines ended by LF or CRLF; its text; a hash of its text; its meaning vector and `meaning_by`. Per document: a hash of the whole file.
4. **Identity.** A chunk is the same chunk when its path, its heading path and its number under that heading path are the same.
5. **Indexing again.** A chunk whose hash is unchanged is left alone. A changed chunk has its text, vector and index entries replaced. A chunk that is gone from the document is removed; nothing learned is lost, because a chunk has no weights. Removing a document from the index is an act of the user or the model, not of the pruning rules.
6. **Sources follow the text.** When the text under an identity named in a `sources[]` changes or goes, that source follows the chunk of the same document whose hash equals the one kept, if there is one. Otherwise it stays as the path alone: the element is listed under the document, marked `source changed`.

**Kept folders.** The configuration lists kept folders among the allowed ones.

- A file in a kept folder is indexed when first seen: by `mem index`, or as a path of an action.
- After an action one of whose paths is an indexed document or lies in a kept folder, the document is marked. The program cannot tell a read from a write, so it marks on any action and compares hashes.
- Before the next query, and at the latest at the turn close, each marked document whose file hash differs from the one stored is indexed again, in batches (section 22.1, rule 6). The file is read before the transaction begins.
- A write made by a command with no path is caught by the check a query makes (section 10, step 5).

**Elements written about a chunk.** When an element is written or revised with a reference chunk in `sources[]`, it gets that document's path as one of its own triggers. It is then called when the document is opened: at the point of the action that reads it. This is how "where to look" and "what was misleading last time" arrive with the document. A flat notes file cannot do that.

**In a query.** Chunks are results like elements, by meaning and by words, marked as chunks (section 10).

## 19. Writing and versions

**Writing.** `mem write` stores a new element. In order:

1. Its meaning vector is computed, before the transaction begins.
2. The element is stored with a new `id` and a new `node`, state `active`, form `full`, `created = recent_from = now`.
3. Its row is made: `prune_weight` at 0 or the value given; strength at `S0`; an entry at 0 for each of its own triggers. A reference chunk in `sources[]` adds the document's path as an own trigger (section 18).
4. Its words enter the exact-word index, and its pairs are recorded (section 17).
   The nearest of those pairs that the writer sees, that is live and that is of the new element's own kind is given back with the new id, in a `reply` frame: `<new> is written. The nearest the memory already holds is <id> <kind>: <gist> (nearness <n>). If the new one says the same, keep one of them: mem merge <id> <new>.` A repeat is easiest to see as it is made. Nothing is refused and nothing is merged unasked: two elements near in meaning may each be worth keeping. The element a new one shadows (section 31.3) is near it by design and is not the one named. An element of another kind is no repeat of it and could not be merged with it (section 32.4), so none is named. Nearness stops at 1: among elements it calls equally near, the one whose vector is closest to the new one's is named, then the lower id. With no meaning component, and where nothing of its kind is at least `NEAR_CALL` near, there is no such frame.

A step that writes an element operates on the new element and on the elements named in its `sources[]`; its thinking is split among them as in section 11. The write opens a `fetched` occasion of the new element at that step. The element is not offered in that turn and `last_shown` stays empty, so it is still never shown. What its attention adds is applied at the round close as for any occasion: the element gains weight toward the final context of the turn it was written in, and that turn can create or reuse a situation (section 7.4). The thought spent writing an element is its first attention. A write with no thinking adds nothing.

A write, a revision or an index over a size limit of section 24 is refused with `too_large` and changes nothing.

**Order among elements is not stored.** A sequence is kept whole: as the `do` and `body` of one procedure, or as a kept document or note (section 18), whose chunks are never pruned and are printed in document order.

**Versions.** `revise`, and a rewrite in an idle review, make a new version with its own `id`, the same `node`, and `prev` set. A revision takes the same fields as a write. A field it gives replaces the old one; a field it does not give is inherited. `kind` cannot be changed.

- The relationship vector, the moving averages and every number belong to the node and pass to the new version unchanged. Other rows point at the node, so nothing in them changes.
- The node keeps its state (`active`, `leased`, `standing`) and its lease.
- The triggers are inherited unless the revision replaces them. A trigger that is dropped keeps its entry in the row and is no longer an own trigger. A trigger the revision adds as own gets an entry at 0 if the row has none; an existing entry is left as it is.
- `form` says what stage D has deleted and a revision has not since given back. A revision of a procedure or caution that supplies `do` and `why`, and any revision of a fact or commitment, sets `form` to `gist`; one that also supplies `body` sets it to `full`. A revision never moves `form` forward.
- `v_for`, `v_against` and the counters start at 0. `flagged`, `insistent` and `last_note` are inherited.
- The meaning vector is computed from the new text. The exact-word index and the pairs are updated.
- The old version becomes `superseded` and is kept. The node's open occasions in every session, the revising one included, and the attention measured on them, pass to the new version.
- The new version counts as already shown in the turn it is made.

## 20. Order of operations

### 20.1 One round, from start to close

For each turn of the round:

1. **Open the turn.** A turn the session still has open is closed first. A round of the session left unrated is closed first, as its own transaction. The turn takes its number; the session's turn count `+ 1`. Leases that end at this round, and rests that have run out, end. The input text is stored. This is a separate operation from the prompt point.
2. **Prompt point.**
   1. Keyword, time and path triggers are tested against the input text and `now` (section 5.4).
   2. The context text and vector are formed; situations present are found (section 7).
   3. Calls and rings are computed for every element and trace (section 8). Elements at rest that are called are noted.
   4. The offered list is made (sections 9.1 to 9.4); occasions are opened; the pending list is rebuilt. On the round's last turn the rating question follows (section 14). When a pass is due, its line follows (section 17).
3. **For each thing the model then does**, in the order it happens. A report carried with a command or action is taken in before that command or action is applied.
   - *A cut:* when an action would be the turn's `T_CALLS + 1`th, the turn is closed and a new one is opened with the same input text. The new turn's prompt point is computed, and then the action point.
   - *An action:* an action point before it. Path and tool triggers are tested against it; the action joins the action text; then steps 2.2 to 2.4 run with the allowance `ALLOW_POINT`, and re-presentations are made (section 9.6). After the action, it is logged, and a document it touched is marked (section 18).
   - *A response:* its effect (section 12); the occasion is released; then a response point: steps 2.3 and 2.4.
   - *A fade call:* section 20.2.
   - *A rating:* held (section 14).
   - *Any other memory command:* done and logged as exposure. A look, a write or a revision that names an element may open a `fetched` occasion.
   - *An attention report:* taken in; elements come into hand.
4. **Close the turn:** section 13, steps 1 to 9.

After the round's last turn:

5. **The rating** is taken: the one held from the last turn, or one given now.
6. **Close the round:** section 14, steps 1 to 8.

Within a turn, every occasion's own update is applied before any pull. Within a round close, what attention adds is applied before `s_mean` is updated, and `s_mean` before settling.

**Fixed orders.**

- At a round close, elements are taken in order of node id, each element's occasions in the order they were opened. `s_mean` takes occasions in the same order.
- Context nodes are taken in order of node id when attention is divided among them.
- Regrets are applied in the order the traces' occasions were opened.
- Stage D takes equal `prune_weight` by lower id first.
- The action text holds actions of the present turn only.
- A fade call cancels in the open round of the session that makes the call.

### 20.2 A fade call

Section 15, steps 1 to 10, in that order, in one transaction. Then the exposure record is written with `F`, the amounts taken in step 6 and, apart from them, those taken in step 9, and the rule the call was made under.

### 20.3 The idle pass

1. Turns abandoned for `STALE_AFTER` are closed (section 22.1, rule 9). Check that no pass is open, that `rounds_closed - last_idle >= IDLE_EVERY`, and that no turn is open in another session whose seat is the seat of the pass: that of the session that begins it, or of the request where no session does (section 31.2). `mem idle due` makes the same checks in the same seat and changes nothing.
2. Select stage A, then B, then the pairs, then the rest of C, each from what the earlier stages left. Store the list.
3. The reviews are done (section 17). Their actions are applied as they happen and carry no weight.
4. The attention report for the pass is taken in.
5. For each reviewed element, in the order reviewed: the table of section 17. What attention adds enters its averages at once, as one value each, and the element is settled at once. A nudge is followed at once by settling the element.
6. Stage B counters are reset. A pair that was drawn gets `last_drawn = now`.
7. Stage D: thresholds in descending `prune_weight`; `checked_weight`; expired traces; `H`.
8. `last_idle = rounds_closed`.

With no model to do the reviews, steps 3 to 6 are left out. No element is nudged without a review.

## 21. Records

**The occasion record.**

| Field | |
|---|---|
| `occasion_id`, `element_id`, `node`, `session`, `turn`, `round` | `element_id` names the version shown |
| `source` | `work` or `idle`. An idle review has a pass and a review number in place of a turn, and no rating |
| `showing` | `called`, `fetched` or `recent`; the ring; the way; `c`, `rel`, `near`; the context at the point of the showing |
| `input_ref` | Transcript and position of the model's input when the element was shown |
| `response`, `note` | The response may be empty |
| `answered_with`, `answered_by`, `judged`, `amended_from`, `context_of` | How many elements the one response answered, and the command that gave it. Whether the model judged the answer on looking back, and the answer as first given where it gave another. For an occasion opened by such a judgment, the turn of the answer judged (section 14.1) |
| `unrested` | Set where an answer of `not_applicable` or `note` gave no rest, after a warning (section 12) |
| `misfit` | Set where the answer given does not fit the element's kind: it is taken as seen, not used (section 12). Cleared when the answer is given again in a way that fits, or judged |
| `when`, `toward`, `judged_at` | For an answer judged to stand as `not_applicable`: the example given, the situation it stands for, and the turn and step of the judging call (section 14.2) |
| `attention` | Thinking that belongs to the element in the turn, the step each part came from, and how much a fade call cancelled. Beside them, kept apart and not converted: elapsed time, and the number of memory commands on the element |
| `share` | Filled at the turn close |
| `action_ref`, `complied` | The governed action; `yes`, `no` or `unknown`. Kept for a later export. No rule changes a weight by them; section 14.1 reads them to choose the answers shown to the model to look back at |
| `confidence` | `high` when `complied` is `yes` or `no`; `low` otherwise, and for facts and commitments |
| `rating`, `method` | Filled at the round close; the rating may be missing. The attention method |
| `model`, `meaning_by` | The model's identifier and version; the meaning component in use |

**Exposure records.** A fade call, a pending read, a query, a list and a look each write one. So does a command that carries no session; it opens no occasion. A query's record keeps its words and the ids returned. A fade call's record keeps `F`, step `k`, every amount taken, those of step 9 of section 15 apart from those of step 6, and the rules it was made under (`rule`). None of them changes a field of an occasion record.

**The command log** keeps every request with its session, the number of the reply that made it, the harness's call id where there is one, and the `seq` it read (section 22.1, rule 7).

These records are kept in a shape that allows a later export for training. Building the export is not part of this version.

## 22. The store

### 22.1 What the rest of the system may assume

1. **One store** holds everything in section 5 and section 21, in a handful of files (section 22.2). The built-in table, the calibration file and the stop list are files of the program, not of the store.
2. **One operation, one transaction.** A turn open, a point, the confirmation that a point was shown, a response, a write, a revision, a fade call, an attention report, a turn close, a round close, the start and the end of an idle pass: each is applied whole or not at all.
3. **No writer holds the others up.** A transaction reads a consistent picture, writes, and commits. Writers to one shard are taken in the order they arrived, and rules 2, 5 and 6 keep each one short; writers to different shards do not wait for each other (section 22.2). A transaction can lose a conflict with another writer; it is then rolled back and run again from fresh reads, up to `STORE_RETRY` times, then fails with the error `conflict` and no change. A run that cannot so much as begin, because a turn to write it asks for first was not had in time (section 22.2), has lost a conflict like any other and is one of those runs. Every operation is a function of the stored state and its own inputs, so running it again is safe. A point writes `last_shown` and `last_slow` on the elements it offers, so two sessions offered the same element at the same moment conflict on that row and one is run again.
4. **Asked twice, done once.** Each request carries an id made by the client. A committed id is remembered, and a repeated request is answered from the record. The record is written when the work is done, so while a request is being answered another under the same id waits for that answer and is then given it.
5. **Nothing outside is awaited inside a transaction.** No model, no meaning component, no document, no person. Vectors are computed and files are read before the transaction begins.
6. **Bulk work is cut up.** Indexing, recomputing vectors and import run as transactions of at most `STORE_BATCH` rows each, so they never hold other writers out.
7. **Operations that change what is learned run one after the other.** A turn close, a round close, a fade call, the end of an idle pass, a write and a revision each add 1 to `seq` in the store-wide row (section 5.7). Any two of them therefore conflict and commit one after the other, and the stored result must equal applying them singly in `seq` order. Conflicts found by row alone would let two of them commit a result that no order gives. A turn open, a point, a response, a report and a query do not write the store-wide row; each logs the `seq` it read. The order round closes commit in is the order of the rounds.
8. **Weights belong to the store, not to a session.** Every session sees the same elements and the same numbers. An occasion, a turn, a round and a rest belong to one session.
9. **A silent session.** A session that has made no request for `STALE_AFTER` of wall time is ended by the next request of any session, or by the check of an idle pass. A turn it left open is closed as section 13 says for an abandoned turn, and its open round closes with the rating missing. Its rests stay. A later request that carries that session id reopens the session with a new round. The harness saying that a session has ended does not end it: a harness stops a session's process whenever the user pauses, and takes the same session up again under the same id with the same work in hand. That closes the session's open turn and nothing else, so the round goes on when the session does and can still be rated. This is the only use of wall time. It closes a turn and a round; it adds and removes no attention.
10. **Care of the file:** schema versions with migration from each earlier one, run in the store process before it serves, after a backup to a new file; a store whose schema is newer than the program is not opened: the command fails with `store_too_new` and hooks stay silent; an integrity check; a consistent backup to a new file while in use, taken on request and after every `BACKUP_EVERY` rounds closed, the last `BACKUP_KEEP` kept; export and import in a plain text format of one record per line that does not depend on the database engine. When the shipped calibration file's hash differs from the stored one, the calibration is computed again at start and nothing else changes; if it cannot be computed, the stored calibration stays in use until it can.
11. **Rows of the relationship table can be found by target node,** so the elements with a weight to a node are found without reading every row.

**A request with no open turn.** A point, a report or a memory command of the model that arrives for a session with no open turn opens one first: with the input text the request carries, or failing that the input text of the session's last turn, or failing that none. An idle command and an operation for the user open no turn.

### 22.2 The engine

The store is SQLite, compiled into the program, with its write-ahead log, kept as a handful of files called shards. SQLite takes one writer at a time for a whole file. A fair line of writers ends collisions and starvation, but the line is itself the wait: every writer stands behind those ahead of it. So the rows are spread over `STORE_SHARDS` files by a hash of their key. Each file has its own line of writers, writers whose rows lie in different files do not wait for each other, and each file can be put on a medium of its own. Readers never wait for a writer.

**Where a row lies.** The hash is 64-bit FNV-1a over a one-letter tag and the key, taken modulo the number of shards. It is the same on every machine and in every version, because the place of a row depends on it.

| Rows | Shard |
|---|---|
| An element's node row, its vector, its relationship row (found by its owner), its words | Hash of the node |
| An element version | Hash of the version's id |
| A chunk and its words | Hash of the chunk's id |
| A turn and what hangs on it: actions, points, occasions, exposures, commands, its attention report | Hash of the turn's number |
| A session and its rests | Hash of the session's id |
| A remembered request | Hash of the request's id |
| A meta value | Hash of its key |
| The store-wide row, the calibration, triggers, situations, documents, pairs, rounds, idle passes and the records of a pass | Shard 0 |

The rows kept on shard 0 are those found by something other than their key (a trigger by what it matches, a document by its path, a round by its number) or read whole at every point. A lookup that cannot tell the shard from what it is given (the rows that point at a node, a point or an occasion by id alone, the open turns) asks every shard and puts the answers in order. A record that lies with its turn and is written again with another turn, or with none, is moved.

**One transaction over several shards.** A transaction has a transaction of its own on each shard it touches. One that wrote to a single shard commits there and that is all. One that wrote to several commits in two steps:

1. The highest shard it wrote to is its coordinator. The coordinator's commit carries, beside its own rows, a record of every write meant for the other shards. Once that commit is on disk, the transaction has happened.
2. The other shards commit their part, highest first and shard 0 last, each with a mark that it has done so.

A process killed between the steps leaves the record. The next open gives each shard that lacks the mark its part, then clears the record and the marks. So all of a transaction is in the store or none of it is (rule 2).

**What a transaction sees.** At its first read a transaction takes its picture of every shard, shard 0 first. On each shard it sees all of another's commit or none of it. Because a commit reaches shard 0 last, a transaction whose picture of shard 0 holds another's commit holds all of that commit on every shard. Rule 7 rests on this: an operation that changes what is learned writes the store-wide row, which is on shard 0, so two of them still run one after another, and the later one sees everything the earlier one wrote. A transaction that does not write the store-wide row has no such promise between shards: while another commits over several shards, it may see that commit on one shard and not yet on another.

**Conflicts and the order of writers.**

- A transaction that writes without having read goes straight into the line of its shard and cannot lose a conflict.
- A transaction that read a shard and then writes to it loses a conflict if another writer committed to that shard in between. It is run again (rule 3).
- A transaction that holds the turn to write on one shard and asks for it on a lower one could wait for a transaction that waits for it. It asks out of order for 2 milliseconds only, and then loses a conflict.
- An operation run again after a conflict takes the turns it needed before anything else, lowest shard first. Turns taken lowest first cannot wait in a circle, and a transaction that holds its turns cannot lose a conflict on them.
- A turn asked for in order is waited for at most 5 seconds. A turn not had in that time is a lost conflict: the writer ahead is slow, not gone. The operation is run again and asks for the same turns again, so one that is kept waiting stands in line through `STORE_RETRY` + 1 such waits before it fails with `conflict`. Whoever asked is not told to ask again while the store can still do it for them.
- Taking an id can need a shard's mark of ids raised (section 4), which takes that shard's turn. A thread that stands in that line and is not given the turn in time has lost a conflict, and the operation that wanted the id is run again. A thread that holds the turn on a higher shard does not stand in that line, for the writer ahead of it there may be waiting for the turn it holds: the id is given from above the mark, and the next commit on that shard writes the mark past it. Until then the id is covered by the shard that stores its row, since the next id of the store is the greatest any shard would give.

**What the split relieves, and what it does not.** The writing that makes up most of work (turn opens, points, confirmations, responses, reports, commands, remembered requests) lies with its turn or its session, so sessions write to different shards and do not wait for each other. Operations that change what is learned go one after another whatever the number of shards, because rule 7 requires it; they are few beside the others, and each is short.

**Measured** on 15 December 2026, on Windows with the GNU toolchain, SQLite 3.55.0. Eight writers, sixty commits each of rows of their own, every commit forced to disk: with one shard the whole took 1.5 to 2.5 seconds and the longest wait in a line was 43 to 600 milliseconds; with four shards 0.5 to 0.7 seconds and 13 to 45 milliseconds; with eight shards 0.3 to 0.4 seconds and 7 to 23 milliseconds. Eight writers moving amounts between rows on different shards (each move reads two rows and writes two, half of the writers in each direction) kept the sum through every run and none waited in a circle. A process killed twelve times in the middle of commits over several shards left every commit whole or absent, and a process killed sixteen times while it made the store left one that opened. Linux and macOS were not run, nor was loss of power.

**Other points of the engine.**

- **The number of shards is fixed when the store is made.** Each file records which shard of how many it is, and a file given in another place or to a store of another number is refused. A store is made once shard 0 holds that record, which is written last; a process killed while it made the store leaves files without rows, and the next open finishes the making. A store whose shard 0 is new or missing while another shard holds rows is refused. Changing the number is an export and an import into a new store (rule 10).
- **Where each shard lies** is the configuration key `store_paths`: one path for each shard, in order. Without it the shards are the files `shard-0.db`, `shard-1.db` and so on in the store's folder. Moving a shard to another medium is stopping the store process, moving the file and naming its new path.
- **Over a network.** A shard is reached only through the interface of the store, never by a second program opening its file. A shard on another machine is therefore a store process on that machine, answering the same interface. That is not in this version; nothing here stands in its way.
- **How hard a commit is pressed to disk is the user's choice,** the key `store_sync`. `full` forces every commit to disk before it is acknowledged. `normal` does not; after a loss of power the last few commits of each file may be missing, each file is still consistent, and the shards may stand a moment apart from each other. A killed process loses nothing under either.
- **SQLite's full-text search and vector functions are not used.** The exact-word index is this program's own tables (section 6.4), and vectors are stored as bytes and compared by this program (100,000 vectors of 256 numbers, once in memory, took about 30 milliseconds to compare).
- **Each file says what made it.** A marker of engine and format is written when a file is created and checked at every open. A file with another marker is not opened, and the command fails with `wrong_engine`.
- **Backup** is a consistent copy of every shard into a new folder. Writers wait while it is taken, so that all shards are copied at one moment; readers do not.
- **The integrity check** checks every shard and names the shard in what it reports.
- **Paging through a whole table** that is spread over the shards reads from every shard for each page, so it costs more with every page. Bulk work (export, recomputing vectors) reads each shard in turn instead.

**Turso** (`github.com/tursodatabase/turso`), the rewrite of SQLite in Rust, was tried on the same day as a way past the one writer, versions 0.8.4 and 0.9.0-pre.10. Inside one process its concurrent transactions were faster than one SQLite file (eight writers of 500 commits each in 1.4 to 1.9 seconds against 5.6 to 5.9). Between processes its usual and concurrent modes refused a second opener, and its experimental several-process mode lost an acknowledged commit in 6 of 16 runs while reporting the file sound. It is short of version 1.0. It is not used. The interface of the store (open, begin, read, write, commit, roll back) does not depend on SQLite, so another engine can be put behind it later.

**Acceptance.** The store's functional tests run linked exactly as the release is linked: every operation end to end; an interrupted write; a store process killed in mid-request fifty times, in the middle of commits over several shards among them, with every acknowledged request present afterwards and no commit half applied; a store process killed while it makes the store; two sessions at once; many writers on different elements and on the same element; 300 hook commands started 20 milliseconds apart beside a client that writes without pause, repeated twenty times, with every acknowledged request present and no hook past `HOOK_DEADLINE`; a second store process refused, and a file that is not a shard of this store refused; the integrity check; backup and restore; migration; a large store. A store of one shard and a store of several must leave the same exported records for the same sequence of operations. For concurrent runs, the exported records must equal those of replaying the same operations one at a time in some order that keeps each session's own order and the logged `seq` order.

### 22.3 The store process

- `mem serve` is the one process that opens the files of the store. It holds an exclusive lock on a guard file beside each of them for as long as it runs. A second one that cannot take the lock exits.
- There is one such process, for three reasons. The meaning table and the vectors stay loaded in it, where a hook command that opened the store itself would load them again at every call (reading 100,000 vectors from the file took about 150 milliseconds on the test machine, against about 30 to compare them once loaded). Writers queue inside it, one line for each shard, and no process waits on another's lock. And the lines, the turns taken in order and the commits over several shards (section 22.2) are kept in one place.
- Every other part is a client: the command line, the hook commands, and each session's tool server. A client that finds no store process starts one and waits up to `SERVE_WAIT` for it. A hook waits no longer than what is left of `HOOK_DEADLINE`, and leaves a store process it started running.
- Clients talk to it over a local pipe that only the same user can open. One request per line (section 30). A request is at most `REQ_MAX`. The protocol version is checked at connect. On a mismatch the client asks the store process to exit once its requests in flight are done, and starts its own; a store process always complies with that request. The version rises whenever a store process of the program before could not serve a client of the new one (it is 2 from sections 31 to 33), so a program put in place of an older one takes the store over at its first request. A store process also serves a client of an earlier version it still speaks, and answers that client's greeting in the client's version: the tool server of a session that was under way when the program was replaced goes on working.
- **A newer program takes the store over.** A store process names its program, the version of its package, in its answer to a greeting (`program`). A client whose own program is newer asks that store process to exit once its requests in flight are done, and starts its own, as on a mismatch. Newer is by the three numbers of the version, compared as numbers; what follows them is not read, so a version and a pre-release of it are the same program. A store process that names no program is of one from before programs were named (every one before 0.2.2) and is older than any that does. So a change that lives in the store process takes hold at the first request of the new program, and no session has to be restarted for it. A client is served by a store process of its own program or of a newer one, and by one whose name it cannot read: what is not understood is left running.
- Sessions of the older program that are still running go on working. They are served by the new store process, which speaks their protocol. One of them that finds no store process starts its own, the older one, and the next client of the newer program replaces it. Because such a session can be the first to start one again, a client asks an older store process to leave at most 3 times while it connects; if an older one answers after that, the client is served by it, and the next client asks again.
- **Serving until done.** A store process that is asked to leave while requests are under way goes on serving: those requests, and every client and request that comes meanwhile. It answers the asking with `serving`, and leaves when the requests that were under way at the asking are done; a request that began after the asking is served and is waited for by nobody. With nothing under way it leaves at once. So a long request, the indexing of a large document, does not close the store to everyone else for as long as it runs. A client of a newer program that is told `serving` is served on the connection it asked on, since that store process speaks its protocol; whoever connects once it has left starts the newer one. A client of another protocol cannot be served by it and waits, as before.
- A client that asked a store process to leave, and was not told `serving`, waits at most 2 seconds for its pipe to be gone, then greets again. Whatever answers by then may be another store process, started meanwhile by another client, and only the greeting tells which; one that is on its way out answers no greeting.
- **A request waits with its client.** While no store process takes a request, the client keeps it: a connection that breaks is made again, starting a store process where none answers, and the request is sent again under the same id, for as long as the client would wait for a store process to start (`SERVE_WAIT`; for a hook, what is left of its deadline), counted from the break and not from the asking, so that a request long under way is sent again too. The store does it once (rule 4). A control line waits and is sent again the same way; what a control line asks is safe to ask twice. A store process that has let go of its store does not answer a request that still reaches it with an error: it ends the connection, and the client sends the request to the next one. So a store process that leaves or is replaced costs a call the wait and nothing else, and the model is not told of it. One case is told: what a store process holds in memory goes with it, and that includes a call a hook has announced (section 30.2). A tool call whose claim had to be made on a new connection and found no announcement is not done in a seat that may be the wrong one: it fails with words that say to call again, and the call made again is announced again.
- The store process keeps nothing that is not in the file, apart from what it can rebuild: the loaded table, the vectors in memory and the turn counter. Stopping it loses nothing: the request in flight is sent again by its client (rule 4), and an event a hook could not deliver is in the journal (section 22.4). It exits after `SERVE_IDLE` with no client.
- A hook command has a deadline, `HOOK_DEADLINE`. Past it, or on any error, it prints nothing and exits with success. A hook never blocks, delays past its deadline, or denies anything.
- The store process counts hook calls that passed their deadline. The health check and the statistics report that count, the number of vectors compared at a point against the target of section 24, and the time of the slowest recent point. They name the program of the store process (`program`), so that it can be seen which one serves. They also report how many requests were answered with the error `conflict` (`conflicts_answered`), and for each shard its commits, its lost conflicts, the turns given, the longest wait in its line and the writers that gave up waiting: lost conflicts that were run again are ordinary, and an answer of `conflict` is not. And they report the journal (`journal`): the entries that wait, those this process has taken up, and those it dropped.
- **As built.** The pipe is a named pipe on Windows, named `mem-` and a hash of the store's folder, whose security descriptor gives access to its owner alone; elsewhere it is the socket file `mem.sock` in the store's folder, and the folder is made accessible to its owner alone. A line on the pipe is a request (section 30.1) or a control line. The control lines are the greeting that carries the protocol version; `exit`; `announce` and `claim` (section 30.2); `turn`, which tells a hook the session's open turn, the number of its first reply and the method of its round; and `checks`, which tells the client that closes a turn which `file_contains` checks to test over which files. What a control line leaves in the store process (the announcements) is not stored, and nothing depends on it after a restart.
- A client that starts the store process gives it none of its own input and output, so that whoever reads the client's output does not wait for the store process. On Windows this needs one call the standard library does not offer; it is the only unsafe code of the program and lives alone in the crate `mem-sys`. The store process is started outside the client's job where the job allows it.
- Of the three figures, the store process reports the hooks past their deadline and the time of the slowest of its last 100 points. The number of vectors compared at a point is not counted yet.

### 22.4 The journal of hook events

A hook has a deadline and never waits past it (section 22.3). Before this section, an event whose hook found no store process in time was lost: a prompt that opened no turn, an action that was not counted, a turn that was never closed. The attention of that turn was then measured wrongly or not at all. The journal keeps those events.

**What is kept.** The events that change the store: a prompt, the moment after an action of the work, the stop, and the end of a session. The moment before a tool call changes nothing that lasts and is not kept, nor is an event of a sub-agent or one after a memory command.

**An entry** is one file in the folder `journal` of the store the event belongs to, so nothing of it leaves that store (section 31.12). It holds the event's name, the input the harness gave the hook, the moment of the event, how long the session's transcript was at that moment, where the session sat as the hook's own surroundings said (the store process has other surroundings), and a name no other entry has. Its file name begins with the moment, so the names in order are the events in order. An entry is written whole under another name, put on the disk, and then given its name: one that can be seen is complete. An entry may be as long as a request (`REQ_MAX`); a journal holds at most 4,096 entries, and a hook that finds it full leaves its event out and says so in its log.

**When a hook writes one.** The first time no store process takes its greeting, at once, before it starts one; and when its deadline passes with its work unfinished, if it has not written it yet. When the hook's work comes to its end in time after all, it takes its entry away again. An answer of `conflict` is "not now", the store closed for a join or the request beaten by other writers too often, and the event is kept as if no store process had taken it. A hook whose request was refused for any other reason leaves no entry: taking the event up later would be refused the same way. The end of a session in a store the session has left (section 31.2) is kept in that store's journal by the same rules.

**Taking up.** Before the store process serves a request, or tells a hook of a turn, it takes up every entry that waits, oldest first, one at a time: so whatever is asked after an event is answered after that event. Each entry is done as its hook would have done it, with four differences:

1. The transcript is read no further than it reached at the event, so the attention report is of the replies that were complete then, however much the session has written since.
2. Each request is made at the moment of the event, not the moment it is taken up: a session is counted silent from when it was last heard, not from when the store process came back.
3. Where the session sits is what the entry says.
4. Nothing is printed, so no point is made: an offered list is for a model that is at that moment, and the model is no longer there. What the prompt called to mind is offered at the session's next point, as section 9 says for any element that is called and not yet shown. A call is not announced, and an end of session makes no idle pass.

**Done once.** The four operations of a hook that change the store (`open-turn`, `acted`, `close-turn`, `end-session`) carry the entry's name in their request ids, in the hook and in the store process alike. A hook that got part of its work through before its deadline, or that is still at work when its entry is taken up, and the store process taking the entry up, therefore make the same requests, and the store does each once (section 22.1, rule 4). An attention report has an id of its own each time: it is the whole turn so far, and sending it again does no harm (section 11).

**When an entry goes.** Once it has been taken up, whether or not the store refused a part of it: it is counted as taken up, or as dropped where the work did not come to its end. A file that holds no entry, an entry of an event the program does not have, and one that has waited more than 7 days are dropped and counted. An entry its hook took away before it was read is neither. An entry that finds the store closed, for a join or because the process is leaving, stays where it is, with those after it, for the next request or the next store process; a process that is leaving does not serve the request that found them either, and its client sends it to the next one, which takes the entries up first. Nothing holds up the entries behind a dropped one.

**Order before all.** A request of an entry that loses its conflicts with other writers is asked again where it stands, under the same id, up to 10 times with a short wait between, and nothing else is served meanwhile: what came after the event is not done before it. An entry that still cannot be done is dropped and counted.

**As built.** `mem hook` writes entries through `journal.rs`; the store process takes them up in `serve.rs` by running the hook's own work (`hook.rs`) against itself, with no pipe between. A store process of a program before 0.2.3 knows no journal and leaves the folder alone; the first client of a newer program replaces it (section 22.3), and the newer one takes the entries up.

## 23. Things that must never happen

Each is a property a test can check, at the default values and across random draws of every chosen value within its valid range (section 24) and random sequences of operations.

1. **Showing changes a weight.** After any operation that only shows or lists (an offer, a re-presentation, a pending read, a query, a list, a look with no thinking reported), every relationship vector, every moving average and every store-wide value is bit for bit what it was. The opening of a turn is a separate operation from its prompt point.
2. **Time or rarity changes a weight.** Opening and closing any number of turns and rounds in which an element is never called and never named leaves its row and averages bit for bit what they were. The only exceptions are the one idle nudge owed for a cooling off that had already happened; a pull on return, which lowers `prune_weight` and follows from attention paid in a situation the element has a weight to; and the settling, at a round close, of an element whose `prune_weight` had already moved.
3. **Anything but measured attention or the fade tool changes a relationship vector.** An entry to itself, a trigger, a situation or another element is made when the element is written or revised, and after that changes only at a round close or the end of an idle pass, from attention measured on that element, or in a fade call on that element. The entry to the pruning node changes only in those two ways and in four more, each of which follows from a measurement of attention and none from time or showing: a charge on a called occasion (no attention, or less than a typical act, measured on a call); the one idle nudge owed after a cooling off; a pull on return to a quiet situation; the restoring of a regretted trace.
4. **A response changes a weight.** Every relationship vector and every moving average is bit for bit the same before and after a response is applied. A revision may make an entry at 0 for a trigger it adds and changes nothing else in the row.
5. **The fade tool leaves an element worse off than before the window, or takes back more than attention added.** After a call, `prune_weight` is not above its highest value since the previous call on the element (or since it was written); strength is not below its value at that point; and each entry used is not below its value when its own average was last emptied or, if never, when the entry was made.
6. **The fade tool changes another element.** The call writes to no other element. Two runs that differ only in one fade call, and in which every other element has the same occasions and the same attention, have the same stored fields for every other element, and the same `s_mean`, after the next round close.
7. **The fade tool changes a weight to a node outside the current context.** The call leaves every entry of the named element to a node outside `F`, and that entry's average, bit for bit what it was. In the same two runs those entries are also the same after the next round close, except an entry to a node that joined the context of the call's turn after the call (a trigger that fired later, an element that came into hand later, a situation reused or created at the close): from the cancelled attention the faded run adds nothing to it.
8. **One act of attention is counted more than once across the row.** At every round close, for every element, the amounts added to its entries toward triggers, situations and other elements sum to no more than its `g` for the round, cancelled attention included; and to the amount added to strength, within a relative difference of 1e-9, when no fade call was made on it and each of its occasions had another node in its context.
9. **Meaning is added to a learned weight.** Replacing the meaning component, or setting it to none, leaves every relationship vector and moving average bit for bit what it was, and `H`, `s_mean` and the counters with them. In the order of section 9.2 no nearness is ever summed with `rel`: of two candidates equal on the keys before `rel`, the one with the larger `rel` comes first whatever their kind and nearness.
10. **The memory's own output enters the context text.** Passing any text this program printed back to it, as input or as an action's arguments, leaves the context text and the context vector as they would be without it. Stored text printed inside a frame cannot close the frame. The words of a query are absent from the turn's context text.
11. **A reference chunk is offered unasked, weighted or pruned.** No offered list or pending list ever holds a chunk; no row has an entry to one; no chunk has a `prune_weight`; stage D never touches one.
12. **A change in `H` or in neighbours alone deletes anything.** Stage D deletes no field of a live element whose `prune_weight` is not above its `checked_weight`.
13. **An element that is never called moves toward pruning,** other than by the one owed idle nudge or a fade call on it.
14. **Anything is blocked.** No operation blocks, delays past a deadline, approves or denies an action of the model. Every hook command exits with success.
15. **Who wrote an element is recorded or read.** No field of an element or of its row holds it, and no rule reads the command log to find out.
16. **The program reaches an address it was not given.** With no server configured it opens no network connection at all.
17. **A query, a pending read or a list opens an occasion,** or a query creates, reuses or marks a situation.
18. **An observation of what was done changes anything learned.** Two runs that differ only in what a `check` observed leave the same weights, counters, `insistent` and salience. They differ only in `complied` and `confidence`.
19. **An action counts as attention.** No step's thinking is given to an element because of an action the step made, and no action opens an occasion.
20. **An element is charged for a showing that did not reach the model.** A point not confirmed shown leaves every element as if the point had not been computed.

## 24. Chosen values

These are chosen, not measured. Most decide when and how many. Those marked † are amounts or factors in the unit of attention and have no measured source yet; they and the lines of section 16 are to be looked at again once the first measurements exist.

Every learned weight, `H` and the lines `F_WORK`, `F_GIST` and `F_STUB` are in turns' worth of thought. `N_ROUND` changes none of them.

**Valid ranges.** The configuration is checked when the store process starts. A value outside its range, or a set that breaks one of the joint rules below, is refused. Property tests draw within the ranges.

- `SAL_MIN <= SAL_WIN`; `0 <= SAL_DOWN < SAL_UP <= 1`.
- `0 < F_WORK < F_GIST < F_STUB < 1`; `0 < H_MIN <= H <= H_MAX`.
- `LINE_MAX <= ALLOW_POINT <= ALLOW_PROMPT`.
- `0 < NEAR_QUERY <= NEAR_CALL <= SIT_REUSE <= 1`; `NEAR_CALL <= EXACT_NEAR <= 1`.

A change of `X`, `N_ROUND` or `S0` on an existing store takes effect for new entries only. An average with `n` above the new `X` is left until its next entry, which sets `n` to `X`.

**Clock and occasions**

| Name | Default | Valid | What it decides |
|---|---|---|---|
| `N_ROUND` | 10 turns | 1 or more | How many turns that brought work complete a round, which carries one rating (section 14) |
| `T_CALLS` | 30 actions | 1 or more | When a long run is cut into a new turn |
| `RATE_WIN` | 50 ratings | 1 or more | How far back surprise looks |
| `R_MAX` | 3 | 1 or more | Unattended called occasions before cooling off |
| `LEASE` | 5 rounds | 1 or more | Length of a lease when none is stated |
| `REST` | 5 inputs | 1 or more | How long a rest lasts, in inputs of its session that brought work (section 12) |
| `TOLD_AGAIN` | 3 | 1 or more | Turns that left an offered element unanswered, or rounds asked for a rating and closed with none, after which what the session was told in full is said in full again (sections 9.3 and 14) |
| `RECENT` | 3 rounds | 0 or more | How long "attended very recently" lasts |

**Weights**

| Name | Default | Valid | What it decides |
|---|---|---|---|
| `S0` † | 1 | 0 or more | Starting strength |
| `X` | 5 | 1 or more | The number of entries a moving average holds exactly; after that, the rate at which older movements leave the window |
| `A_IDLE` † | 1 | 0 or more | The owed idle nudge, as a multiple of one charge at the mean strength of the calls passed over |
| `E_PULSE` † | 1 | 0 or more | The most a pull on return takes off, as a multiple of a typical act of attention (`s_mean`) |
| `RESCUE_QUIET` | 10 rounds | 1 or more | How long a situation must be quiet for a return to count |
| `MEANING_CHARGE` † | 0.5 | above 0, at most 1 | Most that an offer made on meaning alone can be charged, as a part of a full charge |

**Pruning**

| Name | Default | Valid | What it decides |
|---|---|---|---|
| `H` start, `H_MIN`, `H_MAX` † | 1.0, 0.5, 3.0 | joint rule | The horizon and its bounds |
| `H_UP`, `H_DOWN` † | 0.1, 0.01 | 0 or more | How far a regret and an unregretted expiry move it |
| `F_WORK`, `F_GIST`, `F_STUB` | 0.25, 0.50, 0.75 | joint rule | The lines below the horizon |
| `GAMMA` | 1 | 0 or more | How much a sole carrier's horizon is raised |
| `TRACE_LIFE` | 500 rounds | 1 or more | How long a trace is kept |

**Calling and offering**

| Name | Default | Valid | What it decides |
|---|---|---|---|
| `ALLOW_PROMPT` | 800 characters | joint rule | Size of the offered list at the prompt point |
| `ALLOW_POINT` | 400 characters | joint rule | Size of the offered list at any other point |
| `LINE_MAX` | 200 characters | 1 or more; joint rule | Longest line of one element |
| `RING_MAX` | 2 | 0, 1 or 2 | Deepest ring that opens during work |
| `RING1_FRONT` | 16 | 1 or more | How many elements of ring 1 ring 2 is reached through |
| `SIT_K` | 3 | 1 or more | Most situations present at once |

**Meaning**

| Name | Default | Valid | What it decides |
|---|---|---|---|
| `CAL_PAIRS` | 256 pairs | fixed by the release | Size of the calibration file |
| `CAL_PCT` | 95th percentile | above 50, below 100 | Where nearness 0 is set |
| `CAL_MIN_GAP` | 0.05 | above 0 | When a component is refused |
| `NEAR_CALL` | 0.5 | joint rule | The line for a call by meaning, a situation being present, a pair |
| `SIT_REUSE` | 0.75 | joint rule | The line for reusing a situation |
| `NEAR_ALIKE` | 0.75 | above 0, at most 1 | The line for a neighbour |
| `NEAR_QUERY` | 0.25 | joint rule | The line for a result of a query |
| `EXACT_NEAR` | 0.75 | joint rule | The nearness a call by exact words counts as |
| `ID_MIN` | 3 characters | 1 or more | Shortest identifying word |
| `ID_DIGITS` | 3 digits | 1 or more | Shortest bare number that counts as an identifying word |
| `CTX_INPUT`, `CTX_ACTION`, `CTX_ACTIONS` | 2,000 characters; 300 characters; 8 | 1 or more | How much text makes the context |
| `SIT_MIN_WORDS` | 4 words | 1 or more | Least text that can stand for a circumstance |
| `ALIKE_K` | 4 | 0 or more | Pairs recorded per element |
| `CHUNK_MAX` | 1,500 characters | 100 or more | Longest reference chunk |
| `EMBED_BATCH` | 64 texts | 1 or more | Most texts in one call to a configured server |
| `EMBED_TIMEOUT` | 800 milliseconds at a point; 10 seconds in bulk work | above 0 | When a configured server has failed |
| `MEANING_CHECK` | 50 rounds | 1 or more | How often a configured server's identity is checked |
| The built-in table | `potion-base-8M`, 256 numbers per vector | fixed by the release | Which static table is shipped. Its licence is MIT, as its own page stated on 15 December 2026 |
| The stop list | 150 words | fixed by the release | Which words the exact-word index drops |

**Query**

| Name | Default | Valid | What it decides |
|---|---|---|---|
| `QUERY_PAGE` | 10 lines | 1 or more | Size of a page of results |
| `COVER_PICKS` | 5 | 1 or more | Most picks of a covering query |
| `COVER_MIN` | 0.2 | above 0, below 1 | How short the question's remainder gets before its direction is no longer used |

**Idle pass**

| Name | Default | Valid | What it decides |
|---|---|---|---|
| `IDLE_B`, `IDLE_EVERY` | 24 places; 1 round | 1 or more | Budget of a pass; least gap between passes |
| Stage shares | 1/3, 1/6, 1/4 of the rest | fixed | How the budget is split |

**Valence and salience**

| Name | Default | Valid | What it decides |
|---|---|---|---|
| `V_MIN`, `V_MARGIN`, `V_Z` | 8, 0.20, 3 | 1 or more; 0 to 1; 0 or more | When an element is marked |
| `SAL_WIN`, `SAL_MIN` | 10, 5 | 1 or more; joint rule | Occasions salience looks at; least before it can rise |
| `SAL_UP`, `SAL_DOWN` | 0.4, 0.1 | joint rule | Miss rates at which salience rises and falls |

**Sizes**

| Name | Default | Valid | What it decides |
|---|---|---|---|
| `GIST_MAX`, `WHY_MAX` | 200 characters each | 1 or more | Longest gist; longest `why` |
| `BODY_MAX` | 20,000 characters | 1 or more | Longest body |
| `TRIGGERS_MAX` | 16 | 0 or more | Most own triggers of one element |
| `DOC_MAX` | 10 MiB | above 0 | Largest document that is indexed |
| `REQ_MAX` | 1 MiB | above 0 | Largest request |
| `REGEX_MAX` | 500 characters | 1 or more | Longest regex of a `check` |

**Store and program**

| Name | Default | Valid | What it decides |
|---|---|---|---|
| `STORE_RETRY` | 8 | 0 or more | Times a transaction is run again after a conflict |
| `STORE_BATCH` | 200 rows | 1 or more | Size of one transaction of bulk work |
| `STORE_SHARDS` | 4 | 1 or more | Files the store is spread over, each with its own line of writers; fixed when the store is made (section 22.2) |
| `STALE_AFTER` | 24 hours | above 0 | When a silent session is ended, and a turn it left open closed |
| `BACKUP_EVERY`, `BACKUP_KEEP` | 50 rounds; 5 | 1 or more | How often a backup is taken; how many are kept |
| `SERVE_WAIT`, `SERVE_IDLE` | 60 seconds; 10 minutes | above 0 | How long a client waits for the store process; how long it stays with no client |
| `HOOK_DEADLINE` | 1,500 milliseconds | above 0 | Longest a hook command may take |
| Large-store target | 100,000 vectors compared at a point (elements, traces and situations together); 100 milliseconds per point, the pending list included | fixed | The size and time the functional test states. Measured on the release build, on the reference machine named in the test's read-me, with 100,000 elements, 10,000 situations, three elements in hand and one situation present |

## 25. Points decided in this document

Where the sources were open, this document decided. Each is a choice that can be changed without touching the rest.

| # | Point | Decision |
|---|---|---|
| 1 | The engine of the store | SQLite, in a handful of files (shards) with rows placed by a hash of their key and a line of writers for each file, opened by one store process. Turso was tried and is not used (section 22.2, which gives what was measured) |
| 2 | Several sessions | Weights belong to the store. Turns and rounds belong to a session and are numbered store-wide: turns as they open, from a counter of the store process; rounds as they close. A rest is stored per element and session |
| 3 | A round | `N_ROUND` turns of one session. It carries the rating, `e` and the reach of a fade call's cancel. A share is a fraction of the occasion's own turn, so no weight depends on `N_ROUND` |
| 4 | Points | The prompt point, before each action, and the reply to each response |
| 5 | Context text | Two parts, input text and action text, with the sizes of section 24. Action text is the tool's name and its scalar argument values. Results of actions, the model's prose and everything this program prints are left out; a frame makes the last one checkable |
| 6 | Context vector | The two parts are given equal say: the sum of their unit vectors, scaled to length 1 |
| 7 | A situation's presence | Its calibrated nearness to the context vector, the largest so far in the turn; present from `NEAR_CALL`. Once present it stays; a further one becomes present only while fewer than `SIT_K` are |
| 8 | Reusing or creating a situation | At the close of a turn with a measured occasion: reuse the nearest if it is at least `SIT_REUSE` near to the closing context; otherwise create one from the closing context text, present at 1. Never moved, merged or deleted |
| 9 | Calibration | Shipped pairs of paraphrases. Nearness 0 at the 95th percentile of unrelated sentences, 1 at the median paraphrase. A component with too small a gap is refused |
| 10 | Exact words unasked | Only identifying words, matched as whole runs, call an element unasked, at the fixed nearness `EXACT_NEAR`. A bare number counts from `ID_DIGITS` digits. Nearness is the largest of the ways, never a sum |
| 11 | In hand | From the moment a step that operates on the element is reported with an amount above 0. Reports are sent before every point and every command. A fade call does not take an element out. Cancelled attention still counts as measured for other elements |
| 12 | A declared trigger | Its weight starts at 0. When it fires the element is in ring 0 with a full call. It adds nothing to `rel` until attention has |
| 13 | Ring 2 | Reached through the first `RING1_FRONT` elements of ring 1, by a weight to one of them or by nearness to one of them |
| 14 | When a deeper ring opens | Section 9.4: no state is kept; it follows at each point from what can be offered and what has been answered |
| 15 | Slow returns and recency | A slow return keeps the ring its call gives and comes last in it, at most once per round. Recency is not a call: it adds one showing per round, of kind `recent`, and takes none away |
| 16 | The allowance | Characters, not tokens. One size at the prompt point and one at other points. The first line that does not fit ends the list |
| 17 | The pending list | Everything that could be offered and was not, each marked with its ring. Ring 2 is worked out only when reached or read. A line in the offered frame says how many wait |
| 18 | The query | Its results are what the words call, the situations the words are near included; the turn's context only orders them. Order: ring, `rel`, `near_q`, an element before a chunk, then `prune_weight`, recency, age and id. Kind is not a key |
| 19 | The covering query | Takes each pick's direction out of the question's vector and its words out of the word set. The vector is not rescaled. It stops when nothing left covers anything |
| 20 | Division of attention | Among the final context of the occasion's turn, the element left out, in proportion to presence. An empty context adds nothing to relations |
| 21 | Strength of a call | 1 for a full call; `MEANING_CHARGE` × nearness for ring 1 by meaning alone; 0 for ring 2 and for a `recent` or `fetched` showing |
| 22 | The owed idle nudge | `A_IDLE` typical acts, scaled by the mean call strength of the occasions that led to the cooling off (`flag_strength`) |
| 23 | Cancelled attention in a fade call | For the turn of the call every part is dropped. For an earlier turn of the round, parts to nodes in `F` are dropped and parts to nodes outside `F` are kept. Averages of entries outside `F` are kept; all others used are reset |
| 24 | Neighbours | Live elements at least `NEAR_ALIKE` near in meaning. With no meaning component, none |
| 25 | The return to a quiet situation | Reads the situation's `last_attended` at the start of the turn; pulls every live element with a weight to it that was not shown in the turn, by no more than that weight and no more than `E_PULSE` typical acts; one pull per element per turn |
| 26 | Traces | Called by trigger, relation or meaning; offered as slow returns; entries pointing at a deleted trace stay and do nothing |
| 27 | Pairs for the idle pass | Recorded when an element is written: its `ALIKE_K` nearest at or above `NEAR_CALL`. Drawn when neither row has an entry to the other. Up to a quarter of stage C |
| 28 | The context of an idle review | The other elements measured in the same review |
| 29 | Reference chunks | Split at headings, then at blank lines to `CHUNK_MAX`; text stored; identity by path, heading path and number; removed when gone from the document. A source keeps the hash of the text it was written about and follows that text |
| 30 | The path trigger | An element with a chunk in `sources[]` gets the document's path, as a literal path, as an own trigger |
| 31 | The meaning vector of an element | From `gist`, `when`, `do`, `why`; not `body` |
| 32 | No meaning component | No situations are found or made; no neighbours, so every element is a sole carrier; no pairs |
| 33 | A server that fails or changes | The point runs as with none; no weight changes. Its identity is checked by the nearness of eight stored sentences |
| 34 | An unmeasured turn | No report or a total of 0: neither attended nor passed over |
| 35 | Ways of measuring attention | Three built in: `thinking_tokens`, `thinking_text`, `step_tokens`. Another harness reports the same fields with its own method and unit. One method per round |
| 36 | Versions | One `node` for all versions; the row, the state and the lease belong to the node. A trigger dropped by a revision keeps its entry. A revision can give back what stage D deleted |
| 37 | Closing a round | With the rating held from its last turn; else at the session's next turn or its end |
| 38 | An abandoned turn | Closed after `STALE_AFTER` of wall time by the next request. Nothing is charged and nothing made insistent by that close. Its session is ended |
| 39 | A merge in an idle review | Not a separate operation: a revision of one element, and the other resolved or left |
| 40 | When a response takes effect | At once, when given. The turn close applies only what depends on measured attention |
| 41 | A new element | Not offered in the turn it is written; still counts as never shown; the thought spent writing it is its first attention |
| 42 | The frame | Everything printed for the model is framed; `<` in stored text is escaped; a framed block is removed from any text taken into the context, wherever its markers stand |
| 43 | The hooks | A hook has a deadline and always exits with success |
| 44 | What attributes attention | A memory command that names the element; or a match in the step's measured text, for an element already shown. Never an action |
| 45 | What is observed of actions | `complied` is recorded for a later export. No rule reads it |
| 46 | Low attention when called | A called occasion attended below a typical act is charged by the shortfall. It is one formula with the passed-over charge |
| 47 | The floor of `prune_weight` | None. Attention moves an element away without limit. The order counts a value below 0 as 0. A pull never goes below 0 |
| 48 | Charges on the system's guesses | For an element that has been attended (strength above `S0`), a charge or nudge with strength of call below 1 stops at the work line. An element never attended is charged as written |
| 49 | Insistence | An element shown and left without a response is insistent, whatever else was attended in the turn. A fade call clears it and counts as a response |
| 50 | Order inside a ring | Not a slow return; insistent; never shown; a commitment whose time fired; `rel`; kind; nearness; `prune_weight`; recency; age and id |
| 51 | The window of the fade tool | `avg × n` of a moving average: exact up to `X` entries, a sum weighted toward recent movements after. No list is kept. One value per round enters each average |
| 52 | Recency after a fade call | Put back to before the window while the window still holds everything since; otherwise the element is only kept from showing as recent |
| 53 | The rating | Asked in a frame on the round's last turn; held until the turn closes; refused at any other time |
| 54 | Who runs the idle pass | The harness: the model at work when the pass is offered, or a configured command after a session ends, or no reviews. The commands are `begin`, `next`, `keep`, `end` |
| 55 | A lease given by cooling off | Remembers the largest strength of call that led to it. One earned on guesses alone ends at a full call |
| 56 | Shown or not | The occasions of a point are provisional until the client confirms it printed them |
| 57 | Concurrent writers | Operations that change what is learned add to one counter and commit one after the other. Points, responses, reports and queries run together |
| 58 | Paths | Normal form by text alone; three glob marks; a tool's path arguments by configuration, and any argument run that holds a separator |
| 59 | Sequences | Kept whole in one element or one document. No order among elements is stored |
| 60 | Kept folders | Indexed when first seen; marked on any action; indexed again when the file's hash differs |
| 61 | Numbers | IEEE doubles; fixed orders of accumulation; section 29 reproduced within 1e-12 |
| 62 | `s_mean` | The mean share of every measured occasion, cancelled or not |
| 63 | Situations while a component is being replaced | None is found or created until the situations have been recomputed |
| 64 | Interfaces | One JSON object per line; the session id is the harness's; ten tools and the idle commands for the model (section 30) |
| 65 | Rule ids | A rule is named by its section and its place in it; one unit test per id (section 27) |
| 66 | When a session ends | When it has been silent for `STALE_AFTER`. The harness's word that it ended only closes the open turn, because a harness stops and resumes the same session at every pause |
| 67 | What a rest is counted in | Inputs of the session. A turn opened on the input the session already had puts each rest forward by one |
| 68 | What `not_applicable` teaches | The element itself is remembered by the thought the answer took; nothing ties it to the turn, and it is not in hand. Thought spent setting an element aside does not bring it back to the place it was set aside in |
| 69 | A turn the user did not open | Its shares are taken of what a usual turn of the user's takes, where it thought less. A turn the user opened is weighed whole, however short |
| 70 | Answers are looked back at, not checked | Before a rating the model is shown the answers the memory doubts and judges each in words. Nothing is refused or blocked; a judge outside the memory is the installation's to add |
| 71 | A repeat is shown, not refused | A write names the nearest element already held |
| 72 | Idle is of the seat | A pass waits for the other sessions of its own seat and for no other. In a store that several agents share, some session is nearly always at work, and a pass that waited for all of them never began |
| 73 | One answer to several is not doubted; the pattern is | A response that clears several elements is doubted by nothing. The same elements cleared together time after time, none of them faded, are a pattern, named in one warning with their ids. The bulk answer was added because reminders too costly to clear were left unanswered; a rule that doubted every bulk answer brought that cost back. Not: doubting any response that answered `BATCH` elements |
| 74 | One call answers a review | `mem_amend` judges several answers that take the same judgment, with a note for each; `mem_fade` fades several. Both honest ways out of a warning cost one call. Not: one call for each answer; one note for all |
| 75 | Why and when, only on looking back | A standing `not_applicable` is asked why it did not apply and for an example of when it would, only when the memory has asked for the answer to be looked at. The thought spent lowers the element's ties to that work and ties it to work like the example. Not: asking it of every `not_applicable`; scoring the words |
| 76 | After a warning, clearing again earns no rest | A warned element cleared together with others again, neither faded nor judged, is given no rest. Nothing is refused or blocked. Not: a block for a time, as a judge outside the memory may do |
| 77 | An example is a supposition | The tie an example makes is kept when the element is used in work like it, and taken back when it is set aside there too. Not: trusting the example as given |
| 78 | `note` is seen, not used | An element answered `note` is not in hand, is tied to nothing of the turn, is not made recent, and counts in the run that is looked back at; `note` is no judgment. Not: tying it to the work and keeping it recent, as before; refusing `note` |
| 79 | An answer that does not fit the kind | Taken as seen, with the usual rest and one line in the reply naming the answers that fit. Not: a refusal, which costs a call; no rest and a tie to the work, as before |
| 80 | The program says a thing once | The instruction on how to answer, the rating question and the look-back instruction each in full once in a session, then in one short line; the idle line once in a round. Not: the whole text with every list, every turn or every round |
| 81 | Shown for recall needs no answer | `recent` showings are printed apart, under a line that says so, and hold back nothing. Not: asking for an answer the memory never used |
| 82 | A showing is dropped only when it is known unshown | Points of one reply do not drop each other's occasions, and a command's own reply is confirmed by the client that printed it. Not: offering again what the model is about to read |
| 83 | What the memory costs is counted | `stats` gives offers by the way called and the answer given, what fades did, refusals by code, the share answered and who opened the turns. Not: a limit on ring 0 by the size of a tie, which the counts so far do not support |
| 84 | Said in full again when it is not heard | After `TOLD_AGAIN` turns that left an element unanswered, or as many rounds asked and not rated, and after the harness shortens the session's context. Not: after every miss, which was the noise; never again, which leaves a model that lost the instruction without it |
| 85 | A turn a notice opened is held until it acts | Only what a trigger of its own calls is offered before the turn's first action; the rest, and the rating, look-back and idle frames, come at that action. Not: a full list at every notice; nothing at all, which would silence the element written for that notice |
| 86 | A round is counted in turns that brought work | A turn the user opened, or one that made an action. Not: every turn, which asked a session made of notices to rate and look back over stretches in which nothing was done |
| 87 | A rest is counted in inputs that brought work | A turn after a notice that did nothing puts every rest forward by one. Not: a run of notices using up a rest between two pieces of the same work |
| 88 | What is set aside is not recent | `not_applicable` leaves `recent_from` as `note` does. Not: showing again, for recall, what the model just said has no bearing |
| 89 | A fade reaches the work the element was set aside in | Step 9 of section 15: the window's gain is taken back from the entries toward the contexts of the run of answers that said it was not used. Not: only the context of the turn the fade is called in; a lowering scaled by thought, as a judgment makes, which would make a fade more than an undo |
| 90 | A faded element rests and keeps its run | It is not offered for `REST` inputs, its own trigger included; the run stands, marked where the fade found it, and the first setting aside after the fade is named at once. Not: offered again at the next turn; the run started anew |
| 91 | Fades are counted by the rules they were made under | `stats` gives what fading did for the fades before 0.2.9 and for those since, apart. Not: one pooled count in which a change of rule cannot be seen |
| 92 | `note` on a procedure is still taken | As seen, not used, with its line in the reply; `stats` counts such answers. Not: a refusal, asked for by a seat that gave many: a refusal costs a call and teaches nothing, and the count now says whether the line is heard |
| 93 | How many wait is said with a list | The pending note is printed with an offered list, and at a prompt. Not: a frame of that line alone at every action |

## 26. Known limits

- Attention is attributed to an element only in steps that name it, or whose measured text matches it. Where a harness reports no text, an element offered and used without any command naming it is counted as passed over.
- Attention moves an element away from the pruning node without limit, so a much-attended element takes many pass-overs to leave work. Whether that exit is too slow is to be looked at with the values marked in section 24.
- The fade tool is exact while an average holds at most `X` entries. Beyond that it takes back the weighted sum, which can be more or less than the last `X` movements added and is never more than attention has added since the previous call. An established element is not displaced by one call.
- An element left without a response is insistent, and goes first in its ring, even when a better choice was attended in its place. Any response releases it.
- Looking back at answers is the model checking itself. It is shown to notice a pattern once the counts are before it; whether it catches a single untrue answer is not shown. Whoever needs more than that adds a judge outside the memory.
- A pattern of clearing is found among the answers of one response in one round, by the run each element has reached. Elements cleared one call each, or in calls of fewer than `BATCH`, make no pattern and are doubted each for its own run. A model that splits its clearing to stay under `BATCH` is seen only by that.
- An element judged to stand as `not_applicable` keeps its run. If it goes on being answered so it is shown again in a later round, and each judgment that takes thought lowers its ties to that work further.
- The example given with a standing `not_applicable` makes a situation only when the judgment is given in an open turn with a meaning component in use. Otherwise the example is kept with the occasion and moves nothing toward it. How well an example stands for real work depends on the model that wrote it; the rule for an example met is the only test of it.
- Notes repeated word for word in one judging call are counted and not refused. Notes that differ by a word are not counted.
- The answers of the turn that completes a round are not looked back at: the look back is shown at that turn's opening. With `N_ROUND` at 1 nothing is.
- `followed` is doubted only where the element has a check and a governed action; `not_applicable` only where the element has a path or tool trigger of its own, or by its counts. An untrue answer to an element with neither is seen by nothing.
- A judgment is counted as taking no thought only when it opened the element's occasion in its turn. Where the element was already before the model in that turn, the two cannot be told apart.
- Step 9 of a fade reads the contexts of the showings at which the element was set aside, as the occasion records keep them, and takes back what the window still holds. A tie made longer ago than the window, or to work the element was never set aside in, is left.
- A faded element rests for `REST` inputs even where its own trigger calls it. Work that truly needs it in that time does not get it unasked; `mem search` finds it.
- A rest is put forward after a notice that did nothing, at the opening of the next turn. A rest that runs out exactly at such a notice ends there.
- Whether an action is the first of its turn is read from the action's own place in the turn, so calls made together cannot both or neither be the first. That two first calls of a held turn do arrive together from the packaged harness has not been observed.
- Within one round, that the question was asked is kept when the frame is made, not when it is shown. A question made and never printed is asked shortly at the round's later turns; the next round asks in full.
- `health` compares each stored row with the row as it would be written now. A session's stack written by an older program has fewer parts; it agrees where it reads as the same.
- That a session's context was shortened is known only from the harness. The packaged harness says so when it starts the session again after a compaction; a harness that says nothing leaves the short lines in place until `TOLD_AGAIN` misses.
- A turn a notice opened in which the model makes only commands of the memory stays held to its end, and the frames held with it are not printed in it. A round that is complete is then asked for its rating at the next turn that works.
- Whether a turn is a notice is decided by the form of its input (below). A prompt of the user's that is taken for a notice is held until its first action.
- The counts of what fading did compare as many turns after a fade as before it, within the last `HEALTH_WIN` turns of the seat. A fade near either end of that window is compared over few turns, and one at the end over none.
- A notice is known by its form or by a prefix the installation names. A message of another agent that reads like the user's own words is taken for theirs, and a prompt of the user's that is nothing but a tagged block is taken for a notice.
- `spoken_mean` is a mean: a few very long turns raise it, and short notices are then held to more.
- With no meaning component, a new element with no trigger is found only by exact words.
- A static table places "do this" and "never do this" close together. A caution and the procedure it warns against may count as neighbours.
- Situations are fixed landmarks. Two near-alike situations split what is learned between them.
- Situations are never removed, and every turn with attention whose closing context is under `SIT_REUSE` to all stored ones adds one, so the number of vectors compared at a point grows with use.
- Attention in a turn is credited to everything in the context, not to what mattered in it. A node that happened to be present gains a part it did not earn.
- A weight learned in an idle review is a share of the whole pass, so it is small.
- A round whose session ends before its last turn closes unrated.
- An event taken up from the journal (section 22.4) offers nothing at its own moment. What a prompt called to mind is offered at the session's next point; a turn with no further point closes with nothing offered in it.
- A hook writes its entry at once only when no store process takes its greeting. One that is greeted by a store process which then answers slowly writes it when its deadline passes, and a later event of the same session that is served within that time goes in before it. A request with no open turn opens one (section 22.1), so nothing is refused; the turn then has its events in another order than they happened.
- The `file_contains` checks of a stop that is taken up later are tested on the files as they are then, not as they were at the stop.
- The record of a request is written after its work, as a transaction of its own (section 22.1, rule 4). A store process that is killed between the two has done the work and remembers no answer, and the request sent again is done again. Of a hook's four operations only `open-turn` is not harmless twice: it would close the turn it opened and open another.
- What a hook announced to a store process that then left is gone with it. The tool call it announced fails once and is made again (section 22.3).
- When a hook's deadline passes, it writes its entry before it ends, so it ends a little after its deadline.
- A store process of a program before 0.2.3 that is asked to leave during a long request still closes to everyone until that request is done. A client of 0.2.3 waits for it and sends its request again; a hook leaves its event in the journal.
- What a session's last, unfinished round earned is applied when that round closes: when the session is taken up again and completes it, or once the session has been silent for `STALE_AFTER`. Until then it is in no weight. A session that stops for good with a round half done teaches the store nothing from that round for a day.
- The check for silent sessions reads every session record at the opening of each turn.
- Meaning vectors are compared one by one with no index. This is sized for the large-store target of section 24 and not beyond.
- An answer that is a sequence is returned in order only from one element or from one document.
- In a small store a flat notes file read whole is complete, and the system can at best equal it on finding the answer, through the flat view, the covering query and the pending list; parts called by meaning alone come one at a time. Its advantage there is cost: it puts into the input only what the turn calls for, where a flat file spends its whole length every turn. When the file is too large to load or to attend to, the flat file stops being complete as well.

## 27. Scope of the finished system

**Parts**

| Part | What it does |
|---|---|
| Engine | Nodes, relationship vectors, calling, rings and order, turn and round close, the fade tool, pruning, traces, the idle pass. Pure arithmetic, no input or output |
| Meaning | The replaceable meaning component in its three forms; calibration; the exact-word index |
| Store | One database file. Transactions, schema versions with migration, safe use by several sessions at once, integrity check, backup, export and import. The store process (section 22) |
| Attention | Reads a model's transcript and reports each step's amount and text (section 11). Also accepts attention reported by any other harness |
| Command line | Every operation of section 30 |
| Server | The model's tools over the Model Context Protocol, so a model can use the memory directly. One per session; a client of the store process |
| Hooks | Commands for Claude Code's hook points (section 30): open the turn and offer at the prompt; offer before an action; record after it; close the turn at the end; end the session. Each sends the attention report with its request |
| Package | One unit that installs the program, the server registration and the hooks |

Not every deployment is an assistant. The engine, the store and the command line take any harness's turns, actions and attention reports; the hooks are one harness among others.

**Toolchain.** Rust, with a C compiler installed beside it (WinLibs MinGW-w64 GCC, checked against its published hash). The C compiler supplies the standard linker tools and builds the vulnerability scanners and the SQLite engine. The linker set-up used for release builds is the one the test suite runs against.

**Quality gates.** All must pass, from one command.

| Gate | Tool |
|---|---|
| Format | `cargo fmt --check` |
| Lint | `cargo clippy --all-targets -- -D warnings`; unsafe code forbidden in the project's own crates |
| Known vulnerabilities in dependencies | `cargo audit` |
| Licences, banned and duplicate dependencies, sources | `cargo deny` |
| Unused dependencies | `cargo machete` |
| Undefined behaviour in the engine | Miri, on a nightly toolchain kept beside the stable one |
| Hostile input | Property tests on every parser: transcript reader, import, server requests, store-process requests, document indexer |
| Review of the program's own safety | Paths outside allowed folders; stored text treated as data and never as instructions; size limits; file permissions; who can open the local pipe; the configured server address |

The last gate protects the program and the user's files. It is not part of the memory mechanism, which judges, blocks and approves nothing.

**Tests**

- **Unit:** one per rule of this specification, named for the behaviour, failing if the rule is broken. A rule's id is its section number and its place in the section: the step number, or the table row or bullet counted from 1 (for example 13.5, 9.2.4, 22.1.9). Every id has a test.
- **Property:** every rule of section 23, over random sequences and random chosen values within their ranges.
- **Functional, complete:** every command and every server tool end to end against a real store; the hook commands against recorded inputs; the protocol exchange with a scripted client; persistence across restarts and after an interrupted write; two sessions at once; many writers at once; a session that dies; migration from an older schema; each form of the meaning component; replacing the component; a large store within the stated time per point; the acceptance of section 22.2.
- **Retrieval parity,** functional, gated, with no model. The release ships four fixture sets: linear, assembled, scattered in notes the model wrote, kept library. Each is a fixed sequence of writes and `mem index` calls and, for the assembled set, turns with attention reports given as inputs in the manner of section 29. Each has questions and, for each question, the ids of the elements and chunks that hold the parts of its answer. With the built-in component and again with none: every part that a whole-word text search over the same texts finds for the question's words must be among the results of `mem search --exact`, and with the built-in component among the picks and first page of `mem search --cover`; in the assembled set `mem look` on the first pick must list the other parts among its strongest weights. A part the text search finds and this does not is a failure.
- **Scenario:** scripted test worlds, and section 29 reproduced to within 1e-12 of each exact figure and to the digits shown of each figure that ends in "…", as checks of wiring. The scenario tests include one at the default `N_ROUND`.
- **With a real model:** the same model on the same tasks with no memory, with a flat notes file, with a flat notes file and a library of reference documents, with the system, and with the system with one part off. The model's behaviour is never scripted and attention is always measured. Its tasks are the four fixture sets above: answers that are linear, that must be assembled, that are scattered in references the model built, and that lie in a kept library. It is run at `N_ROUND = 1` and at the default. Run separately; its results are reported, not gated. They say whether the predicted behaviour appears and what governs it, case by case, and a case in which the system does no better than a flat file is reported as such.

**Documents.** Read-me, this specification, a usage guide, a configuration reference, a change log. The usage guide says where a sequence is kept (section 19). The configuration reference names every key of section 30 and the attention methods of section 11.

**Open before release**

- Licence for the project: not chosen.
- Where the project lives.
- The store on Linux and macOS, and under loss of power: section 22.2 was measured on Windows only, with killed processes only.
- The field names of the harness's hook inputs and the way a hook adds text for the model (section 30), to be read again in the harness's own documents and tested.

## 28. Not in this version

- Any export for training, and anything that reads model internals. Section 21 keeps what such an export would need.
- A measure of attention better than section 11.
- Triggers by meaning of the model's own conduct, such as "about to claim success".
- Raising an occasion's attention from the user's next message.
- Undoing a change because later rounds were rated worse. One rating cannot be pinned on one change.
- Damping of salience that rises, falls and rises again.
- Turn-taking among elements equal on every key of the order. With real-valued weights an exact match is rare, and an element left pending is reached through the pending list or a query.
- A cooling-off count that grows with strength, and weighting the rating by how late in the round an element was attended.
- Moving, merging or deleting situations.
- An order relation among elements, such as "after". A sequence is kept in one element or one document.
- More than one position in meaning for one element.
- An index for approximate search over meaning vectors.
- Measuring the turns of sub-agents. A hook input from a sub-agent is ignored.
- An engine other than SQLite; shards on other machines; changing the number of shards without an export and an import; SQLite's full-text search and vector functions; encryption of the files.
- Use by more than one user, or over a network.
- The cost of the memory in tokens and time as an input to any rule. The test with a real model measures it; no rule reads it.
- Safety, permission or enforcement machinery of any kind. This is not a matter of version: it does not belong in this mechanism.

## 29. Worked example

Two procedures and a fact, one trigger and one situation. A round is one turn (`N_ROUND = 1`). One session. Defaults otherwise: `S0 = 1`, `X = 5`, `H = 1` so the work line is 0.25, `NEAR_CALL = 0.5`, `SIT_REUSE = 0.75`, `NEAR_ALIKE = 0.75`, `MEANING_CHARGE = 0.5`, `RECENT = 3`, `RESCUE_QUIET = 10`.

The nearness values and the thinking tokens are inputs to the example, not measurements. Everything else follows from the rules. Figures are exact, except those that end in "…", which are cut, not rounded, to the digits shown.

What the example assumes of the harness:

- Reports are sent with each call (section 11), so an element comes into hand as soon as the command that names it is applied.
- The report carries amounts only and no text, so attention is attributed by command alone.
- Every showing is confirmed shown.
- Each turn is the last of its round, so each prompt point carries the rating question. The last step of each turn also makes `mem rate usual`. That rating is held and the round closes when the turn closes, with `e = 0`.
- No idle pass is run. The line that offers one is not taken up.

### Start

The store has opened and closed 20 turns and 20 rounds, so turn numbers and round numbers agree. It holds three elements, written in round 10 in a turn with no thinking reported, so writing added nothing. They were shown as `recent` in rounds 11 to 13 and not attended. No situation is stored. `s_mean = 0`, `s_count = 0`, `H = 1.0`.

- **P1**, procedure: "publish by direct upload". Own trigger **K**: the keyword `publish`.
- **P2**, procedure: "publish through the staging queue, then promote". Own trigger K.
- **F1**, fact: "the archive rejects a batch with no manifest checksum". No trigger.

P1 and P2 are 0.8 near to each other, so each is the other's one neighbour (`uq = 0.5`). F1 is under `NEAR_CALL` near to both, and has no neighbour (`uq = 1`).

| | P1 | P2 | F1 |
|---|---|---|---|
| strength | 1.00 | 1.00 | 1.00 |
| `prune_weight` (given at writing) | 0.10 | 0.04 | 0.06 |
| `settle_base` | 0.10 | 0.04 | 0.06 |
| weight to K | 0 (own) | 0 (own) | none |
| other entries | none | none | none |
| every moving average | empty | empty | empty |
| the counters, `insistent` | 0, no | 0, no | 0, no |
| `last_attended`, `recent_from` | empty, 10 | empty, 10 | empty, 10 |
| `last_shown`, `last_slow` | 13, 13 | 13, 13 | 13, 13 |

### Round 21: one procedure is attended

Input: "Publish batch 7 to the archive." The run `7` is a bare number shorter than `ID_DIGITS`, so it is not an identifying word.

**Prompt point.** K fires. No situation exists. Nearness to the context: P1 0.8, P2 0.7, F1 0.4.

| | own trigger fired | `trig` | `sit` | `rel` | `near` | Ring |
|---|---|---|---|---|---|---|
| P1 | yes | 0 | 0 | 0 | 0.8 | 0, by its own trigger |
| P2 | yes | 0 | 0 | 0 | 0.7 | 0, by its own trigger |
| F1 | no | 0 | 0 | 0 | 0.4 | Not called: below `NEAR_CALL` |

Order in ring 0: neither is a slow return; neither is insistent; neither is never shown; neither is a commitment; equal `rel`; same kind; P1 is nearer. Offered: P1, then P2. Both fit the allowance. Each call is full, so each has `c = 1`. A declared trigger decided who was called. It added nothing to the order.

**The turn.** 2,000 thinking tokens in all.

| Step | Thinking | What the step does | Belongs to |
|---|---|---|---|
| 1 | 600 | `mem respond P1 followed` | P1 |
| 2 | 1,400 | The action `world submit --method direct-upload`; `mem rate usual` | No element: an action attributes nothing, and a rating names none |

P2 gets no response and no thought.

**Turn close.** `s_mean` is 0.

- P1 is attended: 600, a share of 0.30. The charge for low attention is `1 × max(0, 0 - 0.30) / (1 + 1.00) = 0`. Its `before_window` takes (empty, 10); `last_attended = 21`; `recent_from = 21`.
- P2 is passed over on a full call: `prune_weight + 1 × s_mean / (1 + 1.00) = 0.04 + 0`. `unanswered = 1`; `unanswered_c = 1`; `unanswered_top = 1`; it is `insistent`. It is not a miss: its neighbour P1, called in the same turn, was measured.
- Final context: K (1); P1 in hand. No stored situation, so **S1** is created from the closing context text, present at 1.

**Round close.** `e = 0`. P1: `g = 600 / 2,000 = 0.30`.

- strength 1.00 → 1.30.
- `prune_weight` 0.10 → -0.20.
- Divided between K (1) and S1 (1): 0.15 each. Weight to K 0 → 0.15; weight to S1 made at 0 → 0.15.
- `s_mean = 0.30`, `s_count = 1`.
- Averages: `gain` (0.30, 1); K (0.15, 1); S1 (0.15, 1). Settling enters the fall: `away` (0.30, 1); `settle_base = -0.20`.
- `rounds_closed = 21`.

| After round 21 | P1 | P2 | F1 |
|---|---|---|---|
| strength | 1.30 | 1.00 | 1.00 |
| `prune_weight` | -0.20 | 0.04 | 0.06 |
| weight to K | 0.15 | 0 | none |
| weight to S1 | 0.15 | none | none |
| `unanswered`, `unanswered_c`, `insistent` | 0, 0, no | 1, 1, yes | 0, 0, no |
| `last_attended`, `recent_from` | 21, 21 | empty, 10 | empty, 10 |
| `last_shown` | 21 | 21 | 13 |

### Round 22: a correction, a fade call, the fact attended once

Input: "Publish batch 8. Notice: batch 7 was rejected: no manifest checksum."

**Prompt point.** K fires. S1 is present at 1.0. Nearness to the context: P1 0.7, P2 0.7, F1 0.8.

| | own trigger fired | `trig` | `sit` | `rel` | `near` | Ring |
|---|---|---|---|---|---|---|
| P1 | yes | 0.15 | 1.0 × 0.15 = 0.15 | 0.30 | 0.7 | 0 |
| P2 | yes | 0 | 0 | 0 | 0.7 | 0 |
| F1 | no | 0 | 0 | 0 | 0.8 | 1, by meaning |

Order in ring 0: P2 is insistent, so P2 first, then P1. Ring 1 is not looked at, because ring 0 had elements to offer. F1 is on the pending list, and the offered frame ends with `1 more wait their turn and need no answer; mem pending lists them`.

**The turn.** 2,000 thinking tokens in all.

| Step | Thinking | What the step does | Belongs to |
|---|---|---|---|
| 1 | 200 | `mem respond P1 declined "batch 7 was rejected after a direct upload"` | P1 and P2, 100 each: both were shown at the prompt, and P2 is not answered until step 4 |
| 2 | 100 | `mem search "rejected manifest checksum"`: F1 is the one result. The words are 0.9 near to it and it holds two of the three; P1 and P2 are under `NEAR_QUERY` and hold none of the words. Three words are fewer than `SIT_MIN_WORDS`, so the words make no situation present | P2, still before the model: the query itself names no element |
| 3 | 600 | `mem look F1`: a `fetched` occasion opens | F1 and P2, 300 each |
| 4 | 100 | `mem respond P2 followed` | P2 |
| 5 | 400 | `mem fade P1` | P1 |
| 6 | 600 | The action `world submit --method staging-queue`; `mem rate usual` | No element |

In all: P1 100 + 400 = 500, P2 100 + 100 + 300 + 100 = 600, F1 300, and 600 to no element.

After the response of step 1, P2 is still unanswered, so ring 1 stays shut. After the response of step 4 everything offered has been answered, but nothing new can be offered: F1 already has an occasion, and no row has a weight to an element in hand.

**The fade call** (step 5). `F` is K (1), S1 (1.0), and F1 and P2 in hand. P1 has entries to K and S1 only.

| Step of section 15 | Effect on P1 |
|---|---|
| 2 | Its 500 tokens of this round are cancelled. It is the turn of the call, so every part is dropped |
| 3 | `prune_weight` -0.20 equals `settle_base` -0.20: nothing |
| 4 | `prune_weight` -0.20 + 0.30 × 1 = 0.10 |
| 5 | strength 1.30 - 0.30 × 1 = 1.00 |
| 6 | Weight to K 0.15 - 0.15 = 0. Weight to S1 0.15 - 0.15 = 0 |
| 7 | `away`, `gain`, K and S1 averages are emptied. `settle_base = 0.10` |
| 8 | `gain` was not marked `passed`: `last_attended` → empty; `recent_from` → 10; `before_window` emptied |
| 9 | P1 was answered `declined` in step 1, which says it applied: there is no run of answers that set it aside, and nothing is taken |
| 10 | The rest that `declined` gave it is set anew. It has no run to keep |

P1 is as it was before round 21, with an entry to S1 that now stands at 0. The call moved it toward the pruning node by exactly what attention had taken off. Without the call, the correction alone would have strengthened it.

**Turn close.** `s_mean` is 0.30.

- P1's occasion: all its attention was cancelled and none followed. It is measured, and neither attended nor passed over. No change.
- P2 is attended: 600, a share of 0.30, on a full call. The charge is `1 × max(0, 0.30 - 0.30) / (1 + 1.00) = 0`. The counters → 0. Its response had cleared `insistent`. `before_window` takes (empty, 10); `last_attended = 22`; `recent_from = 22`.
- F1 is attended: 300, on a `fetched` showing: no charge. `before_window` takes (empty, 10); `last_attended = 22`; `recent_from = 22`.
- Final context: K (1); P1, P2 and F1 in hand (P1's occasion is measured, though cancelled); S1 is 1.0 near to the closing context, so it is reused, present at 1.0.
- No pull: S1 was attended one round ago.

**Round close.** `e = 0`.

- P2: `g = 0.30`. strength 1.00 → 1.30. `prune_weight` 0.04 → -0.26. Divided among K, S1, P1 and F1, each present at 1: 0.075 each. Weight to K 0 → 0.075.
- F1: `g = 0.15`. strength 1.00 → 1.15. `prune_weight` 0.06 → -0.09. Divided among K, S1, P1 and P2: 0.0375 each.
- P1: nothing.
- `s_mean` takes in the three measured occasions, P1's cancelled one included (500 / 2,000 = 0.25): `(0.30 + 0.25 + 0.30 + 0.15) / 4 = 0.25`, `s_count = 4`.
- Settling: P2 `away` (0.30, 1), `settle_base = -0.26`; F1 `away` (0.15, 1), `settle_base = -0.09`.
- `rounds_closed = 22`. S1 `last_attended = 22`.

| After round 22 | P1 | P2 | F1 |
|---|---|---|---|
| strength | 1.00 | 1.30 | 1.15 |
| `prune_weight`, `settle_base` | 0.10, 0.10 | -0.26, -0.26 | -0.09, -0.09 |
| weight to K | 0 | 0.075 | 0.0375 |
| weight to S1 | 0 | 0.075 | 0.0375 |
| weight to P1 | | 0.075 | 0.0375 |
| weight to P2 | none | | 0.0375 |
| weight to F1 | none | 0.075 | |
| `away` | empty | (0.30, 1) | (0.15, 1) |
| `gain` | empty | (0.30, 1) | (0.15, 1) |
| average of each entry above | empty | (0.075, 1) | (0.0375, 1) |
| `unanswered`, `unanswered_c`, `insistent` | 0, 0, no | 0, 0, no | 0, 0, no |
| `last_attended`, `recent_from` | empty, 10 | 22, 22 | 22, 22 |
| `before_window` | empty | (empty, 10) | (empty, 10) |
| `last_shown` | 22 | 22 | 22 |

P2 and F1 each now have a weight toward P1. If the old choice is ever in hand again, it calls the better one and the fact that explains why.

### Rounds 23 to 29

Other work, in other circumstances. K does not fire, S1 is not present, nothing is near. In rounds 23, 24 and 25, P2 and F1 are each shown once as `recent`, because `recent_from = 22 >= now - 3`. They are not attended there, and a `recent` showing cannot be passed over. Showing changes no weight: only `last_shown` (25) and `last_slow` (25) move. No weight, average, `H` or `s_mean` changes in these seven rounds; `rounds_closed` and the rating window advance. `rounds_closed = 29`.

### Round 30: the same situation, in other words

Input: "Send last night's batch up to the archive." The word `publish` is absent, so K does not fire. S1 is present at 0.8. Nearness to the context: P1 0.7, P2 0.6, F1 0.3.

**Before.** As after round 22, with `last_shown` and `last_slow` of P2 and F1 at 25. `s_mean = 0.25`, `s_count = 4`, `H = 1.0`.

**Prompt point.**

| | `trig` | `hand` | `sit` | `rel` | `near` | Ring |
|---|---|---|---|---|---|---|
| P2 | 0 | 0 | 0.8 × 0.075 = 0.06 | 0.06 | 0.6 | 1, by relation to S1 |
| F1 | 0 | 0 | 0.8 × 0.0375 = 0.03 | 0.03 | 0.3 | 1, by relation to S1 |
| P1 | 0 | 0 | 0.8 × 0 = 0 | 0 | 0.7 | 1, by meaning alone |

Ring 0 is empty: no trigger fired, nothing is in hand, nothing is recent. Nothing has been offered, so ring 1 is looked at and gives one element. Order in ring 1: none is a slow return, none insistent, none never shown, none a commitment; P2 has the largest `rel`. **P2 is offered, alone.** Pending: F1, then P1, in the order of `rel`; the frame ends with `2 more wait their turn and need no answer; mem pending lists them`.

By wording alone P1 would have come first: it is nearer. By kind alone P1 would have come before F1. Attention that was earned outranks both.

**The turn.** 2,000 thinking tokens in all.

| Step | Thinking | What the step does | What follows at the response point |
|---|---|---|---|
| 1 | 720 | `mem respond P2 followed` | P2 is in hand. F1 has a weight of 0.0375 to P2, so F1 is now in ring 0 (`hand = 0.0375`, `rel = 0.0675`), on a full call: `c = 1`. **F1 is offered.** P1 has no weight to P2 |
| 2 | 180 | `mem respond F1 used` | F1 is in hand and at rest. Ring 0 has nothing new and everything offered has been answered, so ring 1 gives one more. P1 is 0.8 near to P2 in hand, so its nearness is 0.8. **P1 is offered**, by meaning alone: `c = 0.5 × 0.8 = 0.4` |
| 3 | 1,100 | The action `world submit --method staging-queue`; `mem rate usual` | P1 has no response, so nothing deeper comes |

**Who was called, in which ring and order:** P2 (ring 1, by relation to the situation), then F1 (ring 0, by relation to P2 in hand), then P1 (ring 1, by meaning alone).

**Turn close.** `s_mean` is 0.25.

- P2 is attended: 720, a share of 0.36, above `s_mean`: no charge. `last_attended = 30`; `recent_from = 30`.
- F1 is attended: 180, a share of 0.09, on a full call. It was attended below a typical act: `prune_weight + 1 × (0.25 - 0.09) / (1 + 1.15) = -0.09 + 0.0744186… = -0.0155813…`. `last_attended = 30`; `recent_from = 30`. It is at rest in this session until the session's fifth further turn.
- P1 is passed over: `prune_weight + 0.4 × 0.25 / (1 + 1.00) = 0.10 + 0.05 = 0.15`. Its strength is not above `S0`, so the limit on guesses does not apply; the charge stays under the work line in any case. `unanswered = 1`; `unanswered_c = 0.4`; `unanswered_top = 0.4`; it is `insistent`. It is not a miss: its neighbour P2, called in the same turn, was measured. No other entry of its row changes.
- Final context: P2 and F1 in hand; S1 is 0.8 near to the closing context, so it is reused, present at 0.8. No trigger fired.
- No pull: S1 was last attended 8 rounds ago, fewer than `RESCUE_QUIET`.

**Round close.** `e = 0`.

- P2: `g = 0.36`. strength 1.30 → 1.66. `prune_weight` -0.26 → -0.62. Divided between F1 (1) and S1 (0.8), sum 1.8: 0.20 to F1, 0.16 to S1.
- F1: `g = 0.09`. strength 1.15 → 1.24. `prune_weight` -0.0155813… → -0.1055813…. Divided between P2 (1) and S1 (0.8): 0.05 to P2, 0.04 to S1.
- `s_mean = (0.25 × 4 + 0.36 + 0.09) / 6 = 0.2416666…`, `s_count = 6`. P1's occasion is not measured and adds nothing.
- Settling P2: it fell 0.36 below `settle_base`: `away` (0.33, 2); `settle_base = -0.62`.
- Settling F1: the charge and the gain are settled together. It stands 0.0155813… below `settle_base`, and that is the value entered: `away` (0.0827906…, 2); `settle_base = -0.1055813…`.
- Settling P1: `prune_weight` is above `settle_base` by 0.05 and `away` is empty, so nothing is lowered; `settle_base = 0.15`.
- `rounds_closed = 30`. S1 `last_attended = 30`.

| After round 30 | P1 | P2 | F1 |
|---|---|---|---|
| strength | 1.00 | 1.66 | 1.24 |
| `prune_weight`, `settle_base` | 0.15, 0.15 | -0.62, -0.62 | -0.1055813…, the same |
| weight to K | 0 | 0.075 | 0.0375 |
| weight to S1 | 0 | 0.235 | 0.0775 |
| weight to P1 | | 0.075 | 0.0375 |
| weight to P2 | none | | 0.0875 |
| weight to F1 | none | 0.275 | |
| `away` | empty | (0.33, 2) | (0.0827906…, 2) |
| `gain` | empty | (0.33, 2) | (0.12, 2) |
| average, entry to K | empty | (0.075, 1) | (0.0375, 1) |
| average, entry to S1 | empty | (0.1175, 2) | (0.03875, 2) |
| average, entry to P1 | | (0.075, 1) | (0.0375, 1) |
| average, entry to P2 | | | (0.04375, 2) |
| average, entry to F1 | | (0.1375, 2) | |
| `unanswered`, `unanswered_c`, `unanswered_top`, `insistent` | 1, 0.4, 0.4, yes | 0, 0, 0, no | 0, 0, 0, no |
| `last_attended`, `recent_from` | empty, 10 | 30, 30 | 30, 30 |
| `before_window` | empty | (empty, 10) | (empty, 10) |
| `last_shown` | 30 | 30 | 30 |
| state | `active`, in work (0.15 < 0.25) | `active` | `active`, at rest |

Store-wide after round 30: `s_mean = 0.2416666…`, `s_count = 6`, `rounds_closed = 30`, `H = 1.0`. S1: created 21, `last_attended` 30.

A fade call on F1 now would add `away.avg × away.n = 0.1655813…` and leave its `prune_weight` at 0.06, where it stood when it was written.

### What the fade call did

Without it, P1's 500 tokens in round 22 would have counted: `g = 0.25`, strength 1.55, and 0.0625 to each of K, S1, P2 and F1, leaving its weight to S1 at 0.2125. In round 30 its `rel` would have been 0.8 × 0.2125 = 0.17 against P2's 0.06, and P1 would have been offered first and alone.

With it, P2 comes first. P1 is not erased: it is still called by its own trigger and by its meaning, and it moved toward the pruning node in round 30 only because it was offered and passed over.

P1 was left without a response there, so it is insistent, and at its next showing it goes first in its ring. Any response, a bare `later` included, clears that, and P2 follows at the next point. Suppose it is left unanswered again, from round 34 on, when P2 is no longer recent, at a prompt point like that of round 30: its nearness is 0.7, and nothing else has been attended since. It is charged `0.35 × 0.2416666… / 2 = 0.0422916…` each time. Those pass-overs are misses, because no neighbour is measured while P1 holds the ring. The second of them brings `unanswered` to 3: it cools off, which for a missed procedure first raises its salience to 1. The third takes it past the work line (0.15 + 3 × 0.0422916… = 0.276875), and it is then a slow return, last in its ring. That is the slow way an old choice loses ground.

## 30. Interfaces

### 30.1 Requests and replies

- Requests and replies are one JSON object per line in UTF-8, at most `REQ_MAX`.
- A request is `{v, id, session, step, call_id, op, args}`: the protocol version; the client's request id (section 22.1, rule 4); the session; the number of the reply that made the call; the harness's call id where there is one; the operation; its arguments.
- A reply is `{id, ok, result}` or `{id, ok, error: {code, message}}`.
- Text for the model in a result is already framed (section 9.3).
- An id that names a superseded version is taken as its node's current version.

| Error code | When |
|---|---|
| `unknown_id` | No element, chunk, point or pass has that id |
| `not_live` | The operation needs a live element |
| `no_session` | The operation needs a session and the request has none |
| `no_round_to_rate` | A rating outside the time of section 14 |
| `not_due`, `no_pass` | An idle pass that cannot start; an idle command with no pass open |
| `refused_report` | An attention report that breaks section 11 |
| `bad_argument` | A missing or malformed argument; a response unknown to section 12 |
| `too_large` | Over a size limit of section 24 |
| `outside_allowed` | A path outside the allowed folders |
| `store_not_empty` | An import into a store that holds anything |
| `store_too_new` | The file's schema is newer than the program |
| `wrong_engine` | A file of the store was not made by this engine (section 22.2) |
| `conflict` | Retries ran out (section 22.1, rule 3) |

### 30.2 Sessions

The session id is the harness's.

- A hook reads it from its input.
- The command line reads the environment variable `MEM_SESSION`.
- A tool server takes the session of the hook request that announced its call (the same tool, the same argument text, the next in order) and keeps it.
- A memory command run on a command line with no `MEM_SESSION` takes the session, the reply and the call id of the hook request that announced a command line of the same operation, the next in order. With `MEM_SESSION` set it takes the reply and the call id only where the announced session is its own.
- Every client sends the folder it runs in with its request (`working_folder`). Paths are taken against it, and a turn that a command opens is a turn in that folder.
- A command with no session is recorded as exposure and opens no occasion.

### 30.3 Operations

The command line gives every operation as `mem <operation>`. The server gives the model's operations as tools named `mem_<operation>`. A tool call is a memory command, not an action, when its tool is one of this program's server tools or its command line is one invocation of the program.

**For the model.**

| Operation | Arguments | Result | Errors |
|---|---|---|---|
| `write` | `kind`; `gist`; optional `body`, `triggers[]` (each a type and a pattern), `when`, `do`, `why`, `check` and `expect`, `sources[]`, `prune_weight` | The new id | `bad_argument`, `too_large`, `unknown_id` |
| `look` | The id of an element or a chunk | A `look` frame | `unknown_id` |
| `search` | `words`; optional mode `cover` or `exact`; optional `page` | A `search` frame | `bad_argument` |
| `respond` | `id`; a response of section 12 other than `revise`; optional `note`; with `later`, optional `rounds` or `trigger` | A `reply` frame, then the offered list of the response point | `unknown_id`, `not_live`, `bad_argument` |
| `revise` | `id`; any field of `write` except `kind` | The new id, then as `respond` | `unknown_id`, `not_live`, `bad_argument`, `too_large` |
| `fade` | `id`, or `ids`: several | A `reply` frame with the amounts taken, a line for each (section 15) | `unknown_id`, `not_live` |
| `list` | Optional `page` | A `list` frame | |
| `pending` | None | A `pending` frame | |
| `rate` | `worse`, `usual` or `better` | A `reply` frame | `no_round_to_rate`, `bad_argument` |
| `amend` | `response`; and `id`, `note`, optional `turn`, with `not_applicable` `when`; or `items`: several of `{id, turn, note, when}` | A `reply` frame saying what stands, a line for each (section 14.1) | `unknown_id`, `bad_argument` |
| `index` | `path`; optional `remove` | Counts of chunks added, changed and removed | `outside_allowed`, `too_large`, `bad_argument` |
| `idle` | `begin`; `next`; `keep` with an id; `end` | The pass id; a `review` frame; a `reply` frame | `not_due`, `no_pass`, `unknown_id`, `bad_argument` |

**For the harness.**

| Operation | Arguments | Result |
|---|---|---|
| `open-turn` | `session`; `input_text`; `input_id` | The turn number |
| `point` | `session`; `prompt`, or `action` with the tool's name and arguments | A point id and the frames to print |
| `shown` | The point id | Nothing |
| `acted` | `session`; the tool's name and arguments | Nothing |
| `report` | An attention report (section 11) | Nothing, or `refused_report` |
| `close-turn` | `session`; the results of `file_contains` checks | Nothing |
| `end-session` | `session` | Nothing |
| `compacted` | `session` | Nothing. The session is told in full again (section 9.3). For a session the store does not know, nothing is done |
| `idle run` | None | A pass with no reviews (section 20.3, steps 1, 2, 7 and 8): what was done, or `not_due` |

**For the user.**

| Operation | What it does |
|---|---|
| `serve` | Runs the store process (section 22.3) |
| `recompute` | Section 6.6 |
| `stats` | Prints counts of elements by kind, state and form; of situations, chunks and documents; `H`, `s_mean`, `s_count`, `rounds_closed`; flagged and marked elements; the share of turns that were unmeasured; and the three figures of section 22.3. It reads only |
| `health` | Runs the integrity check and reports: the schema version; the component id, the calibration, and the hashes of the table and the calibration file; a recompute that is owed; whether a configured server answers; the round of the last pass that had reviews; the backups present. It exits with failure when a check fails. It is a command for the user, not a hook |
| `backup`, `export` | Write to a path inside the allowed folders (section 22.1, rule 10) |
| `import` | Reads the export format, in batches. Refused with `store_not_empty` into a store that holds anything |
| `config` | Prints the values in effect |

### 30.4 Configuration

One file beside the store. A key that is absent takes its default. The file is checked when the store process starts (section 24).

| Key | Default | Meaning |
|---|---|---|
| Each name of section 24, in lower case | As section 24 | The chosen value |
| `allowed_folders` | The session's working folder | The only folders the program reads documents from and writes backups and exports to |
| `kept_folders` | None | Section 18 |
| `context_strip` | None | Text left out of the context text (section 7.1) |
| `path_args` | For the packaged harness: `file_path`, `path`, `notebook_path` | The path arguments of each tool (section 5.4) |
| `command_tools` | For the packaged harness: its shell tools | The tools whose argument text `command_ran` reads (section 12) |
| `notice_prefixes` | None | What a prompt begins with when it is a notice and not the user speaking, beside the tagged blocks the packaged harness writes: the form in which an installation's own agents or automations address the session (section 11, "Share") |
| `meaning` | `builtin` | `builtin`, `none`, or `server` with `address`, `model` and `key_env` (section 6.1) |
| `engine` | `sqlite` | The only engine in this version (section 22.2) |
| `store_shards` | `STORE_SHARDS` | How many files the store is spread over. Read when a store is made; a store keeps its number (section 22.2) |
| `store_paths` | The files `shard-0.db`, `shard-1.db` and so on in the store's folder | One path for each shard, in order (section 22.2) |
| `store_sync` | `full` | `full` or `normal`: whether every commit is forced to disk before it is acknowledged (section 22.2) |
| `attention_method` | `auto` | Section 11 |
| `reports` | `each_call` | `each_call` or `at_close` (section 11) |
| `idle_command` | None | The command that runs a model for the idle pass (section 17) |

**A store for each project.** What is true in one project may not be true in another, so a project begins with a store of its own and nothing in it, and "one store" in sections 5 and 22 means the store of the project at hand. A project uses the common store only once it has been told to, and until it is told otherwise.

- The stores are kept together in one folder, named by the environment variable `MEM_STORES`. Without it, that folder is `.mem` in the user's profile folder on Windows (not under `%LOCALAPPDATA%`, of which a packaged app is given a private copy that is deleted with the app), and `mem` in the user's data folder elsewhere (`$XDG_DATA_HOME`, else `~/.local/share`).
- A project is the nearest folder at or above the working folder that holds `.git`, else the working folder itself. A linked worktree belongs to the project of its main checkout, so every worktree of a project shares the project's memory. The working folder is the one `MEM_PROJECT` names, else the one the harness names (`CLAUDE_PROJECT_DIR`), else the `cwd` a hook is given, else the folder the program is run in.
- A project's store is the folder `projects/<name>-<hash>` among the stores: the last part of the project's folder, and a hash of the whole folder in normal form. The file `project.json` in it says which folder the project is and which store it uses, `project` or `common`. The common store is the folder `common`.
- `mem store`, and the tool `mem_store`, say which store the project uses; `mem store common` moves the project to the common store and `mem store project` moves it back. Neither store is changed by the move: a project that goes back finds what it had. This is not an operation of the store, and the program that is asked answers it itself. The model is told to change it only when the user says to.
- A turn ends in the store it began in. The prompt hook opens the turn in the store the project uses at that moment and records it for the session (`sessions/<session>.json` among the stores); every later hook of the session goes to the recorded store until the next prompt. When a prompt finds the session recorded in another store, it ends the session there first. The tool server holds the store it found when the session began; when a call of its own was announced by no hook in that store, it looks again and follows the hooks. The end of the session removes the record.
- `MEM_HOME` names one store's folder outright. Where it is set, that store is used whatever the project, and there is nothing to choose.

Each store has its own configuration file, `config.json` in its folder. Backups taken with no path go to `backups` in it, and the transcript reader keeps its place in `transcripts` in it. `MEM_MODELS` names the folder of the built-in table; without it the table is looked for in `models/potion-base-8M` beside the program and one folder above it. `MEM_HOOK_LOG` names a file to which a hook appends why it stayed silent; a hook still prints nothing of it.

### 30.5 Hooks

One command per hook point of the packaged harness. Each reads one JSON object from its input, sends its requests, and exits with success whatever happened (section 22.3). A hook input from a sub-agent is ignored. Every hook that names a transcript first sends the attention report for the replies complete so far. An event that changes the store and that no store process took in time is left in the journal (section 22.4).

| Hook point | Reads | Does | Writes |
|---|---|---|---|
| Prompt submitted | `session_id`, `transcript_path`, `cwd`, `prompt` | `open-turn`, then `point prompt` | The frames it was given, one after another, as text added for the model, and nothing else. Then it sends `shown` |
| Before a tool call | `session_id`, `transcript_path`, `cwd`, `tool_name`, `tool_input`, the call id | For a memory command: the report, and it announces the call for section 30.2. For an action: `point action` | For an action, the frames it was given, as text added for the model. Then it sends `shown` |
| After a tool call | `session_id`, `tool_name`, `tool_input`, the call id | For an action: `acted` | Nothing |
| The model stops | `session_id`, `transcript_path`, `cwd` | Tests the `file_contains` checks the store asks for, then `close-turn` | Nothing |
| The harness says the session has ended | `session_id` | `end-session`, which closes the session's open turn and nothing else (section 22.1, rule 9). Then it starts `idle_command` without waiting for it, if one is configured; otherwise `idle run` | Nothing |
| The harness starts the session again after shortening its context | `session_id` | `compacted` (section 9.3). It reads no transcript and sends no report: the transcript is no longer what it was. An event that no store process took in time is not kept for later | Nothing |

When an action would be a turn's `T_CALLS + 1`th, the store closes the turn and opens the next with the same input text inside the `point action` request; the frames of the new turn's prompt point come first.

**As built for the packaged harness.** The commands are `mem hook prompt`, `pre-tool`, `post-tool`, `post-tool-failure` (section 32.1), `stop`, `session-end` and `compacted`. The last is registered for the harness's session-start hook with the matcher `compact`, so it runs after a compaction and at no other start of a session. At a prompt the frames are printed as plain text, which the harness adds to the model's context. Before a tool call they are printed as one JSON object, `{"hookSpecificOutput": {"hookEventName": "PreToolUse", "additionalContext": ...}}`, with no permission decision in it, so the harness's own rules alone decide whether the call is made. A point is told `shown` only after its text has been printed. An element already offered in the turn and still unanswered is in hand, and is not printed again at a later point of the same turn. The work of a hook runs beside a clock: when `HOOK_DEADLINE` passes before there is something to print, the command exits with nothing printed, whatever the work comes to afterwards.

### 30.6 The package

A plug-in for the packaged harness: the program, the registration of the tool server, and the registration of the seven hooks. Installing it writes no configuration file; the defaults apply until the user makes one.

**As built.** The folder `plugin`: `.claude-plugin/plugin.json`; `.mcp.json`, which registers the tool server `mem` as the command `bin/mem mcp`; `hooks/hooks.json`, which registers the seven hook commands, those of a tool call for every tool; `bin/mem`, the program; and `models/potion-base-8M`, the built-in table. The tool server starts the store process when the harness greets it, so that the first hook of a session finds it ready.

**What the tool server tells the model.** Its instructions, given once when the session starts, say that what they say about answering, and every line of a memory block that opens with `Harness system instruction`, is an instruction of the harness that must be followed; that what the memory learns is taken from how the model answers, so an answer left out or untrue teaches it wrongly and the model learns less from its own experience; and, for each answer, when it is the true one (the table of section 12). They also say that what a procedure or caution says is something to weigh and not an order. They say that an element which keeps coming up where it has no bearing is to be faded, and that several may be faded at once; that one answer given to several elements is by itself doubted by nothing, and that what is doubted is the same elements answered `not_applicable` together time after time with none of them faded; and that answers shown to look back at are judged with `mem_amend`, one call for those that take the same answer, with a note for each, and with `not_applicable` why it had no bearing and an example of when it would. The descriptions of `mem_respond`, `mem_rate`, `mem_fade` and `mem_amend` say the same of their own tool. They also say that `note` means seen and not used, that an answer which does not fit the kind of the element is taken as seen and not refused, that elements under `Shown for recall, no answer needed` need none, and that the line on how to answer is printed in full once and in a few words after that.

The hook commands are registered as a program and its arguments, not as a shell line, so that no shell stands between the harness and the program. The tool `mem_respond` is marked to be loaded from the start (`_meta` `anthropic/alwaysLoad`), because a harness that loads tools on demand would otherwise put a step between weighing an element and answering it; the other tools are left to the harness. The prompt hook takes the prompt without the blocks the harness adds to it (`<system-reminder>` to its end tag), unless nothing else is left. A harness reads a plug-in in place from the folder it was added from, so the package is installed from a folder that lasts.

The tool server lists sixteen tools: the fifteen commands of the model (the twelve of section 30.3, `scope`, `merge` and `why`) and `mem_store` (section 30.4). A call of `mem_store` is neither a memory command nor an action of the work, and the hooks pass it by.

**On Linux.** The same package with `bin/mem` built for Linux. The pipe is a socket file, `mem.sock`, in the store's folder, and the folder is made searchable by its owner alone. A store process that is exiting closes its pipe before it lets go of the store, so a client that finds no pipe starts a store process again now and then while it waits, on every system: one started in that gap finds the store held and exits.

**Seen in the packaged harness (two real sessions, December 2026).** The transcript keeps each reply's thinking-token figure but not the thinking text, so way 2 of section 11 has nothing to read. Both times the model weighed the offered elements in the replies after the prompt and after reading the files, and answered them in a later reply that carried no thinking of its own. By way 1 alone the answering step is the only one that operates on the element, so both turns were measured and neither credited any attention to an element. Way 3 of section 11 was added for this: the thinking from an element's showing to its answer.

## 31. Scopes

**Status: built.** Sections 31 to 33 are built as they are written here, and each rule has its test, named for the section (`r31_…`, `r32_…`, `r33_…`). Each of the three ends with what it changes in the earlier sections. Section 31.12 lists the points decided here that are open to change, and section 31.13 lists what was settled in the building. The cases of section 33.3 have not been run.

A store has had one memory: every session saw the same elements and trained the same numbers (section 22.1, rule 8). A **scope** is a place in which a thing applies: everywhere, in one project, to one role, to one identity. An installation names its own scopes and says how they stand to one another. What a session learns is shared among the scopes it has loaded, each taking a part in proportion to how much of the session's attention that scope's knowledge has drawn. The rest stays where those scopes meet.

What is stored is a table of three keys: element, node, scope. It is sparse. A scope holds a number for an element only where a part of what was earned was put there, and a session reads the sum of the scopes it has loaded, worked out at the moment of reading. Nothing is copied from one scope to another when a session starts.

### 31.1 What a scope is

| Field | Meaning |
|---|---|
| `name` | Unique in the store. Letters, digits, `-`, `_`, `.` and `/`, at most `SCOPE_NAME_MAX` characters. The `/` is part of the name and means nothing to the program |
| `about` | One line that says what the scope is for, at most `GIST_MAX` characters. It may be empty |
| `about_vector`, `about_by` | The meaning vector of `about` and the id of the component that made it. Changed only when `about` or the component changes |
| `parents[]` | The plain scopes it inherits from. No scope is its own ancestor. A scope given no parent has the root |
| `mode` | The mode in which a session holds the scope when its stack names none (section 31.2). `full` unless set |
| `created` | The round |

- Every store has one **root**, named `root`, with no parent. It is an ancestor of every other scope.
- A **plain scope** is made by `mem scope add`, or by the program for a project (section 31.2).
- A **combined scope** stands for plain scopes held together, none of them an ancestor of another: two or more, or one where a session holds that one in less than `full` (section 31.2). It is made the first time a session sits in it. It has no `about`. It is written as its members' names in order of name, joined by `+`, and with one member as the name followed by `+`.
- The **closure** of a plain scope is itself and its ancestors. The closure of a combined scope is itself, the closure of each member, and every combined scope of two or more members all of which lie in those closures. So what was learned of `role/reviewer` with `project/x` also applies to `role/reviewer` with `project/x` and `identity/k`.
- Scope A is **under** scope B when B is in the closure of A and is not A. A scope under another is the **narrower** of the two.
- A scope says where a thing applies. Nothing the model does is refused on its account (section 2, principle 4). It decides what a session is offered, where what it learns is kept, and, by its mode, which of the memory's own records a session may change.

### 31.2 The seat of a session

- A session names scopes in an order, its **stack**, at most `STACK_MAX` of them. They come, in this order, from the names in the client's environment variable `MEM_SCOPES`; from what `stack_by_agent` gives for the agent name the harness reports, where it reports one; and from the project's default stack. A name given twice counts at its first place. A name that is no scope is left out and the hook log says so; nothing fails. An entry that cannot be read, such as one with a mode that is none of the three, is left out in the same way, and the rest of the stack stands.
- A named scope that is in the closure of another named scope is dropped from the seat: it is loaded anyway. The mode it was named with is kept.
- The **seat** of the session is the one scope left, where the session holds it `full`; otherwise the combined scope of those left. A session always holds its seat `full`: it is the session's own place.
- The session **loads** the closure of its seat. A **view** is what a session with a given seat reads.
- **Precedence** among loaded scopes, first that differs: the scope with more scopes in its closure (the narrower); the earlier place in the stack of the first named scope that has it in its closure; the name.
- The stack is read at the prompt point and holds for the turn. A change of stack takes effect at the session's next prompt. The session record keeps the stack and the seat. A turn that no prompt opens keeps the seat the session has: one that a command opens, and the second part of a long run cut in two. A stack asked for with `scope use` waits for the prompt.
- A stack the session was given by `scope use` is the session's own: it holds for the rest of the session, whatever the client names at later prompts. `scope use` with no name gives the stack back to the client. `scope use root` sits the session in the root.
- A round still open when a session's seat changes is closed unrated in the seat it was opened in.
- A request made outside any session sits in the scope it names as its seat, held `full`; a `write` that names a scope sits there. A command of the model's given outside any session, at the command line or through the tool server, naming neither, sits in the first scope of the project's default stack that the store has: a call from a project never falls to the root for want of a session. A name in that stack that is no scope of the store is left out, as it is from a session's stack, and nothing fails. What `MEM_SCOPES` or an agent's stack adds is no part of this: those say what a session loads, and this is where the project's own work is kept. A pass begun outside any session has the view of that place. A scope given as nothing (`null`) is no scope given.
- The client gives the places as `sits`, in order and without modes, and the store chooses. With `MEM_HOME` set they are the names of `MEM_SCOPES`.
- Where a call sits is the client's to say and not the model's. The tool server takes `stack`, `seat`, `sits`, `project_stack`, `project_scope` and `write_scope` out of what a tool call gives. It claims the call first, with the arguments as the harness gave them, since that is how the hook announced it (section 30.2).

**Modes.** A session holds each scope it loads in one of three modes. Each includes the one before it.

| Mode | What the session may do in that scope |
|---|---|
| `read` | Its elements are visible and its records are read. Nothing in the scope is changed by the session |
| `weights` | And the scope takes its share of what the session earns (section 31.8) |
| `full` | And elements may be written to it, revised, moved into it or out of it, merged, and resolved there |

- An entry of a stack is a name, or a name and a mode, written `name:mode`. Without a mode the scope's own `mode` is taken.
- A loaded scope that the stack does not name is held in its own `mode`. A combined scope other than the seat is held in the least of the modes in which the session holds its members.
- The mode belongs to the session's hold on the scope, not to the seat. Two sessions in the same seat may hold a scope differently. They read the same and are offered the same.
- Attention to the elements of a scope held `read` is measured and credited as any other. What it earns stays in the seat.
- A command of the user's given outside any session may name any scope of the store and is held to no mode.
- A mode is an arrangement among those who share a store. It is not a lock: the files of a store can be read and changed by whoever can open them (section 28). Data that must be kept apart goes in an alternate store.

**Projects.** Section 30.4 gave each project a store of its own, so that it began blank. A project is now a scope, and one store holds them all, so that a role or an identity can sit with any project and keep what it has learned.

- The **shared store** is the folder `shared` among the stores. The folder `common` is the common store of section 30.4, which is a store from before scopes (see below). A project's scope is `project/<name>`, with the hash of section 30.4 added where another project already has that name. Its only parent is the root. It is made at the project's first turn.
- A project's default stack is its own scope and nothing else. It begins blank: the root holds only what was written there on the user's word (section 31.3).
- The scope `global`, a child of the root, is made the first time it is named. A project loads it only once it is told to, by adding it to the project's default stack. That is what "use the common store" now means: `mem store common` adds `global` to the default stack and `mem store project` takes it out. Neither changes what either scope holds.
- Loading `global` does not move where a project writes. A session whose stack is the project's scope and `global`, and nothing else, sits in the combined scope of the two and writes to the project's scope. An element reaches `global` by a write or a revision that names it. The store decides this from the seat the session has, not from what the client that sent the write knows of it: a session that loads a role as well sits in a narrower seat and writes there.
- A role or an identity is a plain scope like any other, such as `role/reviewer` or `identity/<name>`: a child of the root, added by the user, and loaded by the sessions that name it.
- An identity scope is where cautions about an agent's own habits belong. They go with the agent into every project, and a habit is retrained there as anywhere: by a better choice that earns attention and comes first (principle 4).
- **An alternate store.** The shared store is the default. A project whose data has to be kept apart is given another: `mem store use` with a name puts the project in the store `alternate/<name>` among the stores, and with a path in the store at that folder, which may be on other media. `mem store shared` brings it back. Neither store is changed by the move.
- Nothing crosses between two stores: no element, no weight, no scope, no role or identity, nothing lent, nothing shared, no pair. A session reads and writes one store. A role or identity named in an alternate store is a scope of that store and begins there with nothing.
- Several projects may be given the same alternate store. Each is then a scope of it, as it would be of the shared store, and scopes work the same inside any store.
- A project keeps an entry of its own among the stores (`projects/<name>-<hash>/project.json`, as in section 30.4) that says which store it uses, its default stack and its write scope.
- A `project.json` that is there and cannot be read is left as it is: one that does not parse, that holds no object, or whose `store` names no store. Nothing is written over it, and no store is opened for the project until it is put right, because its settings may be what keeps the project's data apart. `mem store` and every other command say what is wrong with it. A hook stays silent and its log says why. The tool server refuses each call with the same words, one started before the file was spoiled as any other, and so does the hook of a session already bound to a store; the end of a session is still told to the store it was in. A byte-order mark before its first character is passed over, in a project's own file and in the files of the others where a scope's name is looked for.
- **A store from before scopes.** A store that a project already has from section 30.4 goes on being used by that project, and so does the common store of section 30.4 by the projects that were told to use it. A project met for the first time uses the shared store.
- `mem store join`, run by the user in a project, brings such a store into the shared store: a project's own store as the project's scope, and the common store as `global`. The old folder is left as it was, with a note beside it (`joined.json`) that says where it went. Every other project that used the common store follows the note at its next turn: it uses the shared store, and its default stack is its own scope and `global`.
- With no word, `mem store join` brings the store the project uses; else the project's own, where it has one that was never joined. `mem store join own` and `mem store join common` name the store. So a project that has both brings both, in either order, and a common store that no project uses any more can still be brought. The common store is never brought by a project that does not use it unless it is named: what it holds becomes `global`, which is more than one project's. A project moves to the shared store when the store it uses is joined. `mem store` names each store from before scopes that is there and not joined.
- **A store is brought once.** The scope joined into keeps the name of the store joined, which is its folder, with what the join brought. That is written in the transaction that brings the rows. A join of a store the shared store already holds brings nothing and is answered with what the first brought; the command then writes the note beside the old store where it is missing. A join that was interrupted after the rows were brought is therefore finished by running it again.
- From the export until the join ends, the store being joined answers nothing. Requests under way when the export is asked for are finished first, and every request after it is refused with `conflict` until the join has ended, made or not. What the export holds is therefore all the store holds.
- The store is closed for the connection that asked for the export. It opens when that connection asks `join-end`, or when that connection ends. The command that joins holds the one connection from the export to the end, so the store's process does not leave for want of use meanwhile, and a join that dies leaves no store closed. One join of a store at a time: while it is closed for one connection, another that asks for its export is refused with `conflict`, and the `join-end` of another opens nothing.
- A join brings the elements and all their versions; the relationship vectors, as the record of the scope joined into; the fields a seat keeps, the accounts with their moving averages, `s_mean`, the rating window and `t_mean`, as those of the view seated in that scope; triggers, a trigger of the same kind and pattern being one trigger; situations; the word index; pairs; and the meaning vectors where both stores use the same meaning component. Where they do not, the vectors are left to be worked out again and the reply says so.
- Ids are given anew. Turns, occasions, rounds, passes and indexed documents stay behind: they are the history of the old store. A source that named a turn of the old store is dropped.
- Rounds are carried over as long ago as they were. A round that lies before the shared store began is kept as its first, and an element whose time of being recent had passed in the old store is kept as one the seat has not yet met, so that it is not made recent by the move.
- Only a store with no scope but the root is joined, and never as the root. The store joined writes the export among its own files and the shared store reads it from a folder of its own; the user's command carries the one file across.
- Keeping apart means separate files in a separate folder, opened by a store process of their own. Who may read those files is for the system they are on to decide: the program does not encrypt them (section 28).
- `MEM_HOME` still names one store outright.

### 31.3 Where an element lives

- Every element has a `scope`. It belongs to the node, not to a version.
- An element is **visible** to a session when its scope is loaded by the session. An element that is not visible is, for that session, as if it were not stored: it is not called, not offered, not on the pending list, and not in a query, a list or a look.
- `write` takes `scope`: any loaded scope the session holds `full`. Without it the element goes to the session's **write scope**: the loaded scope the project's configuration names as `write_scope`, where the session holds that one `full`; else the project's scope, for a session seated in the combined scope of that scope and `global` and nothing else, where it holds the project's scope `full` (section 31.2); else the seat.
- Narrowest is the default so that nothing spreads by accident. An element reaches a wider scope only by a write or a revision that names that scope. The model is told to write to the root or to `global` only on the user's word.
- `revise` takes `scope`: any loaded scope the session holds `full`. It moves the element, all its versions with it, and changes no value. Records of scopes that no longer load it are left in place and do nothing. The record of the scope it moves to is given an entry at 0 for each of the element's own triggers where it has none, so that the element is called there by its own triggers as anywhere; it starts there with what that scope and the scopes above it hold for it, which for a scope that never met it is nothing.
- Revising, moving, merging or resolving an element needs its scope held `full`. Answering it, fading it or shadowing it from a narrower scope does not: those change only what the session holds itself.
- A command the mode does not cover is refused with `scope_mode`, which names the scope and the mode it is held in. It is refused whole: a `resolve` answer to an element whose scope is not held `full` opens no occasion and changes nothing, in work or in a review. A review resolves an element of any kind (section 17), and the same holds for each.
- `look`, `list` and `search` take `all`: every element of the store, each one outside the view marked with its scope. Any other command that names an element outside the view is refused with `out_of_scope`.

**Shadowing.** A narrower scope can hold its own form of an element from a wider one.

- `write` takes `shadows`: the id of a visible element S of the same kind whose scope the new element's scope is under.
- In a view that sees both, S is not called and not offered, and a query lists it marked `shadowed by` the new element's id.
- The new element N has its own text, triggers and meaning vector. For every weight, N reads what S reads in that view and adds its own records to it (section 31.5), so N goes on following what the wider scope learns about S. N's own entries start at 0, the entry to itself included.
- Where N is in hand, a weight another element holds to S counts as a weight to N.
- A chain of shadows is read from the widest to the narrowest. Being shadowed moves S nowhere: it is simply not called in that view.

### 31.4 What each scope keeps for an element

There is one **record** for an element in a scope, made when something first has to be written to it. The fields of section 5.2 fall into three groups.

| Group | Fields | Read by |
|---|---|---|
| Of the element | `id`, `node`, `kind`, `gist`, `body`, `triggers[]`, `when`, `do`, `why`, `check`, `sources[]`, `prev`, `meaning`, `meaning_by`, `scope`, `shadows`, `form`, `created`, `pruned_at`, `checked_weight`; and `state` where it is `resolved`, `superseded` or `pruned` | Every view that sees the element |
| The layer, in each record | The relationship vector: every entry | Every view that loads the record's scope, summed (section 31.5) |
| Of the view, in each record | `state` where it is `active`, `leased` or `standing`; `lease_until`, `lease_trigger`, `lease_c`; the four counters; `insistent`; `flagged`, `flag_strength`, `cooled_n`; `salience`, `sal_n`, `sal_seen[]`; `v_for`, `v_against`; `last_note`; `last_attended`, `last_reviewed`, `recent_from`, `last_shown`, `last_slow`; `time_fired`; `before_window`; and the accounts of section 31.6 | Only a session whose seat is the record's scope |

- At writing, the record of the element's own scope is made with strength `S0`, the starting `prune_weight`, and an entry at 0 for each of its own triggers. The record of the writer's seat, where that is another scope, is made with `recent_from = now`.
- A record that does not exist reads as: every entry 0; every view field as section 5.2 starts it, except that `recent_from` is empty. An element is recent only in the view that wrote it or attended it. In a view that has never shown it, it counts as never shown.
- Each view has its own `s_mean`, `s_count`, `drawn` (section 31.8), rating window, `rated_better` and `rated_worse`, kept by seat: what a typical act of attention is, and how a rater usually rates, belong to the one who attends and rates. `H`, `rounds_closed`, `seq`, the calibration, triggers, situations and pairs stay store-wide. So does a rest, which belongs to a session.
- In an entry other than the one to the pruning node, a record never holds less than 0. The entry to the pruning node may be of either sign in any record, so a narrower scope can hold an element nearer to pruning than the wider one does, or further from it.

### 31.5 Reading

- The **effective** value of an entry, for an element in a view, is the sum of that entry over the records of every loaded scope; plus what near siblings lend (section 31.7); plus, for an element that shadows another, the effective value of the same entry of the one it shadows.
- Every rule of sections 8 to 17 that reads a weight, strength or `prune_weight` reads the effective value in the session's view: the three ways of being called, `rel`, the rings, the order of section 9.2, in work or out of it, the divisor `1 + strength` of a charge, the limits on a charge and on a pull, the choice of stage C.
- Every rule that reads a field of the view reads the record of the session's seat and no other.
- In the order of section 9.2 one key is added after the larger `rel` and before the kind: the element whose scope comes first in precedence (section 31.2). Narrower wins only between elements that have earned the same in this context.
- Only visible elements are compared with the context. The meaning index is kept by scope.
- A view may keep the sums it has worked out. Each record carries a version that every change to it advances, and a kept sum is used only while every record it was made from still has the version it had.

### 31.6 Writing

- A field of the view is written in the record of the session's seat and in no other: a lease, the counters, `insistent`, cooling off, salience, valence, recency.
- Every change to an entry of a row is **shared** among the loaded scopes that see the element (section 31.8). This covers a charge, a pull on return, and what attention adds at a round close to strength, toward the pruning node and to the nodes of the context. Each of those scopes takes its part in its own record. The parts sum to the change, so the view that earned it reads the whole of it at once.
- A limit that sections 13 to 15 put on a change is worked out on the effective value in the view, and the change that results is then shared.
- **Accounts.** For each scope a seat has written to for an element, the seat's record keeps an account of what it put there: the tracked quantities of section 15 (`away`, `gain`, and the average of each entry), and, for the entry toward the pruning node, `put` and `settle_base`. `put` is the sum of everything this seat has added to that entry in that scope. Each part of a change enters the account of the scope it went to, by the rules of section 15. Settling is done account by account and reads `put` where section 15 reads `prune_weight`. A pull lowers `put` and `settle_base` alike. While no other seat has written to a record, the `put` of the seat that made it is the entry itself.
- **A fade call** is made account by account. Steps 3 to 7 of section 15 are applied to each account the calling seat has for the element, and what each step takes is taken from the record of that account's scope. Each scope gets back exactly what this seat's attention put there during the window. Nothing another seat put there is touched.
- A fade call writes only where the calling session may write: the accounts of the scopes that are its sharers of the element now (section 31.8). An account for a scope the session holds `read`, or for a scope that no longer sees the element, is left as it is, with its record. Another session of the same seat that holds that scope `weights` or `full` can still take back what the seat put there.
- `resolved`, `superseded` and `pruned` belong to the element: a commitment resolved in one view is resolved in all.
- An idle pass has the view of the session that begins it. `mem idle run` and stage D have no view.
- That view is the pass's and nobody else's. A command of the pass (`idle next`, `idle keep`, `idle end`, the report of its attention, an answer in a review) is read in it whoever sends it. Any other command of another session, given while the pass is open, is read in that session's own view.
- What a review credits and what a nudge adds are shared and settled account by account, as any other change of the seat is.
- Every command of a pass keeps the seat of the pass (section 31.10).
- A regret (section 16) moves `H` as before. The seat's own part of the entry to the pruning node is set so that the effective `prune_weight` in that view is `F_WORK × H`.
- An element's text is written where the element lives. A session changes no record of a scope it does not load, none of a scope that does not see the element, and nothing in a scope it holds `read`.

### 31.7 Near siblings

A scope that has earned little can lean on scopes like it, the way an element leans on a situation that is partly present.

- A **sibling** of a named plain scope `s` is a plain scope that shares a parent with it and is not loaded. Its **presence** is the calibrated nearness (section 6.3) of the two `about` vectors, where that is at least `NEAR_CALL`; otherwise the sibling lends nothing. At most the `SCOPE_K` nearest siblings of each named scope lend, the lower name first where two are equally near.
- A sibling `t` lends the records that would be loaded if `t` were named in place of `s`: its own, and those of every combined scope that has `t` as a member and whose other members are loaded.
- It lends the entries to triggers, situations and other elements, each multiplied by its presence. It lends no strength and nothing toward the pruning node: it says where an element belongs, not how much the element is worth here.
- What is lent is read at each point from the sibling's records as they stand. It is never copied. The scope's own records are written on top of it, so nothing jumps when the scope first earns something of its own.
- A call that is full only through lent weight is not a full call for the charge: its `c` is the largest presence among the siblings that lent to it.
- With no meaning component, or an empty `about`, nothing is lent.

### 31.8 Sharing what is earned

A seat is a mix of the scopes it loads, and seldom an even one. One who administers desktops and also keeps a budget draws on desktop knowledge all day; a bookkeeper who happens to work at a desktop draws on it now and then. What each learns about a desktop element is worth more to the desktop scope the more of their attention that scope has drawn. The measure is the attention itself.

- For each scope it loads, a seat keeps `drawn`: the sum of the shares `s` of the measured occasions, in this seat, of elements that live in that scope. It is added to at step 4 of a round close, with `s_mean`, from all the attention of the occasion, cancelled or not. A fade call leaves it as it would have been.
- The **sharers** of an element, for a session, are the loaded scopes that see it and that the session holds `weights` or `full`: those with the element's scope in their closure. The seat is always one of them. The element's own scope is one unless it is held `read`.
- The **share** of a sharer other than the seat is its `drawn` divided by the sum of `drawn` over every scope the seat loads. The seat's share is what is left of 1. While that sum is 0, the sharers have equal shares.
- Shares are read as they stand when the change is made.

What follows from this:

- An element that lives in the seat has one sharer. All it earns stays there.
- The share of a loaded scope that cannot see the element, or that is held `read`, stays with the seat. That part of the experience belongs to the place where the scopes meet.
- A seat that draws mostly on its own elements moves the wider scopes little. A project that works from what it wrote itself barely touches the root or `global`.
- A scope learns from one seat alone, as the weight is earned. It needs no second seat to agree and no later pass.
- No share is a number that was set. Each is a count of attention already measured (principle 6).

**An example.** `role/desktop`, `role/budget` and `role/books` are children of the root. The administrator sits in `role/budget+role/desktop` and the bookkeeper in `role/books+role/desktop`. Element E lives in `role/desktop`. Nothing lives in the root.

| Seat | `drawn` by `role/desktop` | by its other role | by the seat itself | Share of `role/desktop` |
|---|---|---|---|---|
| Administrator | 14.0 | 4.0 | 2.0 | 0.7 |
| Bookkeeper | 2.0 | 17.0 | 1.0 | 0.1 |

Each attends E, and at the round close each has `g = 0.40` to add to E's strength.

| Seat | To the record of `role/desktop` | Kept in the seat's record |
|---|---|---|
| Administrator | 0.28 | 0.12 |
| Bookkeeper | 0.04 | 0.36 |

The record of `role/desktop` has gained 0.32. The administrator now reads 0.44 more than before: its own 0.40 whole, and 0.04 the bookkeeper put in the scope they share. The bookkeeper reads 0.68 more. A third seat that loads `role/desktop` and has never met E reads 0.32 more. Had the administrator attended an element of `role/budget`, that scope would have taken 0.2 of the gain and the seat kept 0.8.

If the administrator then fades E, its two accounts give back 0.28 to `role/desktop` and 0.12 to its own record. The bookkeeper's 0.04 stays where it is.

### 31.9 Pruning across views

- In work or out of work is decided in each view from its effective `prune_weight`. It is reversible and deletes nothing.
- Stage D reads, for each element, the least effective `prune_weight` among the views seated in the element's own scope and in every scope that has a record for it. The last three rows of section 16, and `checked_weight`, read that value. An element loses nothing while any view holds it below the line: rarity in one place is no ground to forget.
- Only a view that sees the element counts. A record left behind in a scope the element was moved out of (section 31.3) takes no part: no session reads it.
- For an element that shadows another, each view's value includes that of the element it shadows, as the view itself reads it (section 31.5).
- The neighbours of an element, for `uq`, are counted among the elements visible wherever the element is: those whose scope is in the closure of its own.
- A trace is called and offered as a slow return in any view that sees it.

### 31.10 Interfaces

| Where | What is added |
|---|---|
| `write` | `scope`, `shadows` |
| `revise` | `scope` |
| `look`, `list`, `search` | `all` |
| `scope`, for the model and the user | With no argument: the stack, the seat, the mode each loaded scope is held in, and the scopes of the store with their parents, `mode` and `about`. `use` with names: the session's stack from its next prompt. The model names no mode: each scope takes the mode the project's stack gives it, or else its own. The model is told to change its stack only when the user says to |
| `scope`, for the user | `add` with a name, `about`, parents and a mode; `about` with a name and a new line; `mode` with a name and a mode; `default` with entries: the project's default stack; `write` with a name: the project's write scope; `agent` with an agent's name and entries: the stack that agent adds. An entry may carry a mode wherever the user gives one, except the write scope, which takes none. An entry that cannot be read (a mode that is none of the three, a name no scope could have) is refused when it is set. These are forms of the command line only: the model's tool has `show` and `use`, and refuses the others, the arguments only they take, and a name written with a mode |
| `store`, for the model and the user | With no argument: which store the project uses. `common` and `project` (section 31.2), which the model is told to use only when the user says to. For the user alone, at the command line: `use` with a name or a path, `shared`, and `join`, with `own` or `common` where the store is named (section 31.2). The model's tool refuses these three and says they are the user's to change |
| The project's configuration | `store`, `scope`, `stack`, `write_scope`, `stack_by_agent` |
| The environment | `MEM_SCOPES`; `MEM_AGENT`, the agent's name where the harness reports none (the hook input's `agent_type` comes first) |
| Errors | `unknown_scope`, `out_of_scope`, `scope_mode` |
| Records (section 21) | The session record keeps the stack and the seat. Every occasion, command and exposure record keeps the seat it was made in, the mark a pass leaves in the turn it was begun in included. A command record keeps the elements it ended without naming them (section 32.4) |
| Export and import | Scopes, and one line per record of an element in a scope |
| `stats` | `by_scope`: for each scope, the counts of section 30.3 of the elements that live in it: how many, how many are not pruned, by kind, by state and by form, flagged and marked. Whether an element is leased or standing is counted as the seat of its own scope keeps it. It is flagged or marked where any seat has it so; the same holds for the store's own two counts |

**Migration.** The schema version rises by one. The scope `root` is made. Every element takes `scope = root`. Each element's row, averages and view fields become its record in the root, and the store-wide `s_mean`, `s_count`, rating window and rating counts become those of the view seated in the root. A session with no stack sits in the root. A store in which no other scope is ever made behaves, bit for bit, as it did.

### 31.11 What this changes in sections 1 to 30

| Section | Change |
|---|---|
| 3 | Scope, combined scope, closure, seat, view, record and effective value join the words |
| 5.2, 5.3 | The fields are split as section 31.4 says. "The row" of an element is its effective row in a view |
| 5.7 | `s_mean`, `s_count`, `drawn`, the rating window and the rating counts are kept by seat |
| 8, 9 | Calls, rings and order read effective values; only visible elements take part; one order key is added |
| 12 to 17 | Fields of the view are written in the seat's record. Every change to a row is shared among the loaded scopes that see the element. The tracked quantities of section 15 are kept by the seat, one account for each scope it wrote to |
| 16, 17 | Stage D reads the least effective `prune_weight` over views |
| 22.1, rule 8 | Weights belong to the scopes of the store. A session reads the sum of those it loads and shares what it earns among them |
| 28 | "A hook input from a sub-agent is ignored" stays. A sub-agent with a seat of its own is the next step and is not in this version |
| 30.4 | Projects are scopes of the shared store by default, and a project can be given an alternate store (section 31.2) |

### 31.12 Never, chosen, decided, limits

**Added to section 23.**

21. **A store with no scope but the root differs from a store before scopes.** Every stored value and every output is bit for bit the same.
22. **A session changes a record of a scope it does not load, or of a scope that does not see the element.**
23. **The parts of a change do not sum to it.** For every change to an entry, the amounts written to the sharers sum to the change within a relative difference of 1e-12, and the view that made it reads all of it.
24. **A fade call takes from a scope anything but what the calling seat put there.** What a call takes from each record is the window of the caller's own account for that scope. Two runs that differ only in what other seats added to the same records take the same amounts.
25. **Stage D deletes a field of an element that some view holds below the line.**
26. **A scope refuses anything but a command of the memory's own.** The only refusals are of a command that names an element outside the view, and of one the session's mode in a scope does not cover. No hook fails, and no action of the model's is blocked, on account of a scope or a mode.
27. **What a sibling lends is stored.** Lent weight is in no record and no average, and a change in the sibling shows at the next point.
28. **Anything crosses from one store to another.** No operation opens a second store, and nothing read from one store is written to another, except `mem store join`, `import` and `export`, each run by the user.
29. **A session changes anything in a scope it holds `read`.** After any operation of the session, every record and every element of that scope is as it was.
30. **A mode changes what a session is offered.** Two sessions in the same seat that hold a scope in different modes are offered the same elements, in the same order, from the same store.

**Added to section 24.**

| Name | Default | Valid | What it decides |
|---|---|---|---|
| `SCOPE_NAME_MAX` | 64 characters | 1 or more | The longest name of a scope |
| `STACK_MAX` | 4 | 1 or more | How many scopes a session may name |
| `SCOPE_K` | 3 | 0 or more | How many near siblings of a named scope lend to it. 0 turns lending off |
| Large-store target with scopes | A seat whose closure holds 8 scopes, with 3 siblings lending | fixed | The target of section 24 is to hold at this size. To be measured |

**Decided here, and open to change.**

| # | Point | Decision | The other way |
|---|---|---|---|
| 1 | One store or a store for each project | Settled: the shared store by default, with each project a scope of it, so that a role or identity keeps what it learned across projects; and an alternate store for a project whose data has to be kept apart | Attach the shared store beside a project's own, so that a project kept apart could still read a role or identity. It costs a second set of ids, two stores read at every point and sharing across files, and it would let data cross the line the alternate store is there to draw |
| 2 | Where experience lands | Settled: each change in weight is shared among the loaded scopes that see the element, and the seat keeps the rest (section 31.8) | All of it in the seat, with the idle pass moving down what at least two seats agree on. What is true only where two scopes meet would stay whole. A scope would learn nothing from one seat alone, and every seat that agreed would count the same |
| 3 | How the shares are weighted | By `drawn`: the part of the seat's measured attention that each scope's elements have taken, over all time; equal while nothing is measured | Equal always: a seat that seldom uses a scope would move it as much, for each unit of attention, as one that lives in it. Or over a recent window, which follows a seat whose work shifts and needs a length to be chosen. Or turn by turn, from how near the turn's context is in meaning to each scope's `about`, which needs the meaning component and an `about` on every scope |
| 4 | A fade call and inherited weight | It takes back only what this view's attention added | Let a narrower view write a negative difference against a wider scope's weight. The tool would then be more than an undo (principle 6) |
| 5 | What a sibling lends | Entries to triggers, situations and elements, by presence, read live | Strength and the pruning weight as well; or coordinates learned for each scope from which weights are rebuilt. The second gives more transfer and needs far more scopes than an installation has to learn from, and it cannot say why an element was offered |
| 6 | Where a new element goes | Settled: the narrowest scope, the seat, unless the project names a write scope | The project's scope always. Other roles in the project would see it at once, and so would what one role should not hand to another |
| 7 | `s_mean` and the rating window | By seat | Store-wide, as before |
| 8 | Situations | Store-wide landmarks; only the weights to them are by scope | A set for each scope. Fewer vectors compared, and the same circumstance met in two scopes would be two landmarks |
| 9 | What a session may change in a scope | Settled: three modes on the session's hold of each scope, `read`, `weights` and `full`, taken from the stack entry or else from the scope. An arrangement, not a lock | Grants by identity, with the store refusing by who asks. It needs identities the program can check, which it has none of, and it belongs to the systems that guard the files (principle 4) |

**Limits.**

- What is true only where two scopes meet is kept apart only in the part the seat keeps. A seat with no elements of its own, in a project whose elements have drawn nothing, keeps nothing apart: all it earns on a role's elements goes to the role, unless it holds the role `read`.
- Two seats that disagree about an element both move the record of the scope they share. That record holds the net of the two, and each seat's own verdict survives in what it kept.
- `drawn` is counted over all time. A seat whose work shifts is followed only as new attention outweighs old.
- The first changes of a new seat are shared equally, and the shares swing while little has been measured.
- What a sibling lends and what the scope later earns for itself are both counted.
- A fade call cannot lower what other seats put in a shared scope. A seat's charges do reach that scope, by the seat's share.
- A commitment that lives in a scope held in less than `full` cannot be resolved from there.
- A scope held `read` by everyone who loads it learns nothing. Its weights stay as they were written, and each reader's own record carries what that reader has learned of it.
- A mode keeps out mistakes, not intent. A session can still shadow an element of a scope it holds `read`, and can let it fall out of work in its own view.
- A view's `s_mean` starts at 0, so a new seat charges nothing until it has measured something.
- Each loaded scope adds one read for each element compared, and each change writes one record for each sharer. The cost at the large-store target has not been measured.

### 31.13 Settled in the building

- `global` and a project's scope are made the first time they are named. The root has a stored row only once it is given an `about` or a mode.
- Which element shadows which is kept store-wide, under the key `scopes.shadows`.
- Moving an element changes its `scope` and nothing it has earned (section 31.3).
- The root seat's `t_mean` and its count are in the store-wide row; every other seat's are with its `s_mean`.
- The pair set is the store's. A pair across scopes (section 32.5) is drawn until a live element of the meeting scope has the seen one among its sources.
- `why` on an element outside the view says that it is outside it and names its scope; it refuses nothing.
- With `MEM_HOME` set, the stack is what `MEM_SCOPES` names and nothing else: one store named outright has no project.
- A session met for the first time sits where the client's stack says. A turn that a command opens for a session already known keeps that session's seat.
- `mem store project`, for a project that used the common store of section 30.4 before it was joined, goes back to the project's own store from section 30.4 if it has one, and otherwise to the shared store.
- A project that used the common store and also has a store of its own that was never joined uses the shared store once the common store is joined. Its own store is then named by `mem store` as not joined, and `mem store join` brings it.
- The request that brings a store carries the store's name as `from`. With no file it only asks whether that store was joined. `join-end` opens a store that was closed for its join.

**Not in this version.** Removing or renaming a scope. A second store attached beside the first. Coordinates learned for scopes. Moving to a shared scope what several seats hold alike in their own records. A seat for a sub-agent. Modes granted by identity. Moving an element's text between scopes without a command that says so.

## 32. Growing from experience

**Status: built** (section 31).

The memory has held what the model chose to write down. An active mind also goes back over what happened to it, most of all over what cost it effort or went badly, and keeps the lesson. This section brings the stretches of work most worth a second look back to the model in the idle pass, and gives what it writes from them a start that comes from the effort the work itself took. The program still holds no model (section 17): it chooses what to bring back by plain code from what it has already measured, and the model decides what, if anything, the lesson is.

### 32.1 Episodes

An **episode** is a closed turn that carries at least one mark. A mark is a fact the store already has, or that the harness reports. None is a judgement of the work.

| Mark | Holds when |
|---|---|
| `effort` | The turn was measured and its total thinking was above `t_mean`, the running mean of the total thinking of the measured turns of its seat as it stood before this turn. The ratio is kept |
| `rated` | Its round closed with a rating of better or worse. The rating and `e` are kept |
| `cut_in` | The turn was closed by the opening of the session's next turn on a new input, not by the model stopping and not by a `T_CALLS` cut: the user spoke before the model had finished |
| `failed_then_done` | An action of the turn was reported as failed, and a later action of the same tool in the same round was not. `acted` carries `failed` where the harness reports it: the packaged harness reports a failed tool call by its own event, and the hook passes it on. Where the later action is in a later turn of the round, the turn that failed takes the mark when the later one closes |
| `faded` | A fade call was made in the turn |

- `t_mean` and its count are kept by seat, beside `s_mean`.
- A mark changes no weight. It can only lead to a review, as time does (section 17).
- A turn keeps two more fields: `reviewed`, the pass that showed it, and `spent` (section 32.3).
- `stats` gives the episodes: how many turns carry a mark, how many of those are not yet reviewed, how many are spent, and the count of each mark.

### 32.2 Stage E of the idle pass

Stage E comes after stage B and takes up to 1/4 of the places left, rounded down. It draws from the episodes of the pass's seat that have not been reviewed. First that differs decides:

1. Rated worse, the larger `e` first.
2. `cut_in`.
3. `failed_then_done`.
4. `faded`.
5. The larger ratio of `effort`.
6. Rated better, the larger `e` first.
7. The later turn.

A place of the pass that has nothing left to show, because its element was merged away, pruned or resolved since the pass began, is passed by and takes no review number: the reviews of a pass are numbered as they are shown, so that the steps after each `mem idle next` belong to the review it printed.

`mem idle next` prints an episode in a `review` frame from the turn's record: its input text; its actions in order, each cut to `LINE_MAX` characters; every element that had an occasion in it, with the response given and its share; its marks; and the rating of its round. Each element printed gets an occasion of source `idle`, as in any review.

In the review the model may write elements, revise elements that were in the episode, or do neither. `write` takes the turn among its `sources[]` (written `t` and the turn number). An episode shown is reviewed, whatever was done with it. A turn given as a source outside the review of that turn is kept as where the element came from and starts nothing; a turn that is no closed turn of the store is refused as an unknown id.

Who runs the pass is as section 17 says. The package carries a command for the packaged harness that runs it headless with the memory's tools: `mem idle drive`. It is not set as `idle_command` until the user sets it, because it spends the user's own model use at the end of each session.

- `mem idle drive` asks the store whether a pass can start (`mem idle due`, which changes nothing). Where none can, it says why and runs no model.
- Otherwise it runs the harness and waits for it: the packaged one, headless and allowed the memory's tools and no others, or the program and arguments given after `--`. The prompt, which asks for the pass and nothing else, is added as the last argument. The packaged command is `claude --allowedTools mcp__plugin_mem_mem -p`: the option that names the tools takes every word after it that is no option, so it does not come last.
- A pass the harness left open is ended when the harness exits, so that the next one can start.
- The harness is run with `MEM_IDLE_DRIVER` set. The hook for the end of a session in which it is set starts no `idle_command`: a driven pass drives no pass. Nor does it make a pass without reviews in its place: `idle run` is for a store with no `idle_command`, and a pass that was due and not made stays due. `mem idle drive` itself does nothing where it is set.
- An `idle_command` is started once at the end of a session, whether or not the store process answered within the hook's deadline: the command waits for the store itself, so a busy machine does not cost the memory its pass.
- An `idle_command` is run in the folder of the session that ended, so that a command of the memory's in it finds the same store and the same scopes. One whose first word is `mem` is run by the program itself, whatever the search path holds, with `"…"` keeping an argument together; any other is given to the system's shell as it is written, quotes and all, so that a quoted path with a space in it stays one word. `MEM_ENDED_SESSION` names the session that ended.

### 32.3 What a lesson starts with

Thinking in a step that operated on no element was spent on the task (section 11) and has belonged to nothing. When an element is written from an episode, that thinking was spent on what the element now records.

At the end of the pass, for each episode reviewed in it that is not `spent` and from which at least one element was written:

1. `free` is the turn's total thinking less all that was attributed to elements, cancelled or not. `T` is the turn's total.
2. `g = (free / T) × (1 + e)`, with the `e` of the turn's round, or 0 if that round has not closed or was not rated. It is divided equally among the elements written from the episode in this review.
3. Each part is applied as section 14, step 3, in the pass's seat, shared as section 31.8 says: to strength, to the entry toward the pruning node, and among the nodes of the episode turn's final context in proportion to their presence. Where that context holds no situation, section 7.4 is applied to it now, from the turn's stored input text and actions.
4. Each part enters the moving averages as any gain does, so a fade call on the element can take it back.
5. Where the round was rated, each element takes one count of valence from it (section 14, step 6).
6. The turn is `spent`. Its free thinking is given once.

A lesson therefore begins tied to the circumstances it was learned in, by the amount of thought those circumstances took, and more strongly the more its outcome surprised. No number in this is assigned: each is a measurement already made. The thinking of the review itself is attributed as in any review.

### 32.4 Merging

`mem merge KEEP DROP`, with any field of `revise` but `scope`, for the model and the user.

- Both are visible, of the same kind, and `KEEP` is visible wherever `DROP` is: the scope of `KEEP` is in the closure of the scope of `DROP`. The session holds the scopes of both `full`. The records of `DROP` in other scopes are moved as part of the change to the element.
- The merge is made first and `KEEP` is then revised with the fields given, as one change: where the revision is refused, for a field that cannot stand or for a source nothing has, nothing is merged. A merge moves no element: `scope` is refused, and an element is moved by a revision of its own. `DROP` becomes `superseded`, with `merged_into` naming `KEEP`. An id of `DROP` given in any later command is taken as `KEEP`, through as many merges as lie between, up to 32. `list` no longer shows `DROP`. An element is not merged into itself, and one already merged away is not merged again.
- In each scope that has a record for `DROP`: every entry to a trigger, a situation or another element is added to the same entry of `KEEP`'s record there; strength is added to strength; the entry toward the pruning node becomes the lesser of the two. Entries of either to the other are dropped. The accounts and view fields kept for `DROP` are dropped with it.
- A weight another element holds to `DROP` counts from then on as a weight to `KEEP`.
- An occasion that stood open for `DROP` in the turn or the pass of the merge is released: no answer could reach it, since its id is `KEEP`'s from then on. The close of that turn charges `DROP` nothing and counts nothing against it.
- What is earned after the merge goes to `KEEP`. Where `DROP` is in the context of a turn, `KEEP` takes its place there, with the larger presence where both are in it. Attention measured on `DROP` in a round that the merge falls in is counted for `KEEP` at that round's close. No entry is made from or to a node merged away, and no record is kept for it again.
- The merge names `KEEP` and ends `DROP`. `DROP` was live until the step of the merge (section 11), so what a step before it measured on `DROP` stands, whether or not any command named `DROP`. Where the merge was no command of a turn `DROP` has an occasion in (it was made in a pass begun from that turn, or by another session), `DROP` was live in every step that turn has.
- In a review, the step that makes the merge operates on `DROP` where `DROP` is under review, as it does on `KEEP` where `KEEP` is. What the pass measured on `DROP` is credited to `KEEP` at the end of the pass, by the table of section 17, whether or not `KEEP` is under review. An element credited so that was not under review is not nudged, kept or reset by that review.
- Where `KEEP` has no entry toward the pruning node in a scope, the lesser of the two is read against 0, as any entry that is not there is read.
- The merge is an action. The attention of the step that makes it is attributed to `KEEP`.

### 32.5 The same lesson in two scopes

Two elements in scopes that do not see each other may say the same thing. Each was learned separately.

- The pair set of section 5.9 also takes pairs of live elements whose scopes are not in each other's closure, where their nearness is at least `NEAR_ALIKE` and the two scopes have a **meeting scope**: the narrowest scope other than the root that is in the closure of both. With no meeting scope there is no pair: two projects whose only common ground is the root share nothing unasked.
- Such a pair can be drawn in a pass whose view sees one of the two and loads the meeting scope. Both are printed, the unseen one marked with its scope. The unseen one gets no occasion and no weight: it is exposure.
- The review may write one element in the meeting scope with the seen one among its sources, or merge the seen one into an element already there. The unseen one is left to a pass of its own view, which will draw the pair it now makes with the new element.

### 32.6 What this changes in sections 1 to 30

| Section | Change |
|---|---|
| 5.2 | `merged_into`. A source may be a turn |
| 5.3 | "Changing one element never writes to another's row" has one exception: a merge |
| 5.8 | A turn keeps its marks, `reviewed` and `spent`. `t_mean` and its count are kept by seat |
| 17 | Stage E, between B and C |
| 23, rule 3 | Two more ways a relationship vector changes: a merge, and the start of a lesson. Both follow from attention that was measured |
| 30.3 | `merge`. `acted` takes `failed`. `write` takes a turn as a source. `idle` takes `due` and, at the command line, `drive` |
| 30.5 | A sixth hook, `post-tool-failure`. The end of a session starts `idle_command` once, deadline or not, and nothing where the session was a driven pass. A hook that is silent for a project whose file cannot be read says so in its log |
| 30.6 | Six hooks are registered. The tool server lists sixteen tools |

**Added to section 23.**

31. **A turn's free thinking is given twice.** A `spent` turn gives nothing more, and the parts given from one episode sum to no more than `(free / T) × (1 + e)`.
32. **A mark changes a weight.** Two runs that differ only in the marks of their turns leave the same weights until an episode is reviewed.
33. **A merge loses attention.** After a merge, `KEEP`'s strength in each scope is the sum of the two, and every entry of `DROP` to a node other than `KEEP` is in `KEEP`'s record.

**Limits.**

- Thinking spent on a task is not all about the lesson later drawn from it. A lesson takes the whole of what no element took.
- An episode is seen through the turn's record: its input, its actions and its elements. The model's replies are not stored and are not shown.
- A merge drops the window of the element merged away. A fade call can no longer take back what attention added to it.
- Nothing is learned from an episode until a pass reviews it. With no driver for the idle pass, stage E does nothing.

## 33. Seeing what the memory does

**Status: built** (section 31), except section 33.3, which is a list of what is still to be shown.

### 33.1 Why an element was offered, or was not

`mem why ID`, for the model and the user, with an optional turn number. It answers for the latest point of the session's open turn, or for the turn named. It prints one frame of kind `why`:

- **Where it stands in this view:** its scope; in work or out of it, with the effective `prune_weight` and the line; a rest, a lease or a shadow in force; whether it is visible at all.
- **The call:** the ring and the way; whether one of its own triggers fired; and each term of `rel`: the node, its presence, the effective weight, and under it the amount each scope's record gave, with what each sibling lent and that sibling's presence. Then `near` and `c`.
- **Its place:** where it stood in its ring, and the first key of section 9.2 on which it came behind the element before it.
- **If it was not offered:** the first condition of section 9.1 that failed, that a notice opened the turn and it is held until its first action, or that the allowance ended before it, or that a ring nearer than its own had something to offer, or that its ring does not open during work because it lies beyond `RING_MAX`.

For a past turn the ring, the way, `c`, `rel`, `near` and the context come from the occasion record. The split by scope is read as the records stand now, and the frame says so.

`why` is exposure. It opens no occasion, the element it names is not `fetched`, and no thinking is attributed through it.

### 33.2 Whether anything is being measured

Nothing is learned in a turn that is unmeasured (section 11), and a turn can be measured and still credit no element. Both are silent.

- `stats` gives, for each seat and over its last `HEALTH_WIN` closed turns: how many were measured, and by which method; how many were unmeasured; and how many were measured, offered at least one element, and credited none.
- `health` adds a warning line, and does not fail, when more than `UNMEASURED_WARN` of those turns were unmeasured, or when every measured turn that offered something credited nothing. The line names the seat and says that attention is not reaching the memory there.
- `stats` also gives, for each seat and over the rounds of those turns, the counts of section 14.1: answers shown to look back at, answers changed, answers left standing, judgments that took no measured thought, elements named in a warning of a pattern, answers that gave no rest after a warning, and notes repeated within one judging call. `health` adds a warning line when answers were judged and every judgment took no measured thought: the look back is then being answered by reflex too.
- `stats` gives, for each seat and over those turns, measured or not, how many answers were given and how many of them were `not_applicable` as first given. A high share is not held against the model and is never shown to it as a warning: it says that the memory is offering this seat what has no bearing, which is the memory's fault to mend (triggers too wide, elements in too wide a scope), or that the seat is clearing. The counts of the line above tell the two apart.
- `stats` gives, for each seat and over those turns, what the memory offered and what came of it. `offers`: the elements offered, under the first way each was called (`own_trigger`; `tie`, a learned weight to a fired trigger or to an element in hand; `ring2`; `situation`; `meaning`; `recent`), and for each way how many were answered as bearing on the work (`bore`), as seen and not used (`seen`: `note`, or an answer that did not fit the kind), as `not_applicable`, and not at all, each answer as first given. `to_answer` and `answered`: the elements offered for an answer, which leaves out those shown for recall, and how many got one. `by_opener`: the turns, how many of them made no action (`idle`), their offers, and the calls made in them, by who opened the turn: `user`; `notice`, a notice of the harness, a message of another agent or the same input once more; `cut`, the cut of a long run. A way whose offers are mostly set aside is where the memory calls what does not belong.
- `stats` gives what fading did, as `fades`. For each fade call in those turns that has turns of the seat on both sides of it, the offers of the faded element are counted over the turns before it and over as many turns after it, as many as there are on the shorter side. The same two counts are given for the elements not faded in those turns that were offered, in the turns before, at least half and at most twice as often as the faded one: what changed for them changed for a reason other than the fade. `fades_by_rule` gives the same counts for the fades made under each set of rules apart (section 15): `first`, as the tool was first built, and `wider`, with steps 9 and 10. An element faded under either is left out of the others compared.
- `stats` gives what the memory cost in calls over those turns: `work_calls`, the actions of the model, and `memory_calls`, its commands of the memory, both also by who opened the turn. It gives `answers_misfit`, the answers that did not fit the kind of their element and were taken as seen (section 12), and `showings_dropped`, the showings that no client confirmed and that were offered again (section 9.4). Many memory calls in turns that made no action is the memory spending where nothing is done; dropped showings are lists the model was sent twice.
- `stats` gives `refusals`: the commands of the model that were refused in the rounds of those turns, by the code of the refusal. A refusal changes nothing in the memory and costs the model a call; it is counted in the round of the session that was refused.
- The methods are those of section 11. With `attention_method: auto` a harness that records no thinking is measured by `step_tokens`, and `stats` shows which method each seat's rounds used.

| Name | Default | Valid | What it decides |
|---|---|---|---|
| `HEALTH_WIN` | 100 turns | 1 or more | How far back `stats` and `health` look |
| `UNMEASURED_WARN` | 0.5 | 0 to 1 | The share of unmeasured turns that brings the warning |

### 33.3 What is to be shown with a real model

Section 27 asks for the same model on the same tasks with no memory, with flat files, and with the system. That comparison has not been run. Scopes and episodes add cases to it. Each is reported by whether the behaviour predicted appears and what governs it, not by how long anything took.

| Case | What is compared | The behaviour predicted |
|---|---|---|
| Two roles in one project | One memory for both, against a seat for each | With a seat for each, what one role sets aside goes on being offered to the other; and what both attend comes to both |
| A role in a second project | A role that worked in one project starts another, with its scope and without | With its scope, the role's own procedures are offered in the second project at the first matching turn; the first project's facts are not |
| A combination | A role in two projects, where one procedure is right in the first and wrong in the second | The procedure stays ahead in the first project and falls behind the better choice in the second, by what each seat kept for itself. The role's record holds the net of both. If what reaches the role swamps the difference, that is a fault of the sharing rule and is reported as such |
| One who lives in a scope and one who passes through | Two seats that load the same scope, one drawing most of its attention from it and one little, each attending the same element of it | The scope's record moves by most of what the first earns and by little of what the second earns. A third seat that loads the scope is offered the element as the first has shaped it |
| A scope held to be read | A role attached to a new project in `read`, against the same role in `weights`; and a policy scope many seats load and skim | In `read` the role's record is unchanged by the project's work and another project's seat reads the role as before. The policy stays in work for a seat that has never met it, however many readers have let it fall in their own views |
| A new role beside a near one | A role with an `about` close to an existing role's, with lending on and with `SCOPE_K = 0` | With lending, the new role is offered what the near role has earned, at a lower call strength, from its first turn |
| Episodes | The same run of tasks, one of which goes wrong and is corrected, with stage E on and off | With stage E, a later task in like circumstances is offered a lesson the model never chose to write during the work |
| An instruction read at the start | A rule to open the playbook for a kind of task, kept in a policy file the model reads when the session begins, against the same rule as a procedure with a trigger for that kind of task and a `check` on the playbook path. Several fresh sessions of each | From the policy file the model reads the rule and opens no playbook until corrected. As a procedure it is offered at the task and the playbook is opened, in each fresh session, and `complied` records it. Seen informally in a live project in December 2026; not yet measured |
| A procedure that works | The same procedure over many rounds in which it is followed each time | Its share of thinking, taken from its showing to its answer, stays near a typical act and it stays in work. If it is answered at once and its share falls, it is charged, leaves work and the lapse returns: that would be a fault of the measure, to be reported as such |
