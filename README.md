# perch

A three-line glance of a seedbox ("the box"), the paths to it from this
device, and this device, printed once with an exit code. Built for a small
handheld Linux terminal.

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
perch's one connection of its own is a knock on the tunnel's local forward,
on 127.0.0.1. The qBittorrent key and the Miniflux token reach `curl` as a header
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
| `evt`                                | Recent transitions: `<age in seconds>` TAB the line; `?` when its time could not be read. Fails: `nolog`; the reply stays readable, with no "last" part |
| `--- end ---`                        | The last line. Without it the reply was cut short                                                |

Ages are counted on the box and sent as whole seconds. An event line still
carries the box's own timestamp as text; perch drops it and compares no
clock times.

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
```

`ssh_host`, `collector` and `unit` reach a program as arguments, so none may
be empty or start with `-`; `url` must start with `http://` or `https://`.

## Exit codes

The first row that holds decides the code.

| Code | When                                                                                                         |
| ---- | ------------------------------------------------------------------------------------------------------------ |
| 2    | perch could not start: no config, an unreadable or invalid one, no `HOME`, an unknown argument               |
| 2    | The box cannot tell: unreachable, no answer in time, ssh not installed, the collector missing or failed, an unknown schema, a reply cut short, no watcher section or an unreadable one, a watcher that is missing (`missing`), has written nothing (`nostatus`), has no time in its file (`notime`), whose time is ahead of the box's clock, or that is stale, no services listed, an unreadable service line |
| 1    | A service on the box is down                                                                                 |
| 3    | A path from here is known down: the tunnel unit is down, retrying or starting, or a request to qBittorrent or Miniflux got no answer |
| 2    | A path cannot be read from here: `systemctl` failed, did not answer or gave no state (`tunnel ?`), no usable qBittorrent key, an answer that is not qBittorrent's list, `curl` not installed, or for Miniflux (`feeds ?`) newsboat's config gives no `http(s)://` URL or no readable token, or the answer has no readable count |
| 0    | All well                                                                                                     |

The device line never changes the code.

## Output

Width is `$COLUMNS` (at most 500), else the terminal's, else 97; every line
is cut to it with `…`. A right-hand part (`checked …`, `feeds …`) is drawn only
while the line's label and every fault left of it still fit beside it;
otherwise it is dropped whole and the left part is cut alone. Colour only on a
terminal, with `NO_COLOR` unset or empty.

## perch-smoke

A toolchain check shipped beside `perch`: it draws one ratatui frame through
crossterm (on a terminal), watches a directory with notify, parses JSON and
runs `uname -m`, then prints one line, e.g.
`smoke ok: ratatui 97x21 · notify create · json ok · uname aarch64`.

## Build

```sh
cargo build --release
cargo nextest run
```

Releases are built by CI for `aarch64-unknown-linux-musl` (static) and carry
both binaries.

## License

MIT
