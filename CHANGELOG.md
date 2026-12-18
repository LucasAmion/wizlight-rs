# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.3] — 2026-12-18

### Added

- CLI `wizlight watch`: log cold-boot/reconnect `firstBeat` events in both human
  and `--json` output (debounced across the ~30 s / 5 s boot burst), and
  immediately refresh push registration (or re-subscribe if the bulb moved IPs
  over DHCP, pairing `addr.ip()` with the control port rather than the ephemeral
  `firstBeat` source port) so `syncPilot` resumes without waiting for the 20 s
  keepalive.

### Changed

- Updated dependency lockfile (`tokio`, `anyhow`, `clap`, `clap_complete`).

## [0.1.2] — 2026-12-16

### Added

- Optional `auto-broadcast` library feature (enabled automatically by `cli`):
  exposes `wizlight::local_broadcast_targets()` and
  `Discovery::with_local_broadcasts()` to derive per-subnet broadcast addresses
  from viable local IPv4 network interfaces via `if-addrs`.
- Optional `test-util` library feature: exposes the hardware-faithful
  in-process UDP bulb emulator (`wizlight::mock::{MockBulb, MockBulbBuilder,
  Personality}`) with zero additional runtime dependencies so downstream crates
  can write integration tests without duplicating mock UDP servers.

## [0.1.1] — 2026-11-24

### Added

- CLI `--stream` global flag: prints discovered bulbs and dispatches `--all`
  fan-out actions as each distinct bulb answers in arrival order rather than
  waiting for the full `--wait` window. Guards against acting twice if a bulb
  changes address mid-scan, uses fixed-width MAC (12) and IP (15) columns for
  human `discover` rows, and emits one envelope per bulb as NDJSON under
  `--json`.
- CLI `--expect N` global flag: stops `discover` and `--all` scans as soon as
  `N` distinct bulbs have answered (falling back to the full `--wait` window
  otherwise), keeping the buffered output shape unchanged.

### Changed

- Buffered `discover` now sorts results by MAC, matching buffered `--all`
  commands so output stays diffable between runs.

## [0.1.0] — 2026-11-24

First stable release of `wizlight` — both the async Rust library (`default-features = false`)
and the `wizlight` CLI binary.

All four distribution channels (`cargo install wizlight`, shell/PowerShell
installers, Homebrew via `LucasAmion/tap/wizlight`, and raw prebuilt archives
including statically linked Linux musl binaries on Alpine and AlmaLinux 9) were
verified on clean environments against `0.1.0-rc.1`.

### Highlights

- **Reliable UDP transport & discovery**: `Bulb` request/response handle with
  measured pacing and retry policy, plus streaming MAC-deduplicated UDP
  broadcast `Discovery`.
- **Typed protocol surface**: validated write newtypes (`Channel`, `Dimming`,
  `Kelvin`, `Speed`, `Ratio`, `Devices`, `SceneId`, `PulseDelta`), mutual
  exclusion in `PilotBuilder`, `Bulb::pulse`, config queries (`SystemConfig`,
  `ModelConfig`, `UserConfig`, `Power`), `BulbType` / `Features` / `KelvinRange`
  model parsing, and the 39-scene hardware-measured `Scene` table plus user
  slots `256..=265`.
- **Real-time streaming & push updates**: capacity-one newest-frame-coalescing
  `Bulb::stream()` defaulting to the measured 5 Hz (200 ms) zero-skip optical
  ceiling, and a shared `:38900` `PushManager` with per-MAC `syncPilot` /
  `firstBeat` subscriptions, 20 s keepalive renewal and post-discovery refresh.
- **Full `wizlight` CLI** (`cli` feature, default on): `discover`, `status`,
  `info`, `scenes`, `on`, `off`, `toggle`, `set`, `pulse`, `watch`, `bench`,
  and `completions`, with IP or MAC targeting, `--all` fan-out, `--json`
  output on every command, and automatic multi-subnet broadcast detection.
- **Documentation & protocol reference**: `#![deny(missing_docs)]`, 33
  doc-tests, runnable examples, and `docs/WIZ_PROTOCOL.md` distinguishing
  measured hardware behaviour from inherited ranges.

### Changed since `0.1.0-rc.1`

- Switched `README.md` library and install examples to stable `0.1` /
  `releases/latest/download/...` / plain `cargo install wizlight`.
- Set `publish-prereleases = false` in `dist-workspace.toml` so future
  prereleases do not move the Homebrew formula off stable releases.

## [0.1.0-rc.1] — 2026-11-24

Release candidate for `0.1.0`, cut to verify every distribution path —
crates.io, Homebrew, shell/PowerShell installers, raw archives and non-Ubuntu
Linux — before tagging the stable release.

### Added

- `Eq` derives on `SystemConfig`, `ModelConfig` and `UserConfig`, matching the
  rest of the protocol types.
- `TryFrom` conversions for `Dimming`, `Speed`, `Kelvin`, `Ratio`, `Devices`
  and `PulseDelta`, matching `SceneId`.
- Inline snapshot coverage for human and `--json` CLI output across every
  command, plus mock-bulb fidelity tests aligned with recorded hardware
  captures (`reset`, bare `speed` on `sceneId: 0`, channel byte truncation and
  out-of-range `dimming`).
- CI, crates.io, docs.rs and MIT license badges in `README.md`.

### Changed

- Updated macOS ARM64 release runner to `macos-15` following GitHub's
  retirement of `macos-14`.
- Refreshed README capabilities section and updated dependency lockfile.

### Fixed

- Swapped `"coldest"` / `"warmest"` descriptions on `KelvinRange::min` and
  `KelvinRange::max` (lower Kelvin is warmer; higher Kelvin is cooler).
- Removed stale pre-implementation scaffold notes from CLI rustdoc comments.

## [0.1.0-beta.1] — 2026-11-10

The beta where the public API is frozen following the R1 hardware rate spike and
`pulse` protocol characterisation. The streaming rate default moves from an
unverified 20 Hz placeholder to the measured 5 Hz zero-skip optical ceiling on
hardware.

### Added

- `pulse` method across the crate and CLI: `Bulb::pulse`, `PulseDelta`,
  `PulseParams`, `PULSE_SCENE_ID = 248`, `Pilot::effect`, `Pilot::is_pulsing`,
  and `wizlight pulse <target|--all> --delta <N> --duration <MS>` (with `--json`).
  Measured on `ESP25_SHRGB_01` fw 1.38.0 to execute transient fades (50–300 ms
  half-cycle) bypassing the ~300 ms `setPilot` cross-fade ramp.
- `wizlight bench`: repeatable `setPilot` / `setState` rate sweep, packet-to-photon
  latency probe and interpolation probe with per-step RTT/jitter/drop statistics,
  stderr sync markers for high-frame-rate camera timing, pre-bench state
  restoration, `--rates`, `--mode <auto|rgb|dimming|set-state>`, and
  `--pulse-durations`.
- CLI broadcast auto-detection derives one target per viable local IPv4 subnet,
  including multi-homed hosts. Loopback, down, link-local and point-to-point
  interfaces are excluded; repeatable `--broadcast` flags remain an explicit
  override.
- Complete local-protocol documentation (`docs/WIZ_PROTOCOL.md`), including
  measured versus inherited behavior, 120 fps optical benchmark results, and
  `pulse` characterisation.
- Runnable discovery and five-channel colour examples, plus additional doc-tests
  for the main configuration, transport, CLI and value-type APIs.
- Shell completion generation for Bash, Zsh, Fish, PowerShell and Elvish, with
  completion files attached to releases and scene-name suggestions where the
  shell generator supports them.

### Changed

- Default streaming interval (`DEFAULT_STREAM_INTERVAL` in `src/stream.rs`)
  changed from 50 ms (20 Hz placeholder) to 200 ms (5 Hz), matching the
  physically measured zero-skip optical ceiling.
- CLI help now starts with the common discovery and control commands, gives
  examples for `on`, `set`, `pulse` and `bench`, and keeps every command and
  flag documented.

## [0.1.0-alpha.4] — 2026-09-08

The alpha where the library surface needed by WiZzard became complete. Live
producers can write without back-pressure, and callers can receive state changes
without polling. The CLI can also address the cold and warm white emitters that
the library already exposed.

### Added

- `Bulb::stream()` and `BulbStream`: fire-and-forget `setPilot` updates behind a
  capacity-one rate limiter. A producer never waits for the network; the newest
  pending frame replaces stale ones, and sent/coalesced/dropped counters make
  that visible. Shutdown flushes the final frame. The 20 Hz default is explicitly
  provisional until the hardware rate spike measures it.
- `PushManager` and `PushSubscription`: one shared UDP listener on `:38900`, with
  bounded per-MAC `syncPilot` and `firstBeat` streams, per-target source-IP
  selection, 20-second registration renewal and awaitable cancellation. A port
  owned by another process returns the typed `PushUnavailable::PortInUse`, so a
  caller can fall back to polling.
- `PushManager::refresh()`, for immediately restoring every active subscription
  after a discovery scan. Measured on both bulbs: discovery's `register: false`
  clears an existing push target even though it came from another socket.
- CLI `--cold` and `--warm`, separately addressing the two white emitters and
  composing with `--rgb` / `--hsv`. A white emitter can also be sent alone, which
  is a white-only write rather than an addition to the colour already showing.

### Fixed

- Raw channel writes now reject an all-zero group before the wire. The bulb
  silently discards all five zeroes, then may acknowledge another field in the
  request as though the colour had worked.
- The mock bulb now matches the measured channel behavior: `r`/`g`/`b`/`c`/`w`
  are one replacing instruction, omitted channels go dark, and values outside a
  byte are truncated rather than range-checked.
- A streaming writer and a reliable reader can share one bulb socket without a
  `setPilot` acknowledgement being mistaken for the reply being awaited.

### Known gaps

- `watch` and `bench` remain CLI stubs. Their library foundations now exist, but
  rendering push deltas and the repeatable rate/latency diagnostic are separate
  work.
- The 20 Hz stream limit is a working value, not the result of the R1 spike.
- The CLI still does not derive every subnet broadcast address automatically or
  report discovery results as they arrive.

## [0.1.0-alpha.3] — 2026-08-26

The alpha that changes how the CLI is installed rather than what it does: there
is no library or protocol change here. Getting `wizlight` no longer requires a
Rust toolchain and a from-source build.

### Added

- **Prebuilt binaries on every release**, for macOS (Apple Silicon and Intel),
  Linux (x86-64 and arm64) and Windows (x86-64), alongside a `curl | sh`
  installer, a PowerShell installer and a Homebrew formula. Installing no longer
  needs a Rust toolchain and a from-source build.
- The Linux binaries are statically linked against **musl**, so they carry no
  glibc floor. A gnu build on the CI image would have required glibc 2.35,
  excluding RHEL 9 and derivatives, Debian 11, Ubuntu 20.04 and Alpine.

### Changed

- `release.yml` is now generated by [`dist`](https://opensource.axo.dev/cargo-dist/)
  from `dist-workspace.toml`, rather than hand-written. Publishing to crates.io
  and the pre-release test gate moved into `publish-crates.yml` and `verify.yml`,
  which it calls; CI checks the generated workflow is current.

## [0.1.0-alpha.2] — 2026-08-25

The alpha where the CLI stopped being a scaffold. Every everyday command
works; `watch` and `bench` wait on the push listener and the streaming write
path. The library gained the typed pilot surface, model parsing and the scene
table.

### Added

- **CLI: the everyday command surface.** `discover`, `status`, `info`, `on`,
  `off`, `toggle`, `set` and `scenes`, each honouring `--json` and `--all`.
- **CLI: `<target>` is an IP address or a MAC.** A MAC is resolved by a scan
  that stops as soon as that bulb answers — about 100 ms on the hardware here —
  rather than running the full window. The MAC is the form worth using: DHCP
  moves a bulb's address without warning, and it is the only stable identity the
  protocol exposes. `98:77:d5:23:0f:0a`, `9877D5230F0A` and `9877d5230f0a` are
  one bulb, and an address may carry a port.
- **CLI: `--all`** replaces the target and fans out to every bulb a scan finds,
  concurrently. One bulb failing never aborts the others: it is reported next to
  them, and its presence is what makes the exit code non-zero.
- **CLI: a documented `--json` contract.** One envelope for both outcomes —
  `ok`, `command`, `target`, then `result` on success or `error` on failure.
  Under `--all`, `result` is a list of per-bulb objects carrying the same `ok`.
- **CLI: exit codes `3` and `4`** — nothing answered to the target that was
  named, and a bulb that was found and then stopped answering. Separate because
  they call for different reactions: re-scan, or retry.
- **CLI: `--wait`**, how long a scan lasts, defaulting to the measured
  `DEFAULT_WAIT`. Both durations accept fractions and reject negatives at parse
  time.
- CLI: colour can be given as `--rgb`, `--hsv`, `--kelvin` or `--scene`,
  mutually exclusive at parse time rather than at run time. HSV is converted
  client-side because the protocol has none; its `V` scales the colour channels
  and is not the bulb's own `dimming`, which stays `--brightness`.
- CLI: `--scene` takes an id or a name, matched ignoring case and punctuation,
  and checked twice — against the ids the hardware will actually play, and
  against the class of the bulb in front of it.
- CLI: asking a bulb for something it has no hardware for fails naming its
  class. The bulb will not refuse it: measured, it answers `success` for
  parameters it has nothing to apply to, so without the check the CLI would
  report success for a command that did nothing. It costs a `bulb_type()` round
  trip before any write that asks for colour.
- `Scene`, `Category` and `Adjustable`: the scene table — 40 light modes with
  ids, names, per-class availability, the colour temperature the white ones run
  at, and per scene whether `speed` and `dimming` do anything. `Scene::all` is a
  `const`, so a scene picker needs no bulb; `Scene::for_class`,
  `BulbType::scenes` and `Bulb::scenes` narrow it to what a given class, module
  or device can play.
- `Scene::animates` and `Adjustable::speed` answer **different** questions.
  Wake up, Bedtime, Candlelight and Alarm all animate and take no `speed`: their
  rate is set in the WiZ app, not on the wire. Hide a rate control on the
  second; decide whether a scene is "moving" with the first.
- `Scene::from_name` matches leniently — case, spaces and punctuation are all
  ignored, so `Deep dive`, `deep-dive` and `DEEPDIVE` are one scene, and the
  spellings used by `pywizlight`, openHAB and Adafruit all resolve.
- `SceneId::user_slot` addresses the ten custom light modes saved from the WiZ
  app, and `SceneId::as_user_slot` recognises one.
- `Pilot::scene` names the scene a bulb reports playing, where the table knows
  the id.
- Typed pilot surface: `PilotBuilder`, validated newtypes (`Channel`, `Dimming`,
  `Kelvin`, `Speed`, `Ratio`, `SceneId`, `Devices`), and `Pilot` /
  `Success` result types.
- Typed config results: `SystemConfig`, `ModelConfig`, `UserConfig`, `Power`.
- `Bulb` methods for `get_pilot`, `set_pilot`, `set_state`, `get_system_config`,
  `get_model_config`, `get_user_config`, `get_power`, `reboot`, `reset`, and a
  `kelvin_range` helper that falls back from `getModelConfig` to `getUserConfig`
  on older firmware.
- CLI: `--version` / `-V`. There was none at all — an installed binary could
  not report which version it was.
- CLI: `-v`/`-vv`/`-vvv` set the log level, overridable by `RUST_LOG`. Logs go
  to stderr and are coloured only when stderr is a terminal, `NO_COLOR` is
  unset, and `--json` was not given.
- CLI: `--json` renders errors as JSON as well as results.

### Changed

- **`SceneId::new` is fallible**, and checks the id against what the bulb will
  actually *play* rather than against what it accepts. Those differ, and
  silently: `37` is accepted and sets a 2200 K colour temperature instead of a
  scene, and `42..=248` are accepted and clamped to `41`. Both answer `success`,
  so both are refused here with a message saying what they really do.
  `TryFrom<u16>` replaces `From<u16>`. `SceneId::scene` returns an `Option`,
  because a user slot has no table entry. `0` — "no scene, colour is active" —
  stays expressible where it occurs, on the read side, where `Pilot::scene_id`
  is a plain `u16`.
- **`speed` is refused where it can do nothing**: alongside `r`/`g`/`b`/`c`/`w`
  or `temp`, which stop any scene, and alongside a scene whose rate cannot be
  set. On its own it is still allowed, and retunes whatever scene is already
  running — measured, and the way the WiZ app does it. A user slot is allowed a
  `speed` too, since a custom mode may well be a dynamic one.
- CLI: results go to stdout and everything else to stderr, so redirecting
  stdout yields data or nothing at all. A failure used to print a payload to
  stdout *and* an `anyhow` line to stderr, which meant `--json` emitted valid
  JSON followed by prose on another stream.
- CLI: a bare `wizlight` is a usage error (exit 2) rather than a success that
  happens to print help. `main` returns an `ExitCode` so the code and the
  rendered message are decided in one place.
- CLI: `--timeout` now means how long to wait for **each** reply before
  retrying, and it is honoured. Three attempts of two seconds, rather than the
  library's 500 ms: that default is measured at close range, and the same bulb
  further off has a round trip past a second.
- CLI: `--broadcast` takes an address with the port optional, and repeats — one
  per subnet is what a multi-homed host needs. It is also how the test suite
  aims a scan at a mock bulb on loopback instead of at whatever network the
  machine is on.
- CLI: **`-h` and `--help` no longer print the same thing.** That held only
  while every flag fitted on one line; `--broadcast` needs a second paragraph
  about the multi-homed case, and telling only the long form is what the two
  lengths are for. Neither leaks rustdoc, and both list every subcommand.

### Fixed

- CLI: `wizlight --help` opened with "Global CLI flags shared across all
  commands.", the Rust doc comment on the arg struct, while `-h` showed the
  real description. clap promotes a doc comment to the long description unless
  told not to.
- CLI: `tracing-subscriber` was a dependency of the `cli` feature but nothing
  used it, and `-v`/`--verbose` was parsed and discarded.
- CLI: `color_disabled` was written, exported and never called, so
  `tracing-subscriber` wrote ANSI escapes into pipes and log files.

### Measured against hardware

Every parameter range below was swept to its edges on two `ESP25_SHRGB_01`
bulbs running firmware 1.38.0, which agreed on all of it. Three of the values
inherited from `pywizlight` turned out to be wrong.

- `Kelvin` accepts `1000..=12000`, was `1000..=10000`. The crate was refusing
  temperatures the bulb takes.
- `Dimming` still enforces `1..=100`, but that is a **client-side policy, not a
  wire bound**: the bulb accepts every `u8` and silently clamps. The previous
  claim that `0` is "out of range on the wire" was wrong.
- `SceneId` docs claimed custom slots at `256..=265` and Rhythm at `1000`. Both
  were refused, and only Rhythm stayed refused: the slots work as soon as a
  custom mode is saved into one. A write is accepted for `1..=248`, but only
  `1..=41` does anything — see the scene table below.
- `Speed` `10..=200`, `Ratio` `0..=100` and `Devices` `1..=3` were all correct,
  and are no longer marked unverified. `3` working on a single-head bulb where
  `2` does not is the evidence for `3` meaning "every head".
- `getPilot` addresses heads **zero-based** while replies tag them one-based,
  confirming `Devices` must not be reused for reads.
- Key order inside `params` makes no difference, which is what justifies not
  enabling `serde_json/preserve_order`.
- `success: false` could not be provoked by any means tried; every failure is
  an `error` envelope. Handling it remains defensive against an unobserved case.
- A running scene is **undisturbed by `dimming`-only traffic**: 138 packets over
  15 s at 9.2/s, all acknowledged, none lost, the animation smooth throughout and
  the scene and its speed intact afterwards. Brightness can be modulated
  underneath a scene, at least to 10 Hz — except on the three scenes that ignore
  `dimming` entirely.
- **`setState` turns an off bulb on**, exactly as `setPilot` does. Confirmed
  again while testing the CLI, on the same firmware. `set` exists because the
  method does; it carries no promise of leaving the power state alone, and its
  help text does not imply one.
- **A fan-out costs the full scan window.** Ten `--all` runs took 5.1–5.2 s
  each, of which about 0.1 s was the two bulbs answering. Nothing tells us the
  last bulb has replied, so `--wait` is the only lever. Reporting bulbs as they
  arrive is the fix, and the library already supports it —
  [`Discovery::stream`] does exactly that; the CLI is what buffers.
- **The `moduleName` is all the identity the protocol offers.** There is no
  user-facing name anywhere in `getSystemConfig`: the friendly name lives in the
  vendor's cloud account, not on the bulb. `discover` lists model and firmware
  because that is what exists.

### Notes on the pilot surface

- Colour, colour temperature and scene are **mutually exclusive, and a builder
  that sets two of them fails** in `set_pilot` / `set_state` / `params` rather
  than silently keeping the last one. A caller that sets both has a bug, and a
  bulb that receives both has no defined behaviour.
- Only requests carry the validated newtypes. Results carry plain integers,
  because a bulb may report a value it would refuse to be sent — `dimming: 0`
  on an off bulb — and a validating parse would turn that into an error.
- `Channel` construction is infallible, so it does not return a `Result` that can
  never be `Err`. `SceneId` was too, and is not any more: see above.
- `reboot` **does not work on the measured hardware**: it is refused with
  `-32600 Invalid Request` in every spelling of `params`, and the bulb keeps
  running. Not `-32601`, so the firmware knows the method and declines it. The
  method is kept for models that may implement it, and now returns
  `Error::Device` there rather than pretending to succeed — the mock bulb was
  previously inventing a `{"success": true}` no hardware has ever sent.
  `reset` is untested and assumed to match.
- `reboot` and `reset` stay fire-and-forget for *silence*: a device that really
  did reboot has an obvious reason not to answer, so a timeout is success while
  an explicit refusal is not.
- `set_pilot` / `set_state` return `()` and raise `Error::Device` if the bulb
  acknowledges with `success: false`, rather than handing back an ack that is
  easy to ignore.

### Where the scene table comes from

**Measured.** Every id was written to an `ESP25_SHRGB_01` on fw 1.38.0 and read
back, and the WiZ app was then walked through mode by mode with `getPilot`
polled throughout, so the vendor's own software supplied the names and the
grouping. What that found contradicts every published source somewhere.

The bulb makes the behaviour observable by reporting only the parameters the
running scene uses — `speed` if and only if its rate can be set, `dimming` if
and only if its brightness can be. So `Adjustable` is watched rather than
transcribed, and it corrects [WiZ's own light-mode table][light-modes] twice:
that table claims an adjustable speed for **Cozy** and **Candlelight** and
neither reports one, Cozy having been confirmed by eye to hold still. It also
flags only Night light as undimmable, where **Wake up** and **Alarm** ignore
`dimming` as well.

- **The scene space is `1..=41`, not `1..=248`.** Ids `42..=248` are accepted
  and clamped to `41`. An earlier pass here recorded only accept/refuse, never
  read the state back, and so concluded the bulb takes ~200 ids that name
  nothing. It does not. Of those, `1..=36` and `38..=40` are worth sending;
  `37` and `41` are not, for different reasons.
- **`38` and `39` are real scenes no source lists** — static whites at 3500 K
  and 5000 K, named here and nowhere else: **Soft white** and **Crisp white**,
  descriptions of where each was measured to sit rather than names WiZ uses.
  Both reach full brightness, checked against their own colour temperatures.
- **`41` is a scene the crate refuses to send.** It plays a white of roughly
  6200 K — placed by comparison against a reference bulb — but at `dimming: 100`
  it emits about a *third* of what every other white does. It obeys `dimming`
  below that ceiling, so the parameter is not ignored; the scale is a different
  one, and a caller asking for full brightness quietly gets a third of it, with
  no way to recover the rest. `SceneId::new(41)` fails and points at
  `temp: 6200`. It is still explained on the read side, because `42..=248` are
  all clamped onto it.
- **`37` is not a scene.** It is accepted and sets a 2200 K colour temperature,
  reporting `sceneId: 0`.
- **The user slots work.** An earlier measurement found `256` refused and
  concluded this firmware has no user slots. The slot was empty: saving a custom
  mode in the app makes its id writable, and saving a second — never played —
  made `257` work while `258..=265` stayed refused. `pywizlight` was right, for
  writing as well as reading. `1000` (Rhythm) is still refused, and appears to
  have stopped being a `sceneId` at all.
- **Per-class availability is the one part still unverified**, since only colour
  hardware was on hand. It is WiZ's table for `1..=33` and `pywizlight`'s for
  `34..=36` and `40`; the two agree exactly on tunable white and disagree on
  dimmable white, where WiZ also lists Cool white, Golden white and Diwali. WiZ
  is followed, though its own prose contradicts its own table.

### Deliberately not included

**RGB ↔ RGB+CW conversion.** `pywizlight`'s trapezoid was ported here, validated
against 361 values recorded from it, and then measured against raw RGB on two
`ESP25_SHRGB_01`. It renders a near-white better and ties or loses everywhere
else, and below saturation 0.5 it keeps a single primary and lets the white
supply the rest — so some colours, a pale pink among them, are unreachable
through it at any setting.

Rather than ship an algorithm we would not recommend, and freeze it in the
public API under semver, the crate stays a protocol client: send `r`/`g`/`b`
with `PilotBuilder::rgb`, or all five channels with `rgbww`, and decide how to
mix a colour in the layer that knows what the colour is for. The port, the
golden table and the measurements are kept in the workspace repo.

### Known gaps

- No rate-limited streaming write path, and no `syncPilot` push listener. The
  two CLI commands that need them — `watch` and `bench` — still exit 1 saying
  so.
- `getPilot` per-head reads are not implemented. `devices` uses a one-based
  convention for writes and a zero-based one for reads, and only the former is
  modelled.
- **Discovery does not derive the broadcast address from local interfaces.** The
  all-subnets default reaches every bulb on the directly attached network, which
  is where this has been tested; a host on several networks needs `--broadcast`
  once per subnet.
- **Discovery reports arrivals, never departures.** A bulb is announced when it
  answers and never withdrawn, and "gone" is indistinguishable from "missed
  several broadcasts", which this hardware does routinely. Anything tracking
  presence needs to infer it from failed writes.
- The CLI buffers a scan rather than printing bulbs as they answer, so every
  `discover` and every `--all` costs the full `--wait`.

[`Discovery::stream`]: https://docs.rs/wizlight/latest/wizlight/struct.Discovery.html#method.stream

## [0.1.0-alpha.1] — 2026-08-14

First published version. It is an alpha in the literal sense: the protocol
surface is a third built, the CLI is a stub, and every public item may still be
renamed. It is on crates.io so that the release workflow, trusted publishing and
the docs.rs build are proven on something disposable rather than on `0.1.0`.

Cargo does not resolve prereleases from an ordinary requirement, so this version
is only reachable by asking for `0.1.0-alpha.1` exactly.

### Added

- Crate skeleton: package metadata, MSRV 1.85 and the `cli` feature layout.
- `Bulb` and `Bulb::request()`: the reliable request/response path, with paced
  datagrams, retries and reply matching.
- `Request` / `Response` / `DeviceError`: the protocol envelope, parsed so that
  unknown fields are ignored.
- `Error`, a typed error for each way an exchange can fail, and `RetryPolicy`,
  which configures how hard `request()` tries.
- `Discovery`: bulbs are found by repeated UDP broadcast and reported as they
  answer, deduplicated by MAC.

### Known gaps

- No typed `getPilot` / `setPilot`; requests are built from raw method names.
- No bulb model parsing, scene tables or RGB ↔ RGB+CW conversion.
- No streaming path and no `syncPilot` push listener.
- The `wizlight` binary installs and runs, but has no commands and exits with an
  error explaining that.

[light-modes]: https://docs.pro.wizconnected.com/#light-modes
[Unreleased]: https://github.com/LucasAmion/wizlight-rs/compare/v0.1.3...HEAD
[0.1.3]: https://github.com/LucasAmion/wizlight-rs/releases/tag/v0.1.3
[0.1.2]: https://github.com/LucasAmion/wizlight-rs/releases/tag/v0.1.2
[0.1.1]: https://github.com/LucasAmion/wizlight-rs/releases/tag/v0.1.1
[0.1.0]: https://github.com/LucasAmion/wizlight-rs/releases/tag/v0.1.0
[0.1.0-rc.1]: https://github.com/LucasAmion/wizlight-rs/releases/tag/v0.1.0-rc.1
[0.1.0-beta.1]: https://github.com/LucasAmion/wizlight-rs/releases/tag/v0.1.0-beta.1
[0.1.0-alpha.4]: https://github.com/LucasAmion/wizlight-rs/releases/tag/v0.1.0-alpha.4
[0.1.0-alpha.3]: https://github.com/LucasAmion/wizlight-rs/releases/tag/v0.1.0-alpha.3
[0.1.0-alpha.2]: https://github.com/LucasAmion/wizlight-rs/releases/tag/v0.1.0-alpha.2
[0.1.0-alpha.1]: https://github.com/LucasAmion/wizlight-rs/releases/tag/v0.1.0-alpha.1
