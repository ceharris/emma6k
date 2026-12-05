# Project memory index

One line per memory file in this directory. See CLAUDE.md's "Agent memory" section for how to use and maintain it.

## Current work
- [emma6k rename](emma6k-rename.md) — merged in #661: naming rule, what kept the emma65 name, old tag prefixes, moved-checkout steps (per-user memory pointer, `cargo clean`); both hosts moved (2026-11-26)
- [Multi-CPU effort](multi-cpu-effort.md) — RESUME HERE: step 1 complete (#664–668); step 2 plan in plan/multi-cpu-step2-mc6809-plan.md; step 2 complete (Units 1–6, #670–676; const-TRACE perf lesson); exit device + CamelForth BYE merged #677 (requests only on writes, passive devices); mutation pass merged #678; step 3 (debugger) plan merged #682 (plan/multi-cpu-step3-debugger-plan.md, open decisions all as recommended), Unit 1 merged #683, Unit 2 merged #684, Unit 3 (the 6809 session) merged #685 (what each built is noted there; emma09::Config has no `cpu` alias, issue #686), Unit 4 (shared assembler, generic driver too — user's choice) merged #687, Unit 5 (6809 assembler ported from the user's ca69, tested with ca69's golden tables — user's choice; ca69-following deviations accepted) merged #689, Unit 6 (Assembler panel, family dispatch + per-CPU placeholder) merged #690, Unit 7 (cross-CPU checks: trace and register snapshot reset on reload, 6809 panel tests) merged #691 — step 3 complete; follow-up issues #692 (6309), #693–695 (assembler), #696 (U stack); 6809 speedups (inline `Bus::read`, lock-free stop check) merged #697, +12–20% 6809, +14% 6502 minimal, plus a single `finish_cycle` call site in the 6502's `step` (−1.7% instructions per cycle); CamelForth build needs GForth 0.7.3, not the snap; MC6850 TX-IRQ bug (#673) fixed in #680; cross-crate #[inline] trap
- [VIA exclusive protocol](via-exclusive-protocol.md) — #699 plan in plan/via-exclusive-protocol-plan.md (4 units; Unit 1 codec merged #701, Unit 2 session merged #702, Unit 3 merged #703, Unit 4 wiki in review; external-clock follow-up issue not yet filed; keep `poll_transports` inline-small); pipe-only, SR access waits for the reply (100 ms timeout); #700 is the existing SR timing bug
- [emma09 mutation testing](emma09-mutation-testing.md) — ran 2026-11-28: 178 missed → 86, all equivalent (`|`→`^` on disjoint bits); no CPU bugs; set TMPDIR on disk (tmpfs /tmp)
- [macOS port effort](macos-port-effort.md) — plan/macos-port-plan.md (#663); Unit 1 (SDL2 use-pkgconfig, cfg the 4 window_for_events clones, commit macOS-schema.json, install.md macOS) exact steps; run on the Mac; ask priority vs multi-CPU
- [Open issues](open-issues.md) — #646 epic (ask before closing) + follow-ons #656–659; frontend test coverage #559/#560; #667 unmapped writes are silent; #704 pipe shutdown logged as error

## Workflow
- [Git workflow](git-workflow.md) — branch → verify → commit → PR with UAT steps + `Closes #n` → wait for human review; memory with no PR to ride in goes straight to main (commit + push, no PR); "prepare memory" means memory only
- [Multi-unit plan workflow](multi-unit-plan-workflow.md) — one branch+PR per unit, stop after each; check up front that each unit compiles on its own
- [Branch from origin/main](branch-from-origin-main.md) — unpushed local-main commits get swept into squash merges
- [No worktrees](no-worktrees.md) — plain `git checkout -b` in the main checkout; worktrees broke the user's UAT
- [Git uses SSH](git-push-via-ssh.md) — origin is SSH on both hosts; push normally, no HTTPS credential workarounds
- [GitHub bodies: no hard wrap](github-body-no-hard-wrap.md) — one line per paragraph in issue/PR bodies and comments
- [CI path filters are deliberate](ci-path-filters-deliberate.md) — debugger/SDL jobs skip src/- and core/-only changes on purpose (expensive); verify locally, don't propose widening
- [CI clippy denies warnings](ci-clippy-deny-warnings.md) — any clippy warning fails CI; run CI's exact `-D warnings` commands before pushing
- [Headless emulator runs](headless-emulator-runs.md) — use a ROM that ends itself (STP; 6809 SYNC masked); never trace a run that needs a signal to stop (filled /tmp twice; wrappers show as `emma6k`)
- [Sudo via script](sudo-via-script.md) — no passwordless sudo; write a script for the user to run
- [Debug the CI image locally](debug-ci-image-locally.md) — build/run .github/docker/ci locally instead of push-and-wait
- [Check action Node runtime](check-action-node-runtime.md) — verify `runs.using` in action.yml before pinning an action version

## Debugger GUI
- [GUI UAT is the user's](gui-uat-is-the-users.md) — never launch or drive the app unless the current message asks
- [GUI automation quirks](debugger-gui-automation-quirks.md) — `cargo tauri dev` launch workaround; screenshots vs GTK menu grabs
- [Diagnose GUI bugs with evidence](diagnose-gui-bugs-with-evidence.md) — instrument and ask for precise descriptions; don't iterate on theories
- [Escalate unconverging GUI repro](escalate-unconverging-gui-repro.md) — after 2–3 fruitless live rounds, re-read the code or bring in a stronger-model reviewer
- [Hand-styled controls](debugger-hand-styled-controls.md) — no native popups (select, datalist); datalist hung the WebKitGTK app
- [Tauri new-window capabilities](tauri-new-window-capabilities.md) — new windows need tauri.conf.json AND capabilities entries, or events vanish

## Code and design
- [Pipe transport outbound capacity](pipe-transport-outbound-capacity.md) — sends are all-or-nothing; size for bursts or retry gated on has_outbound_capacity
- [SDL2_gfx color byte order](sdl2-gfx-color-byte-order.md) — DrawRenderer colors need a native-order u32 (gfx_color), not a Color
- [Consumer-side device logging](consumer-side-device-logging.md) — logging decisions live in DeviceEvent consumers, not devices or the Bus
- [deny_unknown_fields on attributes](deny-unknown-fields-device-attributes.md) — every device *Attributes struct gets it
- [Avoid side-effect caveats](avoid-side-effect-caveats.md) — a design needing a caveat is a cue to drop the capability
- [macOS + Linux portability](macos-linux-portability.md) — Linux primary; no macOS CI, Linux CI cross-checks emma65 for darwin; Intel-only local builds; port progress in macos-port-effort; keep F-keys
- [Clock bench baselines](clock-bench-baseline.md) — per host: Linux Ryzen ~41/~106 MHz top speed after step 1 (pre-refactor ~36/~87), macOS i9 ~26/~50 MHz pre-refactor; 6809 ~125 MHz (Unit 3 loop), ~138 MHz / 119.9 instr per cycle CamelForth idle; 6809 CamelForth idle/busy probe recipe (2026-11-28: 119.5/76.9 instr per cycle); re-bracket the sweep and A/B against same-day main; layout swings ±4%, use perf instructions-per-emulated-cycle to tell

## Docs
- [plan/ frozen, doc/ current](plan-frozen-doc-current.md) — never retrofit superseded plan docs; always keep the wiki current
- [Wiki is user-facing](wiki-user-facing-writing.md) — no Rust internals, paths or issue numbers outside For Contributors; check facts against source
