# Field notes: the network path between the two machines

This is a record of one real deployment, kept because the network is where a
working farm silently becomes a slow one. It is not a specification: where this
file and `DESIGN.md` disagree, `DESIGN.md` is right and this file is stale.
`FIELD-NOTES-CCM.md` has the same farm and the build-side findings.

crabfarm itself does not care how two machines reach each other. `DESIGN.md`
section 1 requires only that one direction works, and CF-34 adds dial-back for
the case where only the peer can dial. What it cannot do is make a bad path
fast: every eligible job ships its inputs and brings its `.rlib`/`.rmeta` back,
so the link's throughput sets the ceiling on a cold build.

## 1. The two machines

| | `acer-nitro-5` | `legion-5-pro` |
|---|---|---|
| Role | submitter | worker, and farm CA |
| Location | separate home, FPT line | separate home, Viettel line, ~3 km away |
| Attachment | Wi-Fi behind its own NAT router | Wi-Fi behind an OpenWRT router |
| `slots` / `local_slots` | 4 / 6 | 14 / 4 |
| IPv6 at the start | none | global address, working |

The two are on **different LANs and different ISPs**. They share no layer-2
segment and no router, so nothing on either machine can be "fixed" to create a
LAN path. Overlapping private ranges (`192.168.1.0/24` on both sides, with the
Acer's router itself at `192.168.1.2`) make `ping` and `tracert` look
misleadingly like a broken LAN; they are two unrelated networks.

## 2. The symptom

Everything worked. `crabfarm status` showed the peer online with 14 free slots,
`remote_failed` stayed at 0, no fallback counter moved, and all 164 jobs ran
remotely. It was simply slow:

| Cold `cargo build --release` of this repo (193 rustc units) | Wall |
|---|---|
| local, no wrapper at all | 83.9 s / 102.9 s |
| local, Kache | 24.9 s / 21.2 s |
| farm over the relay | **179.2 s** |
| farm over a direct path | **53.4 s** |

`tailscale ping legion-5-pro` said `via DERP(hkg) in 112ms` and
`direct connection not established`: Tailscale had fallen back to a relay.

## 3. Why it could not punch through

Three independent blockers, all outside both Windows machines:

- **CGNAT on one side.** That router's own reported WAN address was
  `100.93.216.122`, inside `100.64.0.0/10`. A port mapping created by UPnP,
  NAT-PMP or PCP lands on the first NAT only, so the external address the peer
  advertises is not reachable from the internet.
- **Symmetric mapping on that side.** `tailscale netcheck` reported
  `MappingVariesByDestIP: true`. Even with a public address, a symmetric NAT
  hands a different external port to every destination, so the two ends cannot
  agree on a tuple to punch.
- **No IPv6 on the other side.** The worker had a global address; the Acer had
  only a link-local one (`ping -6` returned `transmit failed. General failure`,
  and there was no `::/0` route). The one NAT-free path was one-sided.

## 4. What actually fixed it

Enable IPv6 on the submitter's router: native/DHCPv6 with prefix delegation,
plus the router's IPv6 firewall, so the machine gets a global address by RA.
Nothing was changed on either node, in `config.toml`, or in crabfarm.

Direct paths do not need port forwarding, because there is no NAT on IPv6, and
Tailscale prefers IPv6 when both ends have it. The change showed up as soon as
the address appeared:

```
pong from legion-5-pro (100.75.214.50) via [2405:4802:...]:41641 in 6ms
active; direct [2405:4802:...]:41641
```

Effective throughput on the same benchmark went from about 18 Mbit/s to about
60 Mbit/s; upload fell from 13.4 MiB to 1.8 MiB because the worker had already
kept the source blobs.

## 5. Checking a link in one minute

```powershell
tailscale ping -c 5 <peer>        # "via <ip>:41641" is direct; "via DERP(...)" is not
tailscale netcheck                # IPv4/IPv6 lines, MappingVariesByDestIP, PortMapping
tailscale status                  # the peer row ends in "direct" or 'relay "<code>"'
crabfarm status                   # PEER ... JOBS column shows direct / dial-back / FAILING
```

Reading `netcheck`:

- `IPv4: yes, 100.x.y.z:port` means the machine is behind CGNAT; a direct IPv4
  path needs the ISP to move the line, not a router setting.
- `MappingVariesByDestIP: true` means a symmetric NAT; hole punching will not
  agree on a tuple.
- `IPv6: yes` on **both** ends is the outcome to aim for. One end alone is not
  enough.

## 6. What the link change does not fix

- **The compile cache still wins local builds.** With the direct path, a cold
  farm build is 53 s against 25 s for a Kache-only build, because the 398 MiB of
  `.rlib`/`.rmeta` that comes back costs more than compiling in place. A warm
  farm run was 19.9 s with 161 local cache hits and 3 remote jobs: the cache,
  not the peer, is doing the work. Direct makes the farm competitive; it does
  not make it the fastest option for this repo on an idle machine.
- **The compile-cache key holds the client paths** (`DESIGN.md` section 16,
  known gap 4), target directory included. A build into a fresh `--target-dir`
  re-downloads everything even when the worker already has the entries. Point
  repeated measurements at the same directory.
- **The worker's own radio is now the limit.** Its Ethernet port is
  disconnected, so the 60 Mbit/s above is a Wi-Fi link across 3 km through a
  single router. Throughput will move with RF conditions.
- **IPv6 prefixes move.** The address above came from a router advertisement
  and can change on lease renewal or a router reboot; Tailscale follows it, and
  a brief fallback to the relay is normal during the change.
- **A relay is usable, not free.** The relayed run still passed every
  correctness check; it was 3.4x slower, and that multiplier grows with the
  amount of output a build returns.

## 7. Building crabfarm with crabfarm

**Historical paths:** the release paths below describe the measured setup, not
the current destination. Future local release binaries belong in
`O:\CodingRepos\crabfarm\release\`; build caches and the self-host wrapper remain
external. See [RELEASING.md](RELEASING.md#local-release-builds-on-the-owner-windows-pc).

`crabfarm enable` in this repo writes one file, `.cargo/config.toml`, which is
gitignored here, so no tracked file changes:

```toml
[build]
rustc-wrapper = 'O:\CodingCache\cargo-target\crabfarm\release\crabfarm.exe'
jobs = 20 # crabfarm enable

[env]
CRABFARM_INNER_WRAPPER = "O:/CodingCache/kache/bin/kache.exe" # crabfarm enable (inherited)
```

`jobs = 20` is `local_slots` (6) plus the worker's free slots (14), so the job
count gives both machines equal standing; it does not decide which side a given
crate lands on. Because this repo inherits its machine-local settings from the
parent checkout, the wrapper already configured there (Kache) is kept as
`CRABFARM_INNER_WRAPPER`, so local runs stay cached.

At the time of these measurements, `crabfarm` was a single crate with three binaries, so everything except the three
link steps is remote-eligible, and the lib itself (about 1.3 MB of source) is
compiled on the worker and returned as `.rmeta`. Measured with this setup on the
direct IPv6 path:

The project now has nine workspace packages (see `DESIGN.md`, Crate architecture).
These measurements describe the pre-split build, not a benchmark of the current
workspace; the three backend binaries and compilation-equivalence rules remain.

| Cold build, fresh target directory | Wall | Remote ok | Remote failed | Ran on a free local slot |
|---|---|---|---|---|
| `cargo build --release` | 46.2 s | 132 | 0 | 32 |
| `cargo build` (debug) | 43.6 s | 138 | 0 | 22 |

The last column is `LocalSlotFree`: jobs the scheduler ran here even though the
worker had room, which is what a job count of local plus remote slots produces.
Workspace crates carry `-C incremental` in debug builds and stay local by design
(`DESIGN.md` section 5); the registry dependencies behind them do not, which is
where the remote jobs come from.

**The release target directory collides with the running node, so this repo pins
its own.** The owner runs `crabfarmd.exe` from
`O:\CodingCache\cargo-target\crabfarm\release`, which is also where the inherited
`build.target-dir` puts this repo's `--release` output. Without a repo-local
setting, a release build dies after the remote work is already done:

```
error: failed to remove file `O:/CodingCache/cargo-target/crabfarm\release\crabfarmd.exe`
Caused by: Access is denied. (os error 5)
```

The machine-local config therefore pins an output directory of its own:

```toml
[build]
target-dir = "O:/CodingCache/cargo-target/crabfarm-selfhost"
```

Main and the worktrees share that directory, as they shared the old one; cargo
locks a target directory, so two builds serialize instead of colliding. Give a
worktree its own path if you want to build two checkouts at the same time.
`crabfarm disable` leaves the line alone: it removes only `rustc-wrapper`, `jobs`
and the inner-wrapper variable. Debug builds never needed any of this, because
their output never overlaps the node's `release` directory.
