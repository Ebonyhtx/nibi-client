# nibi-session-projection

Pure, framework-agnostic projection helpers transforming NIBI protocol messages, timeline metadata, tool lifecycle payloads, interactions, and usage metrics into UI/task stream shapes.

Invariants:

- Pure TypeScript with only `shared` types/utilities (`requires: ["shared"]`); never imports Node APIs, services, or React state.
- Preserves option flags (`includePdfKind`, `respectTimelineOnlyPolicy`, `includeActiveRunFields`, `includePlanInSchema`, `deduplicateMaterializedInput`) so both `services` task-service adapters and `ui` continuous session projectors share a single implementation without behavioral drift.
- Consumers import via `@nibi/shared/nibi-session-projection` (`index.ts`) or `contract.ts`.
