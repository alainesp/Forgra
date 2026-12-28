# Muse background commands follow-up

Investigation plan (no code yet). Forgra's per-turn `muse serve` host exits when a turn ends, and
Muse cancels the session's managed background commands at host exit. Chat continuation tolerates
the resulting late tool tail (see [Chat continuation after background activity](muse.md#chat-continuation-after-background-activity)),
but the backgrounded work itself is lost. This note records the evidence and the options for a
separate `/plan` decision. No behavior below is implemented.

## Evidence

From the interactive chat `54ff6d75` (Hash_Suite) journal and session log:

- The saved turn started `python test_samples.py --all --backend gpu …` as a Muse-managed
  background shell, then answered a steer. Forgra saved the reply at cursor
  `…:340` and closed the per-turn host's stdin.
- The host exit is recorded as `stdin_closed` in `serve-exit.jsonl`.
- Muse then queued an automatic `background_task_overdue` reminder run
  (`inbox_item_queued source=background_task_overdue`), started and cancelled it, and cancelled
  the backgrounded GPU task itself ("cancelled by runtime client"). The saved turn's `toolCall`
  item gained late `item/updated` events and a truncated `visibleOutput` (full text retained
  behind `outputRef`).
- The session-start intake records `background_tasks: keep`, yet the host exit still cancelled
  the managed shells. The `keep` setting does not survive this shutdown path in the observed
  release.

## Options

### (a) Persistent per-chat Muse host owned by the TUI between turns

Keep one `muse serve` host per open chat alive between turns so managed background commands and
automatic follow-ups are not cancelled at turn end.

Trade-offs: largest change. Needs host lifecycle ownership by the TUI (start, idle retention,
eviction, shutdown drain on tab close and app exit), handoff when the TUI exits or restarts
(a new host must reattach without duplicating replies), and the repository rule of exactly one
`--disable-sandbox` host per launch — a long-lived host changes what "per launch" means and must
recheck grants before each submission rather than only at launch. Revocation semantics also
change: today revocation blocks new input at the next per-turn launch; a resident host must be
checked before every `turn/start`, `turn/steer` and provider answer. Memory and idle-connection
cost grows with the number of open chats.

### (b) End-of-turn warning or confirmation when tools are still backgrounded

When a saved turn completes with `toolCall` items still `inProgress`/backgrounded, warn in the
chat (or confirm before ending the turn) that the managed command will be cancelled when the
per-turn host exits.

Trade-offs: small and contained; uses evidence already present in the turn's items. It does not
keep the command alive — it only makes the loss explicit before it happens. Warning fatigue is a
risk if backgrounded tools are common; a non-blocking notice may be enough, but notices are easy
to miss for long-running GPU jobs. Confirmation could also block turns the model intended to
leave running.

### (c) Muse-side detach or survival mode for managed shells

Ask Muse for a supported way to detach a managed shell from the host (or a survival mode that
honors `background_tasks: keep` across host exit), then use it for backgrounded commands.

Trade-offs: cleanest semantics if it exists, but it is upstream behavior Forgra cannot assume.
Needs an MSP capability check first: probe whether the negotiated schema advertises any
detach/survival capability or session option, and confirm live behavior in a disposable session
before designing around it. If unsupported, this option collapses to (a) or (b).

### (d) Prompt-level guidance tweak

Steer the model (system prompt or turn instructions) to wait for its own long-running checks in
the foreground instead of backgrounding them, so nothing it depends on is cancelled at turn end.

Trade-offs: cheapest to ship and reduces the common case (the model backgrounding its own test
run, as in the incident). It is guidance, not a guarantee: models may still background commands,
and users who explicitly ask for background work still lose it. It also cannot stop Muse's
automatic `background_task_overdue` follow-up run from being created and cancelled at host exit,
though continuation already tolerates that silently.

## Recommended next step

Start with (c)'s capability probe because its result decides the shape: if Muse offers a
detach/survival mode, plan around it; if not, combine (d) as the immediate mitigation with (b)
as the explicit signal, and take (a) only if backgrounded work that must outlive a turn proves
to be a real user requirement. Open a separate `/plan` for whichever combination is chosen.

## Open questions for the plan

- Does the current MSP schema expose any capability or session option for surviving background
  commands, and does `background_tasks: keep` change behavior when the client drains output
  before closing stdin instead of closing immediately?
- For option (a): who owns the host when the TUI restarts mid-chat, how are duplicate replies
  prevented on reattach, and how does the one-host-per-launch `--disable-sandbox` rule apply to
  a host that outlives individual turns?
- For option (b): which item states count as "still backgrounded" (`inProgress` only, or also
  unknown/queued), and should the signal block, warn, or only annotate the transcript?
- For option (d): where does the guidance belong (global prompt catalog vs Muse chat preamble)
  so it reaches backgrounded runs without weakening foreground execution?
- Should the automatic `background_task_overdue` run itself be suppressed at host exit, or is
  silently reconciling its cancelled tail sufficient?
