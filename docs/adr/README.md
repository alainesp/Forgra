# Architecture Decision Records

Architecture decision records (ADRs) capture repository-wide structural decisions that are not
fully described by a single subsystem guide. The guides remain authoritative for user-visible
behavior; ADRs explain why owner and dependency boundaries have their current shape.

## Convention

- Name records `NNNN-short-kebab-case-title.md` with monotonically increasing four-digit numbers.
- Use one of `Proposed`, `Accepted`, `Superseded`, or `Rejected` as the status.
- Do not rewrite an accepted decision to change its meaning. Add a new ADR and link the records
  when a later decision supersedes it.
- Keep migration state in the record while work is in progress, then leave the completed slices as
  historical evidence.

## Index

| ADR | Status | Decision |
| --- | --- | --- |
| [0001](0001-strengthen-subsystem-boundaries.md) | Accepted · [five slices complete](0001-strengthen-subsystem-boundaries.md#migration-slices) | Strengthen subsystem boundaries by selectively moving misowned responsibilities |
