# GUI security model and trusted base

This document defines the GUI threat model, the GUI trusted base, and the
module boundaries of the display server's trusted core in `kosmo`. It
complements [Trusted core and execution](architecture.md#trusted-core-and-execution),
which specifies the display server's execution model, buffer sealing, and
component layout.

## Scope and boundary with krepi

The GUI security model supplements `krepi`'s kernel and system-level threat
model with display-server semantics and same-process tier boundaries. It does
not duplicate or change the meaning of `krepi`'s kernel and system rules.

The following properties remain defined and enforced by `krepi`, outside this
document:

- **Kernel isolation and capability control:** address-space and process
  isolation (where synchronous faults terminate only the owning process without
  terminating other processes), capability unforgeability, and immediate
  revocation semantics.
- **System information-flow boundaries:** kernel-mediated inter-process
  communication boundaries and the kernel's declared information-flow
  prerequisites (which are prerequisites for future confidentiality work, not
  confidentiality theorems).
- **Driver DMA confinement:** hardware DMA isolation rules for DMA-capable
  drivers.
- **System lifecycle and restricted-mode enforcement:** system-level
  restricted-mode state, execution and revocation rules enforced at service
  entry, signed boot and package/update verification, and update integrity
  boundaries (checksums are not authentication, and A/B boot selects only among
  pre-approved images).

### Out of scope and non-claims

- **Inherited system-level exclusions:** physical attacks and hardware
  tampering; side channels (frame rate, compositing timing, cache or TLB
  timing, power, and electromagnetic emanations); offline modification of boot
  or storage media; toolchain and supply-chain compromise; and denial of
  service beyond the declared budget and quota rules.
- **GUI-domain exclusions:** external camera photography of the screen; purely
  visual cognitive mimicry drawn entirely inside an application's own
  legitimate surface (users and proctors rely on the reserved trusted indicator
  area and the server-held verification key to identify true foreground
  ownership); and formal real-time availability bounds (stop-key responsiveness
  is a product and hardware-in-the-loop measurement requirement, not a proved
  availability theorem).
- **Confidentiality and global information flows:** no confidentiality or
  non-interference theorem is claimed before 1.0. The GUI security model adds
  no global information flows beyond the kernel's closed declared list.
  Clipboard clearing, screenshot authorization, and the trusted indicator are
  service-level authorization and integrity rules.

## Assets, adversaries, and trust boundaries

### Protected assets

1. **Focus and input-stream ownership:** which client session receives key and
   input events, including monotonic focus generations and synthetic key
   releases on focus loss.
2. **Client and system-layer pixel isolation:** isolation between client
   buffers, server private copies, and distinct surfaces so no client corrupts
   or reads another client's pixels.
3. **Foreground identity and trusted-path presentation:** authentic display of
   the reserved trusted indicator area, restricted-mode status, active capture
   indicator, and foreground ownership revealed by the verification key.
4. **Clipboard and cross-application transfer contents:** protection of copied
   data through focus and recent-input-serial gating and forced clearing across
   restricted-mode boundaries.
5. **Screen-pixel capture authorization:** control over screenshot or capture
   grants, expiry, substitution of uncapturable surfaces, and coupling between
   active capture and the visible capture indicator.
6. **Authorization and system dialog integrity:** protection of system dialogs
   and authorization prompts against occlusion, clickjacking, and spoofing.
7. **Stop and switch reachability:** product reliability of the stop-key path
   and server-drawn degradation controls when the graphical shell is
   unresponsive (not a formal security availability theorem).
8. **Server session and buffer quotas:** bounded per-client request and event
   queues, surface/buffer/byte quotas, and round-robin scheduling that prevent
   one client from starving others.

### Adversary classes

- **Untrusted GUI client applications:** unprivileged clients that may send
  malformed protocol frames, forged or stale handles and input serials, mutate
  or shrink shared buffers after commit, flood requests, or attempt out-of-bounds
  placement and occlusion.
- **Colluding client applications:** multiple untrusted clients cooperating to
  bypass focus, clipboard, session-identity, or capture restrictions.
- **Non-TCB services and server modules:** `kosmo-shell`, `kosmo-wm`,
  `kosmo-compositor`, future compatibility bridges, untrusted input-method or
  accessibility services, or disconnected/unresponsive peripheral services.
  These components may produce bad layouts, garbled frames, or stalls, but must
  not bypass tier A core rules.
- **Malicious content payloads:** crafted fonts, images, clipboard payloads, or
  worker-drawn content. Content carries no privilege and must never enter tier
  A parsing paths.
- **Adversaries not instantiated in the local 0.2 GUI domain:** network and
  companion adversaries (deferred until networking is present), offline media
  attackers, and toolchain or supply-chain attackers. Integrity of the display
  server binary and its build-time pre-rendered bitmap assets relies on signed
  boot and update images.

### Trust boundaries

1. **Clients <-> protocol entry and transport:** untrusted bytes and shared
   memory descriptors cross into `kosmo-proto` and the client transport layer
   (host transport or `krepi` shared-buffer IPC).
2. **Protocol entry, tier B, and tier C <-> tier A trusted core:** `kosmo-proto`,
   `kosmo-compositor`, the input pipeline, server backends, and `kosmo-wm`
   interact with tier A pure cores only through `&self` read-only queries and
   plain value messages routed by the outer layer; they never hold mutable
   references to core state.
3. **Graphical shell (`kosmo-shell`) <-> trusted core:** the shell runs in a
   separate process with the unique shell role and privileged shell extension,
   yet remains constrained by the trusted layer, reserved area, focus core, and
   reserved-key rules.
4. **Display server <-> `krepi` drivers, policy service, and supervisor:**
   - *Drivers, DMA trust, grants, and verification levels:* `krepi`'s display
     and input drivers arrive in `krepi 0.2`. Only DMA-programming drivers (the
     display driver and the xHCI host controller driver) enter `krepi`'s TCB,
     and solely for confining device DMA to buffers owned by that driver; their
     other behavior is treated as an untrusted service. Input class, I2C
     keyboard, and GPIO button drivers do not program DMA and are not in
     `krepi`'s TCB. Non-TCB services and drivers are contract-tested (level A1)
     in `krepi 0.2`; executable specifications for DMA drivers advance in
     `krepi 0.3`, and `krepi`'s EL0 TCB reaches level A2 in `krepi 0.6`. Input
     class, keyboard, and button drivers remain level A1 unless a later `krepi`
     decision elevates them. Exclusive input-service grants and dual-holder
     display-service grants are expressed by `krepi`'s root service manifest
     (advancing in `krepi 0.2`, level A2 in `krepi 0.6`), and re-grants across
     server restarts are carried out by the device services rather than by
     drivers.
   - *Stop-key emergency path:* long press of the reserved stop key is
     recognized by the input driver and routed directly to the root supervisor
     control endpoint. Whether the stop-key recognizer and its root-supervisor
     capability enter `krepi`'s TCB, as well as the long-press duration,
     emergency action, and whether press/release events still follow a long
     press, remain open `krepi`-side decisions. The GUI threat model therefore
     does not assume that input drivers are in `krepi`'s TCB, and end-to-end
     stop effectiveness is verified by hardware-in-the-loop testing rather than
     claimed as a proved safety property.
   - *Restricted-mode policy state and short codes:* restricted-mode state
     queries, change notifications, and policy summary short codes arrive in
     `krepi 0.6`; `krepi 0.2` provides only a default-allow policy checkpoint
     and supplies neither restricted-mode state nor notifications. On `krepi`
     0.2 through 0.5, or on host runs without a policy source, the display
     server feeds `Unknown` (fail-closed) into `kosmo-indicator` rather than
     drawing a normal indicator (any future constant default state requires an
     explicit `krepi` requirement update). Caller identity comes from
     authenticated endpoints, whereas the restricted-mode state subscription
     interface in `krepi 0.6` is level A1 (with the underlying policy state
     source at level A2); fail-closed indicator handling therefore protects
     against disconnect and restart, not against a dishonest state source
     (honest state reporting is an assumption borne by `krepi` TCB components
     from `krepi 0.6` onward). Policy short codes use only digits and
     hexadecimal characters, with exact formatting defined by `krepi 0.6`.
   - *Server epoch vs. device-service epoch:* the display server's instance
     epoch (at least 1, monotonically increasing across server restarts,
     supplied by the supervisor and compared for equality only by the server
     without incrementing) is distinct from a device service's epoch (which
     changes on holder handover without changing the server's epoch).
   - *Shared-buffer copy faults and scan-out unsafe code:* read-only
     shared-buffer grants and non-fatal read failure during `copy_rows` upon
     client revocation or death are `kosmo` requirements accepted by
     `krepi 0.2`, with mechanism details left to `krepi`. `kosmo` assumes only
     that a failed `copy_rows` returns an error value without crashing the
     server — never kernel delayed revocation, which would contradict immediate
     revocation. Scan-out write unsafe code and `copy_rows` in `krepi`'s
     integration currently sit outside `krepi`'s TCB and are flagged for
     re-review at `krepi 0.2` instantiation.
   - *Non-premises (not promised by `krepi`):* strict ordering between
     clipboard clearing and restricted-mode entry, dynamic role-revocation
     interfaces, and restricting mode-transition requests exclusively to
     trusted UI are not promised by `krepi` and would require future
     requirement updates if needed.
5. **Compatibility bridges <-> native protocol and neighboring applications:**
   when Linux compatibility arrives (0.8), each Linux application or security
   context runs behind its own unprivileged compatibility instance with no
   exposure of privileged extensions (capture, clipboard control, lock screen,
   or input methods).
6. **Document host region <-> computation/programming workers:** bounded canvas
   quotas and future cross-process embedding slot tokens isolate worker-drawn
   content from host application surfaces.

## Threat catalog

The catalog covers all 22 threats defined for `kosmo`'s GUI security model.
Entries marked as registered only describe defenses and tests to be activated
when the corresponding feature is introduced in a later release.

| # | Threat | Protected assets | Countermeasure components | Verification | Later-release scope |
| --- | --- | --- | --- | --- | --- |
| 1 | System UI spoofing: a malicious app draws a fake shell, restricted-mode indicator, or system dialog inside its own surface | Foreground identity and trusted path; dialog integrity | `kosmo-scene` (no non-trusted layer may intersect the reserved area); `kosmo-indicator` (pure trusted-state mapping); `kosmo-server` trusted presentation (last-pass top-layer blit); `kosmo-focus` (reserved verification key revealing true owner) | Contract positive/negative tests; pixel goldens; property tests; bounded exhaustive enumeration (0.2) | Device trusted presentation (0.4); restricted-mode indicator and formal model (0.5) |
| 2 | Keystroke eavesdropping: a background or unfocused client listens to keys delivered to another app | Focus and input-stream ownership | `kosmo-focus` (single focus holder, keys routed only to holder, synthetic releases and pressed-key clear on focus loss) | Contract positive/negative tests; bounded exhaustive frozen vectors (0.1/0.2) | Device input routing (0.4); focus formal model (0.5) |
| 3 | Focus stealing and stale-generation input hijacking: an app grabs focus during user input or consumes input under an old focus generation | Focus and input-stream ownership; foreground identity | `kosmo-focus` (focus changes only on user input, window policy, holder loss, or recent input generation; monotonic non-wrapping epoch and `FocusGen`); `kosmo-ui` (two-level composite focus generation dropping stale events) | Contract positive/negative tests; bounded exhaustive frozen vectors (0.2) | Device focus handling (0.4); focus formal model (0.5) |
| 4 | Clickjacking and occlusion: a transparent or out-of-bounds overlay or popup covers system dialogs or misleads input | Dialog integrity; foreground identity | `kosmo-scene` (five-layer stacking order, overlay/shell and popup anchor/parent bounds, trusted layer always topmost); `kosmo-wm` (role-based placement policy) | Contract positive/negative tests; generated-sequence property tests (0.2) | Device dialogs (0.4); stacking and formal model (0.5); pointer input (0.8 and post-1.0) |
| 5 | Reading another client's pixels: an unauthorized app captures the screen, reads composed output, silently records, or steals sensitive pixels | Screen-pixel capture authorization; pixel isolation; foreground identity | `kosmo-capture` (role and expiry checks, uncapturable surface substitution, active-capture indicator coupling, zero grantable roles in release builds); `kosmo-server` test-build-only capture harness; `kosmo-proto` reserved `Capture` slot returning `Unsupported` on `Bind` in 0.2 | Pure-core bounded exhaustive frozen vectors; release-build zero-role check; test-build substitution goldens and indicator on/off tests; reserved-slot `Unsupported` negative test (0.2) | Restricted-mode capture policy (0.5); capture protocol, consent dialog, portal, and formal model (0.8) |
| 6 | Clipboard sniffing and injection: a background app silently reads the clipboard, uses a stale input serial, or mutates data during transfer | Clipboard contents | `kosmo-clipboard` (only focused client with fresh input serial may set or read; bounded types and bytes charged to provider quota; eager immutable snapshot sealed on copy); `kosmo-server` clipboard mediator outer layer | Contract positive/negative tests; resource-boundary tests; bounded exhaustive frozen vectors; cross-client scripts (0.2) | Device clipboard (0.4); restricted-mode clipboard and formal model (0.5); compatibility clipboard (0.8); drag-and-drop (post-1.0) |
| 7 | Clipboard leakage across restricted-mode boundaries: data enters or leaves restricted mode through the clipboard | Clipboard contents; foreground identity | `kosmo-clipboard` (forced clear on both entry to and exit from restricted mode upon policy notification, independent of `kosmo-shell`) | Pure-core clear interface and bounded exhaustive enumeration (0.2); simulated policy-source tests (0.5) | Restricted-mode policy integration and formal model (0.5; live notifications in `krepi 0.6`) |
| 8 | Synthetic input injection: an ordinary client injects fake keystrokes or input events into another app | Focus and input-stream ownership | `kosmo-server` sessions and roles; device-port boundary (client protocol has no input-injection message; scripted input enters only through device-port test backends) | Protocol and role negative tests; review (0.1/0.2) | Device sessions and input (0.4); accessibility automation (post-1.0) |
| 9 | Identity spoofing and privilege self-elevation: a client claims a false identity or requests shell, capture, or other privileged roles | Foreground identity; capture authorization; dialog integrity | `kosmo-server` sessions and roles (identity solely from authenticated endpoint or host grant table; roles never self-elevated; shell role globally unique; privileged extension messages from apps rejected) | Contract positive/negative tests; credential-freshness bounded exhaustive tests (0.1/0.2) | Device registration and session identity (0.4) |
| 10 | Shared-buffer concurrent mutation or shrink/revocation (TOCTOU and SIGBUS): a client modifies or shrinks shared memory after commit to tear others or crash the server | Pixel isolation; quotas | `kosmo-surface` (buffer state machine); `kosmo-server-headless` and device integration `copy_rows` (word-by-word copy into private copies at latch before `Released`, never forming `&[u8]`, failed read closes session with `BufferFault`) | Contract positive/negative tests; bounded exhaustive frozen vectors (0.1); cross-process mapping-fault negative test (0.1) | Device shared-buffer integration (0.4); buffer/surface formal model (0.5) |
| 11 | Malformed protocol frame parsing: crafted bytes, out-of-bounds lengths, or corrupted sizes cause decoder panics or memory exhaustion | Pixel isolation; quotas | `kosmo-proto` (`#![forbid(unsafe_code)]`, zero-allocation bounded decoding, nesting limits, checked arithmetic); `kosmo-server` inbound validation | Oversized, truncated, and unknown-tag negative tests; deterministic fuzzing (10,000 and 1,000 cases, 0.1/0.2) | Protocol freeze (0.4) |
| 12 | Slowing or starving the server (within-quota DoS): message flooding, oversized buffer requests, or slow reading starves other clients | Quotas; stop/switch reachability | `kosmo-surface` and `kosmo-scene` quota accounting; `kosmo-server` bounded per-client queues, round-robin per-client request serving, overflow drops ordinary events with `Overflow` marker while keeping session alive, kill reclamation | Flooding negative tests (requests, commits, large messages); round-robin fairness property tests; kill-reclamation regressions (0.2) | Device load testing (0.4); full-load acceptance (0.5) |
| 13 | Malicious content crashing the server: crafted fonts, images, or worker drawing payloads crash the trusted core | Pixel isolation; foreground identity | Trusted core parses no fonts, images, or documents; trusted presentation blits build-time pre-rendered bitmaps only (no `kosmo-text` or `kosmo-render` dependency); bounded worker canvas quotas | Static layout dependency negative check (0.2); review | Inline images (later release); embedded widgets (0.8) |
| 14 | Stop key swallowed or shell freeze blocking stop: an app grabs the stop key or a frozen shell blocks stopping a runaway job | Stop/switch reachability; focus and input-stream ownership | `kosmo-focus` (intercepts reserved physical HID usages before key maps, ungrabbable, short press cancels foreground session); `kosmo-server` trusted presentation shell-freeze degradation; long press routed by input driver to root supervisor (input-driver TCB status open on `krepi` side) | Reserved-key ungrabbable negative test; shell-freeze fault-injection script (0.1/0.2); hardware-in-the-loop measurement (0.4 / `krepi 0.2`) | Device stop path and degradation (0.4); focus formal model (0.5) |
| 15 | Policy disconnect or restart causing fail-open indicator: unknown restricted status drawn as normal | Foreground identity | `kosmo-indicator` (`PolicyState::Unknown` always produces a non-normal fail-closed draw plan); `kosmo-server` queries policy state on restart before drawing and restores the reserved area ahead of apps (guards disconnect and restart; honest source assumed from `krepi 0.6`; 0.2–0.5 without policy source feeds `Unknown`) | Disconnected policy-stand-in fault injection; server kill/restart script; pure-core bounded exhaustive enumeration (0.2) | Restricted-mode indicator and formal model (0.5; live state channel in `krepi 0.6`) |
| 16 | Stale-epoch handle and event replay: after server restart a client submits old-instance handles or consumes leftover input | Focus and input-stream ownership; pixel isolation | `kosmo-focus` and `kosmo-surface` instance `epoch` equality check (monotonic non-zero value supplied by supervisor, server compares equality only without incrementing); `kosmo-client` drops stale-epoch events and rebuilds surfaces | Reconnection and epoch-consistency positive/negative tests; stale-epoch injection after server restart (0.2) | Device reconnection (0.4) |
| 17 | Same-process non-TCB fault spillover: a tier B compositor or tier C window policy defect corrupts input routing or trusted pixels | Focus and input-stream ownership; foreground identity | Narrow interface (tiers B and C hold read-only queries or value messages only, no mutable core reference); `kosmo-compositor` never writes the reserved area; trusted presentation overwrites last in each frame; honest fault-scope declaration | Static dependency-direction checks; `kosmo-wm` stand-in replacement tests; reserved-area property tests (0.1/0.2) | Server restart recovery (0.4) |
| 18 | Notification spoofing: an app sends fake system-update or status notifications to mislead users or steal focus | Foreground identity; dialog integrity | `kosmo-shell` (notifications rendered in the non-trusted shell layer with source attribution, forbidden from stealing focus, app notifications suppressed in restricted mode) | Non-focus-stealing notification and view-model scripts (0.1); review; simulated restricted-mode suppression tests (0.5) | Device notifications (0.4); restricted-mode suppression (0.5) |
| 19 | Cross-process embedding slot token forgery or replay: forging or replaying an embed token to hijack a host region or draw out of bounds | Pixel isolation; foreground identity; dialog integrity | `kosmo-proto` reserves the embedded-view slot in 0.2 with `Bind` returning `Unsupported`; when activated, trusted core validates token lifetime, generation, and transfer path, and the verification key identifies true ownership | Reserved-slot `Bind -> Unsupported` negative test (0.2); full token forgery/replay tests registered only | Cross-process embedding (later release) |
| 20 | Oversized or malicious cursor occlusion: a client sets an oversized cursor surface to cover other apps or system UI | Foreground identity; dialog integrity | No cursor protocol in 0.2; when activated, cursor surfaces copy immediately into server private memory, enforce a maximum cursor size, and clip against the trusted reserved area | Registered only (no cursor in 0.2); size-limit and reserved-area clipping negative tests on activation | Pointer and cursor support (0.8) |
| 21 | Compatibility bridge compromise and lateral movement: a Linux program exploits a Wayland compatibility bridge or Xwayland to affect other apps or reach privileged protocols | Input ownership; pixel isolation; clipboard; capture | Isolated compatibility instance per Linux app or security context running as an ordinary unprivileged client outside the trusted core, never exposing capture, data-control, lock-screen, or input-method protocols | Registered only (no compatibility bridge in 0.2); protocol fuzzing and two-app isolation negative tests on activation | Compatibility bridges and portals (0.8) |
| 22 | Privileged role abuse: a malicious input-method or accessibility service logs all keystrokes or injects forged actions | Input ownership; clipboard; dialog integrity | Privileged roles granted strictly by minimum-privilege system policy and revocable in restricted mode; no input-method or accessibility role granted in 0.2–0.4 | Registered only (no such roles in 0.2); role-grant and restricted-mode revocation negative tests on activation | Input-method role (0.5); accessibility services (post-1.0) |

## Trusted base and 0.2 trusted modules

### Separation from krepi's EL0 TCB and verification timeline

The GUI trusted base (tier A) contains only the display server's trusted core:
its layer D1 pure cores in `display/` and the tier A outer modules inside
`kosmo-server`.

- **Separate TCBs:** the GUI trusted base holds for GUI properties only and
  does not join `krepi`'s EL0 TCB. Because the display server writes pixels and
  never programs DMA, `krepi` treats it as an untrusted user-space service
  trusted only for GUI semantics.
- **Per-module verification levels:** across 0.1 through 0.4 (covering `krepi`
  0.2 through 0.5), the entire GUI trusted core is verified at level A1
  (contract tests, negative cases, and bounded exhaustive enumeration with
  frozen vectors; `kosmo-scene`'s bounded exhaustive enumeration is planned for
  0.5). Four pure-core state machines reach level A2 (executable Lean
  specifications) in 0.5: focus and input routing, surface/buffer lifecycle and
  view tree, trusted indicator, and clipboard mediator. Screenshot
  authorization (`kosmo-capture`) reaches level A2 in 0.8. Outer tier A modules
  of `kosmo-server` (such as sessions and roles and trusted presentation)
  remain level A1.
- **Cross-project external reference:** all Lean A2 specifications stay in
  `kosmo`'s own Lean project rather than entering `krepi`'s verification
  project. `kosmo` proposes listing its trusted core as an external reference
  object in `krepi 0.6`'s EL0 TCB executable-specification work — excluded from
  `krepi 0.6`'s object denominator, verification project, and EL0 proof gate,
  and referenced only in summaries and release statements to track the
  cross-project trust boundary and non-blocking receipt inputs (whether to
  adopt that category is decided when `krepi 0.6` is instantiated). Port glue
  between `kosmo`'s device ports and `krepi`'s drivers lives in `krepi`'s
  integration with levels assigned by `krepi`; cross-project composition
  theorems remain post-1.0 work.

### Non-TCB components

- **Protocol entry (level A1, not in TCB):** `kosmo-proto` (`display/proto`,
  layer D0, exported, provisional, `#![forbid(unsafe_code)]`, bounded decoding
  and fuzzing). Although `layout.toml` marks it `pure-core = true`, it is not
  part of the GUI trusted base.
- **Tier B (level A0, not in TCB):** `kosmo-compositor` (layer D2), the input
  pipeline module in `kosmo-server`, `kosmo-server-headless` (layer D3,
  containing the isolated `unsafe` module for read-only mapping and
  `copy_rows`), and `kosmo-server-host` (layer D3).
- **Tier C (level A0, not in TCB):** `kosmo-wm` (layer D2, depending only on
  `kosmo-types`). In 0.2, `kosmo-wm` stays in-process with `kosmo-server`
  behind the splittable `WindowPolicy` value-message boundary; moving it into
  `kosmo-shell` is deferred to a later review (0.4 shell-recovery work or
  later).
- **Graphical shell (level A0, not in TCB):** `kosmo-shell` (`desktop/shell`),
  running in its own process.

### 0.2 trusted module list (nine modules)

The first release (0.1) has five trusted modules, which remain unchanged.
Release 0.2 expands the GUI trusted base to nine modules by adding three new
layer D1 pure-core crates (`kosmo-clipboard`, `kosmo-indicator`, and
`kosmo-capture`) and listing `Trusted presentation` separately as a tier A
outer module of `kosmo-server` (keeping pixel blitting outside the pure
indicator core). The four new 0.2 entries are registered in `layout.toml` and
the component table as their crates and server modules land; the three layer D1
pure cores (`kosmo-clipboard`, `kosmo-indicator`, and `kosmo-capture`), the
outer clipboard mediator in `kosmo-server`, and `Trusted presentation` are
implemented and documented at level A1, while the test-build capture harness
remains default-off and non-release only.

| Module | Tier and location | Status and verification level (target) | Holds | Takes | Gives | Never |
| --- | --- | --- | --- | --- | --- | --- |
| Sessions and roles | Tier A, `kosmo-server` outer module | 0.1 baseline; level A1 (stays A1) | Per-session authenticated identity, role set, quota limits | Connections with identities, grant table, policy notifications, session closes | Role checks, `Welcome` interface list, child-object release on close | Trusts self-reported identity; allows role self-elevation; exposes input injection as a role |
| Lifecycle of buffers and surfaces | Tier A, `kosmo-surface` (layer D1 pure core) + `kosmo-server` copy entry | 0.1 baseline; level A1 (0.5 level A2) | Buffer table, surface role state, instance `epoch`, per-session surface/buffer/byte quotas | Create, commit, supersede, latch, copy complete/fault, destroy, session close | Exactly one `Released` per commit, quota rejections, violations (`BufferFault`) | Holds raw pointers or reads mapped pixels |
| View tree | Tier A, `kosmo-scene` (layer D1 pure core) | 0.1 baseline; level A1 (0.5 level A2) | Logical outputs, five-layer stacking order, reserved areas, placements, parent bounds | View creation/destruction, window-policy placements, output and reserved-area config | Read-only scene for compositing, hit tests, rejected placements | Decides layout policy; writes pixels |
| Focus and input routing | Tier A, `kosmo-focus` (layer D1 pure core) | 0.1 baseline; level A1 (0.5 level A2) | Focus holder, `FocusGen`, `epoch`, pressed keys, foreground session, reserved key table | Key events, raw input records (reserved keys only), policy focus decisions, holder loss, serial-stamped requests | `Enter`, `Leave`, synthetic releases, routed keys, stale rejections | Resolves key meanings; reads a clock |
| Server's part of global keys | Tier A, state in `kosmo-focus`, wiring in `kosmo-server` outer layer | 0.1 baseline; level A1 (state 0.5 level A2, wiring stays A1) | Reserved key table (stop, verification, switch), short-press state | Physical HID usages matching reserved keys before key maps | Foreground stop request, shell switch report, verification-key state | Recognizes reserved-key long press (belongs to `krepi` input driver); allows client grabs |
| Clipboard mediator | Tier A, `kosmo-clipboard` (`display/clipboard`, layer D1 pure core) + `kosmo-server` outer mediator | Implemented in 0.2; level A1 (0.5 level A2) | Sealed snapshot, type/version tags, provider byte quota, restricted-mode flag, pending-read count | Copy/paste requests, focus and fresh-serial checks, read completions, provider exit/revoke, restricted-mode entry/exit | Immutable sealed snapshot, denial codes, quota deltas, clear events | Pulls lazily from provider on paste; trusts background or stale serials; relies on shell to clear |
| Trusted indicator | Tier A, `kosmo-indicator` (`display/indicator`, layer D1 pure core) | Implemented in 0.2; level A1 (0.5 level A2) | `TrustedState` (policy state, active capture, foreground app ID, shell health, verification key, reserved rects) | Policy updates/disconnect, capture active flag, foreground change, shell health, verification key | Deterministic `IndicatorDrawPlan` (fixed slots and asset keys) | Holds pixel buffers or bitmaps; parses fonts or images; outputs normal on `Unknown` |
| Screenshot authorization | Tier A, `kosmo-capture` (`display/capture`, layer D1 pure core) + `kosmo-server` default-off non-release `test-capture` harness | Implemented in 0.2; level A1 (0.8 level A2; test-build outer harness default-off and non-release only) | Build profile (`Release`/`Test`), grants with `MonoTime` expiry, active captures, uncapturable surfaces | Grant/revoke, start/stop capture, `MonoTime` ticks, uncapturable flags, session close | Allow/deny decision, uncapturable substitution mask, capture-indicator boolean | Grants roles or exposes real capture in release builds; reads pixels |
| Trusted presentation | Tier A, `kosmo-server` outer module (listed separately) | Implemented in 0.2; level A1 (stays A1) | Read-only pre-rendered bitmap asset table, reserved-area damage flags | `IndicatorDrawPlan` from `kosmo-indicator`, composed output buffer | Last-pass software blit of pre-rendered bitmaps into reserved area | Depends on `kosmo-text` or `kosmo-render`; parses fonts/images; reads client data; uses hardware planes |

## Boundaries of the new tier A pure cores

All three new 0.2 pure cores obey
[Pure-core rules](architecture.md#pure-core-rules): each is a crate under
`display/` at layer D1 with `pure-core = true`, `export = false`,
`publish = false`, no `provisional` tag, no `same-layer` dependencies, zero
external dependencies, depending solely on `kosmo-types`, `#![no_std]` with
`alloc`, `#![forbid(unsafe_code)]`, no interior mutability, no clocks, no
randomness, no floating point, no hash containers, total step functions
(`step(&mut self, input) -> Outputs`) that never panic, read-only `&self`
queries, numbered feature requirements, and bounded exhaustive frozen vectors
(at most 2 MB each) for replay by future executable specifications.

### Clipboard mediator (`kosmo-clipboard`)

- **Crate and layer:** `kosmo-clipboard`, directory `display/clipboard`
  (`display/` layer D1, pure core, non-exported, non-provisional).
- **Delivery model (eager snapshot on copy):** when a client copies, the server
  immediately seals the bounded typed payload into an immutable snapshot. Paste
  reads that sealed snapshot synchronously without any bidirectional
  server-to-provider pull, pull timeout, or pull cancellation protocol. This
  keeps the state machine single-step and prevents copy-to-paste mutation races
  and data loss when the providing client exits before paste.
- **State:** current sealed snapshot (payload bytes, offered type tags,
  monotonic version tag, provider session key, byte size), restricted-mode
  flag, per-session clipboard quota accounting, per-session pending-read
  counts, and constructor-supplied bounds (`max_payload_bytes`, `max_types`,
  `max_type_len`, `max_pending_reads`, and `provider_quota_bytes`).
- **Inputs:** `SetSnapshot` (session, focused session, input serial, minimum
  fresh serial, types, payload), `ReadSnapshot` (session, focused session,
  input serial, minimum fresh serial, requested type, optional expected
  version), `CompleteRead`, `ProviderExit`, `ProviderRevoke`, and
  `RestrictedModeChanged`.
- **Outputs:** `SnapshotStored` (version, charged bytes), `SnapshotDelivered`
  (session, type, version, payload), `Denied` (`NotFocused`, `StaleInputSerial`,
  `PayloadTooLarge`, `EmptyTypes`, `TooManyTypes`, `TypeTagTooLong`,
  `InvalidTypeTag`, `DuplicateTypeTag`, `QuotaExceeded`, `VersionExhausted`,
  `PendingReadsExceeded`, `Empty`, `VersionMismatch`, `TypeNotOffered`,
  `NotProvider`, `NoPendingRead`), `QuotaDelta`, and `Cleared`.
- **Outer-layer side effects (`kosmo-server`):** protocol framing and dispatch,
  supplying current focus and fresh input serial from `kosmo-focus`, applying
  `QuotaDelta` in emitted order (refund before charge), forwarding
  `ProviderExit` on disconnect, forwarding `CompleteRead` exactly once per
  `SnapshotDelivered` (with an outer delivery timeout for stalled readers and
  outer generation isolation so pre-clear/pre-exit completions are never
  forwarded), keeping `&Clipboard` inside the trusted computing base (passing
  only `SnapshotMeta` to untrusted modules and disclosing offer metadata only
  to the currently focused session), and forwarding restricted-mode entry/exit
  notifications independently of `kosmo-shell` while discarding queued delivery
  buffers; see
  [trust boundary and outer-server obligations](features/display/clipboard.md#trust-boundary-and-outer-server-obligations).
- **Invariants:**
  1. *Focus and fresh-serial gating:* set and read succeed only when the caller
     is the focused session and carries an input serial at or above the minimum
     fresh serial; otherwise the request is denied with state unchanged.
  2. *Immutable snapshot survival:* once sealed, a snapshot is immutable;
     provider exit does not invalidate legitimate reads of an already sealed
     snapshot (explicit revocation clears it).
  3. *Bounded capacity and quota accounting:* payload bytes, type count, and
     pending reads never exceed constructor bounds; sealed bytes are charged to
     the provider quota and refunded accurately on overwrite or clear.
  4. *Restricted-mode boundary clearing:* every entry to or exit from
     restricted mode immediately clears the snapshot and pending reads and
     refunds quota. Copy and paste continue inside the new domain; cross-domain
     isolation between normal and restricted clients is enforced by the outer
     server through focus.
  5. *Monotonic versions and declared types:* snapshot versions increase
     monotonically, and reads return only types present in the snapshot's
     declared type set.
  6. *Determinism and totality:* identical input sequences yield identical
     outputs and quota changes, and no input sequence panics.
- **Stand-in interfaces:** plain-value input structs supplied by the outer
  layer or tests (focus/serial snapshot source, restricted-mode events, and
  quota bounds); the core holds no trait objects.
- **Outer-server operational boundaries (`kosmo-server`):**
  1. *Initial serial baseline (`min_fresh_serial == 0`):* a freshly started
     server initializes `clipboard_min_fresh_serial` to `0`, permitting focused
     clipboard operations immediately after `FocusIn` before the first routed
     physical key press; during this pre-key window the future-serial forgery
     check is also inactive, and pointer- or touch-only interaction never
     advances `clipboard_min_fresh_serial`. Every subsequent non-synthetic
     routed key press advances `clipboard_min_fresh_serial` monotonically so
     stale or forged serials are denied.
  2. *Per-connection read buffer and deferred-reply upper bounds:* per-client
     framing stays bounded at `MAX_FRAME_V2` (`8_192` B) on `Session` v2+ with
     bounded inbound request queues (`C_R = 64`, aggregate inbound bound
     `64 × 8_204 B ≈ 513 KiB`), bounded outbound event queues (`C_E + R = 98`,
     aggregate outbound bound `98 × 8_192 B ≈ 784 KiB`), and bounded
     `pending_deferred_replies` so a slow reader cannot reorder `Reply(Ok)`
     ahead of `Clipboard.SnapshotData`. Residual boundary: `read_and_parse_conn`
     drains the client socket until `EAGAIN` without a separate intermediate
     `read_buf` byte cap before frame parsing enforces `MAX_FRAME_V2` and `C_R`.
  3. *Delivery-timeout and boundary-clear invalidation:* stalled readers whose
     queued `SnapshotData` delivery exceeds the `5 s` outer delivery timeout
     have their pending frame dropped and `CompleteRead` forwarded to reclaim
     global read slots; restricted-mode entry/exit clear snapshots and pending
     reads, bump `clipboard_generation` so pre-boundary deliveries never
     forward stale completions, and fail closed without relying on
     `kosmo-shell`, whereas a policy disconnect (`PolicyState::Unknown`) clears
     nothing and keeps the current restricted state fail-closed until an
     explicit `PolicyUpdate::Normal`. Whenever a queued delivery is dropped by
     timeout or boundary clear, the deferred `Reply(Ok)` is emitted with zero
     `SnapshotData` events, so the client observes `Ok(None)` (an empty paste).
  4. *Queued transport channel boundary:* existing transport-layer limitation —
     `take_queued` does not cross-check channel kind against opcode, so a
     misbehaving client that sends a synchronous call (including
     `Clipboard.{SetSnapshot, ReadSnapshot, Clear}`) on the queued request
     channel can overwrite or preempt a pending reply on its own session only,
     without affecting any other session.
  5. *Startup-only limit configuration:* `ServerCore::with_clipboard_limits` is
     a `pub` API with zero production callers whose startup-only use is a
     convention rather than a type-enforced invariant; invoking it rebuilds the
     `kosmo-clipboard` core from empty state and resets the snapshot version to
     `0`, so it must only be called before live client sessions exist.

### Trusted indicator (`kosmo-indicator`)

- **Crate and layer:** `kosmo-indicator`, directory `display/indicator`
  (`display/` layer D1, pure core, non-exported, non-provisional).
- **Separation from trusted presentation:** `kosmo-indicator` owns only the
  logical trusted state and produces deterministic draw plans referencing fixed
  asset keys and coordinates inside each output's reserved area. It holds no
  pixel buffers or bitmaps. Pixel blitting is performed solely by
  `kosmo-server`'s separately listed tier A outer
  [trusted presentation](features/display/trusted-presentation.md) module
  (`display/server/src/trusted_presentation.rs`), as specified in
  [Trusted presentation](architecture.md#trusted-presentation).
- **State:** `TrustedState` holding `PolicyState` (`Normal`, `Restricted` with
  short code and elapsed seconds, or `Unknown`), `capture_active`, foreground
  registered application ID (`Option<AppId>`), `ShellHealth` (`Healthy` or
  `Unresponsive`), `check_key_held`, and per-output reserved rectangles.
- **Inputs:** `PolicyUpdated`, `PolicyDisconnected`, `CaptureActiveChanged`,
  `ForegroundAppChanged`, `ShellHealthChanged`, `CheckKeyChanged`,
  `OutputReservedConfigured`, and `OutputRemoved`.
- **Outputs:** deterministic `IndicatorDrawPlan` (ordered draw commands per
  output: background strip, status badge or fail-closed warning, restricted
  short-code and timer glyph keys, capture active/inactive icon key,
  shell-freeze stop/switch degradation keys, and foreground owner identity key
  while the verification key is held).
- **Outer-layer side effects (`kosmo-server` trusted presentation):** reading
  policy state when a policy channel is available (querying policy before
  drawing after restart, turning disconnect into `PolicyDisconnected`) and
  feeding `PolicyState::Unknown` whenever no policy source exists (such as
  `krepi` 0.2–0.5); holding the read-only build-time pre-rendered bitmap table
  with zero `kosmo-text`/`kosmo-render` dependencies; blitting the draw plan
  last in each software-composited frame above all other layers; and enforcing
  strict server-only provenance on every input (`CheckKeyChanged`,
  `ForegroundAppChanged`, `CaptureActiveChanged`, `PolicyUpdated`,
  `PolicyDisconnected`, and `ShellHealthChanged`) as detailed in
  [Trusted indicator obligations](features/display/indicator.md#limits-and-outer-server-obligations).
- **Invariants:**
  1. *Pure determinism:* evaluating the same `TrustedState` and reserved-area
     configuration twice yields identical `IndicatorDrawPlan` commands,
     independent of client data or rendering history.
  2. *Fail-closed unknown state:* initial state and any state after
     `PolicyDisconnected` is `PolicyState::Unknown`, whose draw plan always
     displays a non-normal unknown warning and never normal status.
  3. *Capture-indicator coupling:* the capture indicator in the draw plan is on
     if and only if `capture_active` is true.
  4. *Shell-freeze degradation:* when `ShellHealth` is `Unresponsive`, the draw
     plan always includes the server-drawn stop and switch controls.
  5. *Verification-key authenticity:* when `check_key_held` is true, the draw
     plan displays the foreground application identity recorded by the trusted
     core, unmodifiable by client surfaces.
  6. *Reserved-area confinement and totality:* every draw command target
     rectangle is contained within its output's reserved area, and no input
     sequence panics.
- **Stand-in interfaces:** test-injected policy-state sources (simulating
  normal, restricted, and disconnected states) and `IndicatorDrawPlan`
  assertion or bitmap-mapping harnesses.

### Screenshot authorization (`kosmo-capture`)

- **Crate and layer:** `kosmo-capture`, directory `display/capture` (`display/`
  layer D1, pure core, non-exported, non-provisional).
- **Protocol slot and release-build posture:** `kosmo-proto` reserves one
  `Capture` protocol object slot (assigned at object ID 12 or above with a
  Wayland mapping entry in the 0.2 protocol update) whose `Bind` request always
  returns `Unsupported` while keeping the session alive. Release builds
  always have zero grantable capture roles and zero real capture entrypoints.
  In 0.2, `kosmo-capture` is verified through direct pure-core tests, bounded
  exhaustive frozen vectors, and `kosmo-server`'s default-off `test-capture`
  outer harness (`display/server/src/capture_gate.rs`, see
  [trusted presentation](features/display/trusted-presentation.md#test-build-capture-harness-test-capture));
  full capture requests, user consent dialogs, and portal integration are
  deferred to 0.8.
- **State:** `BuildProfile` (`Release` or `Test`), grant table (session key,
  scope, `MonoTime` expiry), active capture table (`ActiveCapture`), set of
  surfaces marked `uncapturable`, and constructor-supplied capacity bounds.
- **Inputs:** `GrantRole`, `RevokeRole`, `StartCapture`, `StopCapture`, `Tick`
  (`MonoTime`), `SetUncapturable`, and `SessionClosed`.
- **Outputs:** `CaptureAllowed` (capture ID and set of surfaces requiring
  substitution), `CaptureDenied` (release build, missing role, expired grant,
  or capacity exceeded), `CaptureStopped`, `MaskUpdated`, and
  `IndicatorCaptureActive(bool)`.
- **Outer-layer side effects (`kosmo-server`, test builds only):** release
  builds always construct the core with `BuildProfile::Release` and compile or
  expose no capture readback path; test builds enforce trusted provenance on
  `GrantRole`/`RevokeRole`/`SetUncapturable` and session ownership on
  `StopCapture`, submit `Input::Tick { now }` and apply `SetUncapturable` /
  `MaskUpdated` and level-triggered `CaptureActiveChanged(auth.capture_active())`
  before frame readback, fail closed on `Rejection::UncapturableFull`, read
  composed output only for permitted sessions, and replace every surface in
  `mask_surfaces` with uniform substitute pixels; see
  [Outer-server security contracts](features/display/capture.md#outer-server-security-contracts).
- **Invariants:**
  1. *Zero capture in release builds:* under `BuildProfile::Release`, every
     `GrantRole` and `StartCapture` is denied and `ActiveCapture` is always
     empty.
  2. *Role and expiry enforcement:* `StartCapture` is denied without a valid
     role or when `now >= expires_at`; advancing `Tick` to or past expiry
     (`now >= expires_at`) immediately stops the active capture and emits
     `CaptureStopped`.
  3. *Uncapturable substitution:* every surface marked `uncapturable` is always
     included in `mask_surfaces` so real pixels of sensitive surfaces never
     appear in captured output.
  4. *Capture-indicator equivalence:* `IndicatorCaptureActive` is `true` if and
     only if `ActiveCapture` is non-empty, turning `false` immediately when the
     last active capture stops, expires, or closes.
  5. *Cleanup on session close:* `SessionClosed` immediately revokes all grants
     and active captures belonging to that session.
  6. *Bounded capacity and totality:* grant and active-capture tables enforce
     constructor bounds and never panic on any input sequence.
- **Stand-in interfaces:** injected grant and `MonoTime` test drivers for
  bounded exhaustive enumeration, and test-build pixel-substitution and
  indicator-synchronization harnesses.
