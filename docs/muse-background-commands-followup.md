# Muse background commands in interactive chats

Implemented. This note records the behavior that replaced the former
per-turn host limitation; the design summary lives in
[Muse](muse.md#persistent-chat-hosts-and-background-activity).

## Behavior

- An interactive Muse chat that has launched a host keeps it alive
  across turns. A command Muse backgrounds during a turn keeps
  running while the chat stays open; its completion can start an
  automatic Muse turn on the same session, and that turn's completed
  final answer is imported live into the transcript as a
  **Muse background update** after the transcript write is durable.
- Closing the chat, exiting Forgra, `/fresh`, session replacement,
  or a required posture/workspace change stops the host. With active
  background work the confirmation names it and states that
  detaching Muse cancels managed commands. Work cancelled that way
  may need to be re-run; the session resumes later under the same
  rules as any other chat.
- A prompt submitted while an automatic turn is visibly active is
  steered into that turn with `turn/steer` and recorded once as a
  read-only steered-prompt note. Clean rejection queues it as the
  next normal prompt. Uncertain delivery blocks later prompts until
  you explicitly retry or discard it; history can later prove
  acceptance through the recorded command identity.
- Stop interrupts an active automatic turn. With only detached
  commands remaining, Stop asks before stopping the host. Neither
  revocation, recovery, a new prompt, nor a posture check interrupts
  automatic work on its own. Any replacement that would stop active
  work asks first; declining leaves the host and your prompt
  untouched.

## Limits that remain

- Background work does not survive host replacement, chat close,
  Forgra exit, `/fresh`, or a posture change. Run long-lived work
  outside Muse when it must outlive the chat.
- A background provider request whose submission outcome is
  uncertain is never resent automatically; resolve it explicitly
  (reconnect and answer, cancel the interrupted turn, or `/fresh`).
- Workflow steps, Ask, probes, and discovery still use ephemeral
  hosts that close after each step and import no background replies.
