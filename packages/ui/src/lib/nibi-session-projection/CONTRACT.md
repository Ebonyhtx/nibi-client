# ui-nibi-session-projection

UI-side continuous session and snapshot projector built on top of `@nibi/shared/nibi-session-projection`.

Invariants:

- Pure transformation rules (`fromNibiGoal`, attachment recovery, tool/interaction mapping, token/retry normalization) live strictly in `@nibi/shared/nibi-session-projection` and are never duplicated here.
- `packages/ui/src/lib/nibiSessionProjection.ts` serves solely as a backwards-compatible re-export barrel for all public symbols.
- Cold-start snapshot projection and live event projection are two halves of one migration bridge and must stay consistent: they share `NibiSessionEventProjectionState` (including its tool projection memory), so a mapping change on one side has to be mirrored on the other.
- Compaction diagnostics and streaming preview sampling log metadata/lengths only—never raw user prompt content.
