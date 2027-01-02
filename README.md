# perch

A three-line glance of a seedbox ("the box"), the paths to it from this
device, and this device, printed once with an exit code, or kept on a screen
that reads again on its own (`perch --watch`). Built for a small handheld
Linux terminal.

```
 box     8 up · tunnel ok · last miniflux DOWN -> UP 1 d ago                   checked 7 min ago
 down    2 active · 2 arrived today                                             feeds 859 unread
 device  95 % charging · 6.5 W · wifi 48 % · tailnet up
```

perch reaches the world only by running programs found on `PATH`: `ssh`,
`curl`, `nmcli`, `tailscale` and `systemctl`. Each program has a deadline and
is killed at it, also while perch is still writing its standard input; a
helper it started itself (an ssh `ProxyCommand`, say) is not. Of anything they
print, only printable ASCII, tab and newline are kept.
perch's own connections are knocks, each within 1 s: on the tunnel's local
forward, on 127.0.0.1, and under `--watch` on the ssh port of each menu entry
that names an `ssh_host`, at the address `ssh -G` gives, or for a name at each
address `getent ahosts` gives in turn until one answers, the second shared
among them, since a static build has no mDNS of its own. The qBittorrent key and the Miniflux token reach `curl` as a header
on its standard input, never as an argument. Each is its file's first line,
ended by a carriage return or a newline; one with any other control character
in it is not sent.

## Sources

| Line     | Source                                                                                   |
| -------- | ---------------------------------------------------------------------------------------- |
| `box`    | `ssh <ssh_host> <collector>`: one framed reply from a read-only collector on the box      |
| `tunnel` | `systemctl --user show <unit> -p ActiveState -p NRestarts`; when `active`, a TCP connect to `127.0.0.1:<forward_port>` within 1 s |
| `down`   | qBittorrent's `torrents/info` through the tunnel; "arrived today" counts from local midnight |
| `feeds`  | Miniflux's `/v1/feeds/counters`, at the URL and token file in newsboat's config         |
| `device` | the first `*-battery` in sysfs, `nmcli` for Wi-Fi, `tailscale status --json` for the tailnet |

## The collector's frame, schema 1

```
schema=1
--- section:watcher status:ok ---
age_s=412
--- section:svc status:ok ---
plex             UP   http:200
--- section:evt status:ok ---
93600	2026-12-24 15:10:01  plex             DOWN -> UP (http 404)
--- end ---
```

| Part                                 | Meaning                                                                                         |
| ------------------------------------ | ----------------------------------------------------------------------------------------------- |
| `schema=1`                           | The first line. Any other is "cannot tell", never a guess                                        |
| `--- section:<name> status:ok ---`   | A section; its body follows verbatim. `status:fail:<code>` when it could not be filled            |
| `watcher`                            | `age_s=<seconds>` since the box's watcher last checked. Fails: `missing`, `nostatus`, `notime`     |
| `svc`                                | One line a service: `name STATE detail…`, `STATE` is `UP` or `DOWN`; any other line makes the reply unreadable |
| `evt`                                | The box's last event lines, oldest first: `<age in seconds>` TAB the line; `?` when its time could not be read. Fails: `nolog`; the reply stays readable, with no "last" part |
| `--- end ---`                        | The last line. Without it the reply was cut short                                                |

Ages are counted on the box and sent as whole seconds. An event line still
carries the box's own timestamp as text; perch drops it and compares no
clock times. Of the `evt` lines, perch keeps the transitions, those that hold
`UP -> DOWN` or `DOWN -> UP` and a readable age; the box line's "last" part is
the newest of them, whatever its age.

## Config

`$XDG_CONFIG_HOME/perch/config.toml`, else `~/.config/perch/config.toml`, or
`--config <path>`. A path starting `~/` is under `$HOME`.

```toml
[box]
ssh_host = "seedbox"             # an alias in ~/.ssh/config
collector = "bin/perch-collect"  # run on the box, relative to its home
stale_after_s = 2100             # a watcher older than this is "cannot tell"
deadline_s = 10                  # optional, default 10, at most 3600: ssh is killed after this

[tunnel]
unit = "tunnel"                  # the systemd --user unit that holds the forwards
grace_restarts = 3               # optional, default 3: restarts before "down · retrying"
forward_port = 8080              # a local port the unit forwards; the tunnel is ok only when it answers

[downloads]
url = "http://127.0.0.1:8080/api/v2/torrents/info"
key_file = "~/.config/qbt-tui/api-key"

[feeds]
newsboat_config = "~/.config/newsboat/config"   # its miniflux-url (http:// or https://) and miniflux-tokenfile, read only as key "value"

[device]
power_supply = "/sys/class/power_supply"   # optional, this is the default

[device.pack]                    # optional: with it, hours left are drawn while discharging
wh = 25                          # a whole number, 1 to 1000: what the battery gives from 100 % until the device is off, as measured
empty_at = 10                    # default 0, at most 99: the percent at which the hours reach zero

[screen]                         # optional, every key in it too; the one-shot checks it and draws none of it
title = "home"                   # the window's title; default empty
local_every_s = 30               # default 30, 1 to 3600: how often this device is read
net_every_s = 300                # default 300, 1 to 3600: how often the network is read
recent_within_s = 86400          # default 86400: a transition older than this is not drawn
hint = "←/→ tabs · ↑/↓ windows"  # the bottom line; default empty
backlight = "/sys/class/backlight"   # default: its first */bl_power says whether the panel is lit

[[screen.menu]]                  # a place to go, by a key the terminal handles; none by default
key = "l"                        # one printable character, not a space, not r, t or w; each key once
label = "laptop"
ssh_host = "laptop"              # optional: an alias in ~/.ssh/config, dim while its port gives no answer

[screen.plan]                    # the power plan a program here keeps, and the key that changes it; none by default, and with it all three are needed
key = "p"                        # a key the terminal handles, by a menu entry's rules, and none of theirs
file = "~/.local/state/power/plan"   # its first line is the plan's name
without = "daily"                # the name while the file is missing or empty; itself never empty

[[screen.go_to]]                 # a down service a program here manages; the first listed wins
service = "radarr"
tab = "ops"                      # the tab that manages it
```

`ssh_host`, `collector`, `unit` and a menu entry's `ssh_host` reach a program
as arguments, so none may be empty or start with `-`; `url` must start with
`http://` or `https://`. Control characters are dropped from `title`, `hint`,
`label`, `without`, `tab` and the plan's name, which reach the terminal; every
other character is kept.

Hours left are the pack's energy above `empty_at` over the watts being drawn:
`~6 h left`, tens of minutes under two hours, `<10 min left` at the end,
nothing while the draw reads 0.0 W. They are as good as the gauge's
percent. Fit `wh` and `empty_at` to a logged run from full until the device is
off: where the percent falls faster near the end, the `empty_at` that fits is
higher than the percent at which the device turns itself off. The watts are
drawn by their size, since some gauges report a discharge as negative.

## Exit codes

The one-shot's; `--watch` exits 0 once up, 101 on a panic. The first row that holds decides the code.

| Code | When                                                                                                         |
| ---- | ------------------------------------------------------------------------------------------------------------ |
| 2    | perch could not start: no config, an unreadable or invalid one, no `HOME`, an unknown argument, or for `--watch` no terminal |
| 2    | The box cannot tell: unreachable, no answer in time, ssh not installed, the collector missing or failed, an unknown schema, a reply cut short, no watcher section or an unreadable one, a watcher that is missing (`missing`), has written nothing (`nostatus`), has no time in its file (`notime`), whose time is ahead of the box's clock, or that is stale, no services listed, an unreadable service line |
| 1    | A service on the box is down                                                                                 |
| 3    | A path from here is known down: the tunnel unit is down, retrying or starting, or a request to qBittorrent or Miniflux got no answer |
| 2    | A path cannot be read from here: `systemctl` failed, did not answer or gave no state (`tunnel ?`), no usable qBittorrent key, an answer that is not qBittorrent's list, `curl` not installed, or for Miniflux (`feeds ?`) newsboat's config gives no `http(s)://` URL or no readable token, or the answer has no readable count |
| 0    | All well                                                                                                     |

The device line never changes the code.

## The screen: `perch --watch`

```
 box     14 up · tunnel ok                                             checked 6 min ago
 down    0 active · 0 arrived today                                     feeds 790 unread
 device  86 % discharging · 4.2 W · ~5 h left · wifi down · tailnet up
         wifi down                                                         [w] reconnect
         radarr is down on the box                                      [Enter] go to it

 recent  2 h ago    radarr UP -> DOWN

  [l] laptop   [c] console

 ←/→ tabs · ↑/↓ windows                                                        r refresh
```

The same three lines, kept up and read again: this device every
`local_every_s`, the network every `net_every_s`, both every `local_every_s`
while the box or down line shows a fault or Wi-Fi is down, nothing while
the panel is off (the first `*/bl_power` under `backlight` is not `0`; one
that cannot be read is lit).
When the panel comes on, this device is read at once, the network too if its
last read is older than `net_every_s`, a fault shows or Wi-Fi is down. Until
a value is first read it is drawn as `…`; a value older than twice its interval is drawn
with its age (`· 12 min old`), which a line too long for its terminal
keeps while it can: the right-hand part goes first, then the text before
the age.

With `[screen.plan]` the device line ends in the plan's name and its key,
`[p] long haul`. The file is read each second, with the panel off too, so a
new plan shows at once.

Under the three lines, each drawn only when it applies:

- a line for each fault perch can act on, with its key: the tunnel down or
  retrying (`t`), Wi-Fi down (`w`), and the first `[[screen.go_to]]` service
  among those down on the box (`Enter`, which the terminal handles);
- `recent`: the box's transitions younger than `recent_within_s`, newest
  first; while any is drawn, the box line has no "last" part;
- the menu, from `[[screen.menu]]`, an entry dim while its host's port gives
  no answer;
- the hint, and on its right what perch is doing, else `r refresh`.

| Key    | Does                                                                                     |
| ------ | ---------------------------------------------------------------------------------------- |
| `r`    | Reads both again; "refreshing…" until both are back                                      |
| `t`    | While the tunnel's fault line is drawn: `systemctl --user reset-failed` and `restart` the unit, then waits up to 5 s for its forward |
| `w`    | While Wi-Fi's fault line is drawn: a radio that is off is turned on (`nmcli radio wifi on`) and NetworkManager's own join waited for; with the radio on, `nmcli device connect` on the first Wi-Fi device; 20 s at most |
| Ctrl+C | Ends perch                                                                               |

Keys are lower case. A key pressed while `t` or `w` runs is dropped, and the
hint line names what runs; Ctrl+C still ends perch. Any other key does
nothing, and a paste is no keys: perch turns the terminal's bracketed paste
on while it is up and drops what comes between its markers, but for a
Ctrl+C, which ends perch there too. The menu's keys
and the plan's are the terminal's to handle: perch only draws them.

The terminal gets the config's `title` (`OSC 2`), and while a `go_to`
service is down, kitty's window variable `fault` set to its tab, in base64
(`OSC 1337 SetUserVar`); the variable is unset when none is down and when
perch ends.

`--watch` needs a terminal on stdin and stdout; without one, or with a bad
config, it prints one line and exits 2. Once up it never ends because a
source failed: it ends with 0 on Ctrl+C, TERM, HUP or INT, or when its
terminal closes, leaving the alternate screen, raw mode and bracketed paste
as it found them. A panic, on any thread, ends it with 101, the terminal
restored the same way as far as it still takes writes.
A program it was running when it ended is left to its own end.

## Output

The one-shot's width is `$COLUMNS` (at most 500), else the terminal's, else 97; every line
is cut to it with `…`. A right-hand part (`checked …`, `feeds …`) is drawn only
while the line's label and every fault left of it still fit beside it;
otherwise it is dropped whole and the left part is cut alone. Colour only on a
terminal, with `NO_COLOR` unset or empty: labels dim, faults bright red, a
battery at 15 % or under while discharging among them.

## Build

```sh
cargo build --release
cargo nextest run
```

Releases are built by CI for `aarch64-unknown-linux-musl` (static).

## License

MIT
