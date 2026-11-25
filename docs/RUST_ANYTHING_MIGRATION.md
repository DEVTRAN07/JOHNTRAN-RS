# Rust Anything migration workflow

## Purpose

Use [rust-anything](https://github.com/erkamyaman/rust-anything) as a migration
analyzer and behavior-verification tool for JOHNTRAN-JS. It does not translate
JavaScript into Rust automatically: Rust code is still written and reviewed in this
repository.

The pinned audit version is `4.1.0`. The GitHub Actions workflow
`.github/workflows/rust-anything-audit.yml` runs on relevant pushes to `main`
and can also be started manually. Its JSON analysis report is uploaded as a
14-day workflow artifact.

## Safe boundaries

- Work directly on `main`; do not create a second bot or a parallel runtime.
- Keep the existing Node/Zalo runtime as the compatibility shell while individual
  logic units move to Rust.
- Do not port or replace `vendor/zalo-client` as part of the first migration
  passes. It is third-party code and is excluded from the migration scan by
  the root `.ignore` file.
- Keep current Zalo card construction and Canvas rendering unchanged. A future
  renderer change requires image-output parity tests on supported platforms.
- Do not run whole-app recording against a real Zalo account, production
  Supabase project, or real group. Recording executes the original code and may
  repeat side effects.

## Existing Rust destinations

Prefer extending the production Rust workspace under `native/` rather than
keeping duplicate bridge crates for the same domain:

| Existing crate | Responsibility |
| --- | --- |
| `native/command-core-rs` | Pure command parsing and command-domain rules |
| `native/game-core-rs` | Game state machines and game rules |
| `native/domain-core-rs` | Shared domain, storage schema and policy logic |
| `native/sticker-rs` | Sticker-related pure processing |
| `native/zalo-wire-rs` | Existing Zalo payload crypto/decompression boundary |

The actual JS Zalo client, authentication, WebSocket lifecycle, message dispatch
and message sending remain behind the existing JS integration until each behavior
has an isolated contract and safe replay fixture. `canvas-rs` is not a reason to
change the active Canvas renderer.

## First migrated unit from the audit

The first app-owned unit ported using this workflow is \`core/commands/audit.js\`.
Its deterministic configuration checks now execute in
\`native/command-core-rs\` through one batched N-API operation:

- nested dotted-path lookup;
- missing-value and optional-requirement classification;
- legacy defaults for category, description, role and usage;
- ready/blocked report aggregation.

The JavaScript file remains the public adapter and retains a guarded fallback for
installations where the native addon has not yet been built. The command result
shape, locale-based sorting and the Zalo-facing command/card layer are unchanged.
Rust unit tests, Node parity tests and a CI smoke test cover the single-command,
batch and summary paths.

## Command migration batch

The command-facing migration now includes these Rust-owned domain operations in
\`native/command-core-rs\`:

| Command area | Rust-owned logic | Remaining JavaScript boundary |
| --- | --- | --- |
| \`/audit\` | nested config lookup, required/optional checks, ready/blocked summary | reads the loaded command registry |
| \`/id\` | group/self/mention result selection, reply text, phone lookup result decision | Zalo group info, \`findUser\`, card/message sending |
| \`/getlink\` | media priority, link kind, response composition | optional HTTP HEAD and Zalo message sending |
| media-reply shared parser | quote attachment parsing, URL extraction, WebP, sticker/GIF classification | passing the SDK quote object into Rust |
| 22 dedicated Anti toggles | group/admin validation decisions, bot-role gate, AI-key gate, status and persisted state patch | Zalo role lookup, storage write, existing Canvas notice |

The shared media parser is used by \`/getlink\`, \`/getvd\`, \`/getvoice\`, and the
sticker command flow. The Anti feature commands all use the single Rust planner
through \`src/application/moderation/antiToggle.js\`; their configuration metadata
and external effects remain compatible with the existing plugins.

This is a partial command migration, not a claim that all command handlers are
already Rust. Media download/FFmpeg work, profile lookup, Zalo API calls,
Canvas rendering, music providers, moderation event side effects, and many
other command workflows still need separate domain ports and replay tests.

## Migration loop

1. Read the `rust-anything analyze` report and classify each unit by ownership,
   readiness, dependency direction, bridgeability and test coverage.
2. Profile only a representative, isolated workload. The existing
   `scripts/benchmark-hotpath.js` is a synthetic in-process benchmark; it does
   not include Zalo network/API wait time and must not be presented as a
   measurement of end-to-end command latency.
3. Choose one pure, well-tested unit. Prefer logic that can be moved in batches
   rather than paying an N-API transition for every tiny operation.
4. Capture behavior using unit tests and controlled fixtures. Use
   `record --from-tests` only when the test command is isolated and safe.
5. Implement the Rust logic in the matching existing `native/*-rs` crate;
   keep the JavaScript adapter's public behavior stable.
6. Require the original-vs-Rust diff, fuzz tests, Rust tests, Node regression
   tests and benchmark to pass before switching production traffic to Rust.
   Keep an immediate fallback to the original implementation until the gate is
   green.
7. Update the port map and repeat for the next unit. Do not lift the application
   front door or remove Node/Zalo integration during incremental migration.

## Run the audit locally

Install the pinned CLI:

```sh
npm install --global rust-anything@4.1.0
rust-anything --version
```

From the repository root:

```sh
rust-anything analyze . --whole-app --json > rust-anything-analysis.json
```

The audit is static analysis only. It does not record or execute Zalo events,
send messages, change database rows, activate Rust ports, or alter production
behavior. Review the generated map before choosing the next unit to port.
