---
title: Scheduler actor model
owner: operator
status: active
audience: [contributor, agent, architect]
source_of_truth_for: [multi-GPU scheduler actor model]
last_reviewed: 2026-12-29
review_trigger: behavior-change, new-decision, release
---

# SCHEDULER_ACTOR.md

Up: [docs/DOCS_README.md](../DOCS_README.md). This document owns the approved
multi-GPU scheduler actor model. This document defines the durable target for
v1.7.2 and v1.8.0. This document does not describe shipped behavior. The
shipped v1.7.1 remains single-card; the shipped v1.7.2 MVP is the one-card
pool. The operator approved the model on 2026-12-29. The ruling
lives in [DECISIONS.md](DECISIONS.md). Shipped architecture lives in
[OVERVIEW.md](OVERVIEW.md). Binding invariants live in
[DOCTRINE.md](DOCTRINE.md).

## 1. Status and scope

- Shipped v1.7.1: one card, one witness, one ledger, and one VRAM bar. It does
  not pool cards, split a model, or render a second card. It includes GPU
  inventory, automatic one-card selection, manual selection, child-process
  pinning, and the Ninfer device pin.
- Shipped v1.7.2 MVP: cardless per-card witness and ledger, explicit pinning,
  one-card auto placement, per-card reserves, and per-card UI. The MVP excludes
  split; the two-card card window passed.
- Approved target v1.8.0: atomic split reservation in the same actor. It adds
  an arbitrary enabled card set and auto placement with the candidate policy in
  section 6. Split bindings exist only for tested engines.
- This document describes the approved target model. The v1.7.2 MVP implements
  the one-card pool; the full split target has not shipped.

## 2. Single-writer rule

- One Scheduler Actor owns every mutable scheduler state.
- Only the actor mutates cards, readings, ledgers, slots, jobs, pending
  waiters, the epoch, and the Fit cache.
- Background tasks act as read-only producers of events. A background task
  must not mutate scheduler state.
- Status readers receive an immutable snapshot. They never receive a mutable
  reference to scheduler state.
- API handlers and the tray send commands. They do not write scheduler state.
- The actor alone assigns placement. Adapters render only the selected card.
- The actor uses the current single-writer rule from
  [ENGINEERING.md](../process/ENGINEERING.md). The multi-GPU model adds no
  second writer.

## 3. Components and message flow

The model uses these components:

- Command mailbox: a bounded `mpsc` channel. API handlers, the tray, and
  scheduler callers send a `Command` value and hold a `oneshot` reply channel.
- Event mailbox: a bounded `mpsc` channel. The card sampler, engine runtime,
  and Fit probe send events. They never send mutable state.
- Actor task: one task owns the state. The actor loop uses `tokio::select!` on
  the command mailbox, the event mailbox, and a tick timer.
- Worker tasks: the card sampler reads NVML and `nvidia-smi`. The engine
  runtime launches engines, probes readiness, releases engines, and reports
  release proof. The Fit probe runs the engine calculator.
- Snapshot path: a status command returns an immutable snapshot on its
  `oneshot` reply channel.

The actor must not perform NVML sampling, `nvidia-smi` calls, engine process
spawn, HTTP readiness probes, Fit probes, or file-system I/O inline. The actor
sends work to worker tasks and receives the result as an event.

The message flow follows these steps:

1. A caller sends a command on the bounded command mailbox. The caller awaits
   the `oneshot` reply.
2. The actor selects a command or event. It reads no external device or file.
3. The actor updates owned state or sends work to a worker task.
4. A worker sends its result as an event. The actor applies the event in a
   later turn.
5. The actor sends the reply. A status reader receives an immutable snapshot.

## 4. State model

The actor owns these state groups:

| State | Contents |
|---|---|
| Cards | Stable card ID, resolved index, role, display flag, `allow_inference`, reserve, and enabled state. |
| Readings | Per-card total, used, source, attribution, sample sequence, timestamp, and unavailable code. |
| Ledgers | Per-card booked GiB, in-flight GiB, reserve, reading, sequence, and epoch. |
| Slots | Category slot, occupant job, placement, and pending waiters. |
| Jobs | Job ID, model, placement, state machine, per-card bookings, waiters, custody ticket, and admission path. |
| Pending | Waiters by slot and target card, model, and placement request. |
| Epoch | One monotonic actor counter for card-map and scheduler resets. |
| Fit cache | Cache keyed by model identity, model-file fingerprint, placement/card set (active device set for split), arguments hash, and tool version. |

Use a stable card identity. Use the UUID first and the PCI bus ID second. The
actor uses the PCI bus ID as a diagnostic when NVML enumeration changes. Do
not use a bare CUDA ordinal as permanent identity. Resolve the card map at boot
and log it.

The actor uses one of two placement variants:

- `One(CardId)`: one card. v1.7.2 admits only this variant.
- `Split(shares)`: explicit card-to-share map. v1.8.0 admits this variant only
  for tested engines.
- A pinned UUID or resolved index maps to `One(CardId)`.
- A list maps to `Split(shares)` only in v1.8.0.

Auto placement never creates `Split`. The harness treats a split set as
explicit shares, not as an allowed set. A list means explicit shares, not a
list of candidates.

Each card ledger carries these fields:

| Field | Meaning |
|---|---|
| `card_id` | Stable card identity. |
| `reserve_gib` | Per-card reserve from config or the global fallback. |
| `allow_inference` | Placement gate for the card. |
| `booked_gib` | Sum of admitted bookings on the card, including in-flight bookings. |
| `in_flight_gib` | Bookings on the card that the witness does not show yet. |
| `used_gib` | Fresh observed used GiB from the witness. It includes display memory and foreign holders. |
| `sample_seq` | Sequence of the last applied sample for the card. |
| `epoch` | Actor epoch of the last applied reading. |
| `reading_source` | NVML, `nvidia-smi`, or ledger-only mode. |
| `unavailable` | Error code when the card is unreadable. |

The actor computes the victim credit as a plan-time term for the target card
and does not store it in the ledger. The Fit cache holds projections only. The
actor never persists a Fit figure to disk. For a split placement, the actor
uses the active device set as the placement/card set. The actor invalidates a
Fit cache entry when the model-file fingerprint, placement/card set, tool
version, or arguments hash changes. The actor invalidates all Fit cache entries
when the card-map epoch resets.

## 5. Admission per card

Admission computes one available figure for each target card:

```text
available = total - reserve - used + same_card_victim_credit - in_flight
```

The actor uses these terms:

- `total`: card total GiB.
- `reserve`: card reserve GiB. The actor treats it as a safety margin, not a
  second baseline.
- `used`: fresh observed used GiB from the witness.
- `same_card_victim_credit`: credit from victims on the target card only.
- `in_flight`: bookings on the target card that the witness does not show yet.

Admission rules:

- Never sum free VRAM across cards. The actor treats an aggregate free figure as
  a summary only. Admission never uses it as truth.
- Victim planning targets each card. A victim on card A frees nothing on card B.
- Same-slot credit comes from the replaced resident on the target card only. A
  resident on another card supplies no credit.
- A split admission requires every card share to fit. The actor treats split
  admission as all-or-nothing. The actor books every share or books none.
- A display card uses its own reserve. The reserve covers desktop growth after
  admission.
- The actor treats `role` as advisory for selection and display. The actor uses
  `allow_inference` as the placement gate. A card with
  `allow_inference: false` must not admit a model.
- Auto placement must not choose a display card unless `allow_inference` is
  true.
- A refusal must name the card and the numbers: need, available, reserve, used,
  in-flight, victim credit, and blockers. A split refusal names the failing
  card and its deficit.
- The actor must refuse rather than overcommit. The actor treats the witness as
  budget truth.

## 6. Placement and auto placement

- The actor alone assigns placement. The actor resolves the row placement
  against the enabled card pool and the card map. Adapters render only the
  selected card.
- The harness policy-filters engine profiles and `extra_args`. They cannot
  override the actor placement decision. The harness refuses a device pin that
  policy does not allow.
- Explicit pinning maps `gpu: uuid:GPU-...` or a resolved index to
  `One(CardId)`. The actor requires an enabled pinned card that passes
  `allow_inference` and fits admission. An unknown, disabled, or display-only
  pin refuses with the card and the reason. A pin never falls back to auto
  placement.
- The harness treats a list binding as a split set. The harness preserves list
  order because engines can expose device order. v1.7.2 refuses a list binding.
  v1.8.0 accepts a list binding only for tested engines.
- A model row with `gpu: auto` maps to `One(CardId)`. Auto placement never
  creates `Split`.
- The actor considers a card eligible when the card has enabled state, has
  `allow_inference: true`, has a fresh reading, and fits the need after reserve
  and in-flight bookings.
- The actor uses the enabled pool as the candidate set. The actor visits each
  eligible card once per admission attempt. It does not search outside the pool.
  It does not retry another card after admission commits.
- The actor uses a deterministic tie-break:
  1. Prefer a card whose total matches the configured total within tolerance.
  2. Prefer a card with no display output.
  3. Prefer the card with the largest total.
  4. Break remaining ties by UUID, then resolved NVML index. The actor treats
     the PCI bus ID as diagnostic only.
- The actor never migrates a serving model to another card. The actor fixes
  placement at admission. A placement change requires an unload and a new load
  command.
- If no card fits, the actor refuses with per-card deficits. It does not fall
  back to aggregate free memory.

## 7. Witness and sample handling

- The card sampler can batch readings for several cards in one event. The
  actor applies one batch in one turn.
- Each batch carries the actor epoch and a per-card sequence. The actor rejects
  a whole batch when the epoch is stale. Whole-batch rejection changes no state.
- The actor validates sequence per card. It applies fresh cards in the batch. It
  drops stale cards. State changes only for fresh cards. A stale card does not
  block fresh cards. The actor records the dropped card IDs and sequences.
- Admission requires a fresh sample for the target card. The actor defines fresh
  as the current epoch, a timestamp within the witness TTL of 2 seconds, and no
  unavailable code.
- The actor treats a card as unreadable when NVML and `nvidia-smi` both fail, or
  when inventory cannot resolve the card. Admission fails closed for that card.
  Auto placement treats the card as ineligible. The refusal names the card and
  the unavailable code.
- The actor never uses a stale reading as admission truth. Only no-GPU mode can
  use the ledger-only witness. A dead witness on real hardware fails closed.

## 8. Backpressure and failure

- The actor bounds the command mailbox. A full mailbox applies backpressure to
  the sender. The actor must not drop a command silently.
- The actor bounds the event mailbox. The sampler coalesces pending samples to
  the newest reading per card. The sampler must not coalesce or drop runtime
  lifecycle events, such as readiness, release proof, and exit. A producer
  waits for capacity when the mailbox is full.
- The actor drains a bounded batch from each mailbox on each loop. It alternates
  between the mailboxes so neither mailbox starves. Commands stay FIFO within
  the command mailbox. Runtime lifecycle events stay FIFO within the event
  mailbox. Cancellation and unload remain in the command mailbox. Runtime
  lifecycle events remain in the event mailbox. The actor does not reorder
  commands by request type. The actor adds no request priority classes. The
  actor must not drain one mailbox forever.
- A supervisor watches the actor task. On actor exit or panic, the supervisor
  marks scheduler health down. The supervisor cancels worker tasks and closes
  both mailboxes.
- Pending waiters receive a scheduler-down error. A command that waits on a
  `oneshot` reply receives the same error.
- The actor-down snapshot marks live jobs as `Failed` or `Reap`. After actor
  death, no worker starts a new engine process.
- No other task takes scheduler state. Recovery requires a harness restart.
  Restart reconciles custody records and port claims before it admits new work.
- Status readers receive the actor-down snapshot. The snapshot reports
  unavailable scheduler state. It does not present stale state as current.
- The actor handles cancellation cooperatively. The actor records
  `CancelRequested`. The runtime completes the current step and cleans up owned
  processes. The actor terminalizes a job only after release proof for every
  card. The custody record stays with the job until cleanup completes. A split
  job releases every card before it terminalizes.
- The actor owns state without a shared mutable lock. The actor must not hold a
  lock across an await. Workers hold no scheduler lock. API handlers await only
  the `oneshot` reply.
- A worker reports a failure as an event. The actor moves the job to `Failed` or
  `Reap`. The actor must not leave a job serving after a failed release.

## 9. Alternatives and trade-offs

### 9.1 One actor versus per-card actors with a coordinator

One actor:

- Pros: one serialization point, simple invariants, one epoch, and no cross-card
  lock order. Atomic split admission completes in one actor turn.
- Cons: one loop serializes all card admission. A high sample rate or a large
  card set can make mailbox latency a bottleneck.

Per-card actors with a coordinator:

- Pros: per-card state stays local, and card work can run in parallel.
- Cons: cross-card admission and split need a two-phase protocol or a shared
  lock. The coordinator can become a second writer. Rollback and deadlock risk
  grows. Cross-actor epochs need extra rules.

Recommendation: use one actor for v1.7.2. Revisit per-card actors if profiling
shows the actor loop is a bottleneck or if split needs independent per-card
progress. A coordinator must not become a second writer.

### 9.2 Mutex or RwLock

- A shared `Mutex` or `RwLock` gives in-place access, but it introduces locks
  across awaits, lock order, and inconsistent snapshots.
- An `RwLock` reader can observe a partial state unless the actor adds a
  generation check.
- Multiple writers break the single-writer rule. The actor model avoids this
  risk.

Recommendation: do not use a shared mutable lock for scheduler state. Use
bounded message passing and immutable snapshots.

### 9.3 Event sourcing

- Event sourcing treats an append-only event log as truth and rebuilds state by
  replay. It gives audit and recovery benefits.
- It also adds log growth, compaction, replay latency, duplicate delivery, and
  snapshot management. The scheduler needs current truth, not replay.
- Channel events and immutable snapshots cover the same observation needs with
  less state.

Recommendation: do not use event sourcing for the scheduler in v1.7.2 or
v1.8.0. Keep events as notifications and keep the actor state as truth.

## 10. Release mapping

| Release | Placement | Admission | UI | Split |
|---|---|---|---|---|
| v1.7.1 shipped | One card | GPU inventory, automatic and manual selection, child pinning, one witness, and one ledger | One VRAM bar | No |
| v1.7.2 MVP shipped | `One(CardId)` | Per-card witness and ledger, pinning, one-card auto, per-card reserves | Per-card bars | No |
| v1.8.0 approved target | `One(CardId)` or `Split(shares)` | Atomic split reservation in the same actor, arbitrary enabled card set, auto candidate policy, all-or-nothing | Full card UI | Explicit for tested engines only |

- The shipped v1.7.2 MVP uses the actor for per-card ledgers, pinning, one-card
  auto placement, and per-card UI. It refuses split.
- v1.8.0 adds explicit split bindings, per-card shares, an arbitrary enabled
  card set, and auto placement with the candidate policy in section 6. The actor
  books every share in one turn or books none. Release settles per card and
  terminalizes together. An untested engine split refuses.
- Shipped v1.7.1 includes GPU inventory, automatic one-card selection, manual
  selection, child-process pinning, and the Ninfer device pin. It remains
  single-card. Shipped v1.7.2 adds the one-card pool; v1.8.0's full split model
  has not shipped.

## 11. Glossary

| Term | Meaning |
|---|---|
| Actor | The single task that owns mutable scheduler state and handles messages. |
| Card ID | Stable card identity: UUID first, PCI bus ID second (diagnostic). |
| Ledger | Per-card record of booked and in-flight GiB and its reading. |
| Witness | Live measured GPU memory source for a card. |
| Snapshot | Immutable copy of scheduler state for a reader. |
| Fit probe | Engine calculator that projects model VRAM before spawn. |
| Split | Placement that reserves one model on multiple cards with explicit shares. |
| Epoch | Actor counter for card-map and scheduler resets. |
| Sequence | Monotonic counter for samples from one card. |
| Custody | Harness record of the processes and spawn tickets a job owns. |

## 12. References

These references explain the external rationale. They do not define project
policy.

- Martin Thompson, "Single Writer Principle":
  [mechanical-sympathy blog](https://mechanical-sympathy.blogspot.com/2011/09/single-writer-principle.html)
- Tokio, "Shared state":
  [tokio.rs](https://tokio.rs/tokio/tutorial/shared-state)
- Tokio, "Channels":
  [tokio.rs](https://tokio.rs/tokio/tutorial/channels)
- Tokio `mpsc` docs:
  [docs.rs](https://docs.rs/tokio/latest/tokio/sync/mpsc/index.html)
- Tokio `oneshot` docs:
  [docs.rs](https://docs.rs/tokio/latest/tokio/sync/oneshot/index.html)
- Actor model:
  [Wikipedia](https://en.wikipedia.org/wiki/Actor_model)
