# Overnight report (2026-12-04)

Everything below is pushed to the fork only. Each fix is its own branch off `master` (= upstream
v1.6.8); **`test/overnight-all`** merges all of them for a single test build.

Checked here: proxy builds, all 34 proxy tests pass (16 new), `cargo fmt`/`clippy -D clippy::all`
clean for proxy and ewext, Lua syntax check clean. **Nothing was run in game.**

## How to get a build

The fork's GitHub Actions workflows are not enabled yet (GitHub disables them on forks until you
confirm once): open the fork's **Actions** tab → "I understand my workflows, go ahead and enable
them". Then re-run / push `test/overnight-all`; the `release` workflow builds `quant.ew.zip` and
`noita_proxy-win.zip` as run artifacts (no release is created; that only happens for `v*` tags).
**Both players need this build** (new world-sync message; mod and proxy).

## Branches

| Branch | What it fixes | Confidence |
|---|---|---|
| `fix/world-sync` | Terrain destroyed in your game but not the other player's (and terrain rebuilding itself). Listeners now forward static-terrain destruction to the chunk authority; unconfirmed edits survive whole-chunk handovers. Plus: proxy forgets its stale world view when the game crashes/restarts (reloaded game gets full chunks again instead of pushing its broken world to the other player — relevant to the "HM erased after crash"); old-run explosions cleared on reset; a race that granted stale terrain from storage. Design reviewed with Fable; 16 two-peer unit tests. | High that the mechanism is right (tests); medium on how much of what you saw it covers |
| `fix/holy-mountain` | HM inconsistency: exits are now shared. First exit removes the HM's leak checkers everywhere (no gods-anger from the other player's digging); wand editing closes for everyone once every living player has left (or is well below the exit). Dead player's AI body no longer closes the HM. Tower portal now exists for everyone (#417). Shop second-row bricks synced (#495). | Medium-high |
| `fix/item-throw-notify` | Wand invisible to the other player, even after re-dropping: the "item thrown" hook that re-syncs dropped items was only re-added when the item *count* changed, so wand swaps with full slots or inventories rebuilt on death/revive lost it. | Medium (best-fitting cause, see entity_sync.md S1) |
| `feature/spectate-binds` | Spectator keys: most were already rebindable (Options → Mod Settings → keybinds). Added: inventory key (was TAB) and all gamepad buttons rebindable, hint text shows real bindings, "spectate closest" error fixed. | High |
| `fix/orb-sync` | Orb count drift (#533): an orb sent to a player that wasn't picked up was never retried until mod restart. | High |
| `perf/quick-wins` | "log performance data" setting actually works now; host no longer re-reads 9 explosion fields per projectile per frame. | High (small gain) |
| `fix/phys-body-guard` | Late-game crash cluster (#387/#447/#462, Homunculus): stops querying Noita's invalid physics body id 2147483647 every frame. May or may not prevent the native crash. | Medium |
| `fix/proxy-checkpoint` | Host saves run/flags/chunks/entities every 3 min, atomically (was: only on clean proxy exit; a killed proxy lost the run). | High |
| `fix/ip-host-continue` | IP hosting: host reset its own saved world/items on startup (#493). Doesn't affect Steam. | High |
| `dev-notes` | These notes + helper scripts. | — |

## In-game test checklist (2 players, you host)

1. **Terrain**: stand in the same area, both dig/explode walls with different wands (non-deterministic
   ones, e.g. bouncing bombs). Both should see every hole. Walk apart and back (handover) — holes stay.
   Watch for: terrain disappearing that nobody destroyed (would mean false forwarding).
2. **Crash/restart**: while in an area together, kill Noita on one machine and restart it via the proxy.
   The restarted player should get the terrain back as the other player has it.
3. **Holy mountain**:
   - one player leaves → both can still edit wands; when the second leaves, editing closes for both;
   - leaver digs near the HM from outside → no Steve;
   - tower portal visible to both; shop's upper row has its bricks for both.
4. **Wands**: swap a wand from the ground with full slots, drop it → other player sees it. Same after
   dying and being revived.
5. **Spectator**: Mod Settings → keybinds: rebind spectate keys / inventory key / gamepad buttons; the
   on-screen hint shows them.
6. **Orbs**: pick up an orb while the other player is polymorphed/dead → their orb count catches up.
7. Logs to look at if something is off: `noita_log.txt` ("Failed to update local entity",
   "Forwarding … terrain edits" needs debug log level in the proxy), proxy log.

## Things to try without code

- **Performance**: Mod Settings → misc → "flexible updates" ON (EW forces Noita's
  `GRID_FLEXIBLE_MAX_UPDATES` off by default; vanilla lets the pixel sim drop work under load), and
  "enable log" OFF. Then compare long-run FPS. "log performance data" ON (needs `perf/quick-wins`)
  prints per-system Lua timings to the log.
- The slowdown is local work, not network: the slower PC does **not** cap the faster one (no lockstep),
  and terrain isn't simulated for far-away players. Every machine replays every player's wand casts —
  that's the projectile cost. A dedicated server would not help (see performance.md).

## Not done (and why)

- **Pause for everyone**: possible (NoitaPatcher can re-enable pausing; EW disables it), but needs the
  network to be held and replayed while paused. Can't be made robust without in-game testing, so I
  left it: plan in holy_mountain_spectate_pause.md §3.
- **Entity sync deeper fixes** (S2/S3/S5 in entity_sync.md: entities silently dropped from sync after an
  error, stale lid mappings): need in-game logs to confirm first.
- **45-min AFK lag**: no unbounded growth found in world sync or HM code; the world keeps simulating
  while in the escape menu (pause is disabled by EW). Next time: grab both `noita_log.txt` and proxy logs.
- The two active forks (`localh0st`, `stoob`) have many unreviewed fixes; worth mining selectively.
