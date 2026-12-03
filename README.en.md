# slowlog

[Español](README.md) · [English](README.en.md)

Slow log analyzer for MySQL, MariaDB and Percona Server, equivalent to `pt-query-digest`, with an interactive TUI to
filter, re-sort, zoom in time and drill into details **without re-reading the file**.

- Single binary, no runtime dependencies. **It never connects to any database or to the network** (no telemetry and
  no network calls; the only external access possible is the system clipboard or the terminal's OSC 52 sequence when
  you press `y`).
- Reads plain files, `.gz` and stdin (`-`). Several files are combined into one analysis.
- Two modes: **TUI** (default, when there is a terminal) and **`--no-tui`** (text/JSON, suitable for pipes and CI).

## Platforms

| Platform | Status |
|---|---|
| **macOS** (Apple Silicon) | Where everything was developed, tested and measured (TUI in a real pty included). |
| **Linux** (x86_64) | CI (`ubuntu-latest`) passes formatting, clippy and all the tests. Not tried by hand. |
| **Windows** (MSVC) | CI (`windows-latest`) passes formatting, clippy and all the tests. Not tried by hand. The GNU variant was only checked to compile (`cargo check`), not run. |

The CI (`.github/workflows/ci.yml`) builds, runs clippy and runs all the tests on Linux, macOS and Windows, and also
builds everything with Rust 1.88 to guarantee the minimum version. It requires Rust **1.88 or newer**.

Differences and limits per platform:

- **Windows:** the `0600` permissions of the exported JSON only exist on Unix (on Windows the file inherits its
  folder's permissions); peak RAM is not measured in the performance test; piping the log into the **TUI** through
  stdin is not verified (use `--no-tui` with `-`). Use Windows Terminal: the classic console may draw the blocks and
  arrows (`█ ▼ ▲`) badly.
- **Linux:** the clipboard needs an X11 graphical session (or XWayland); without it, or over SSH, the terminal's OSC 52
  sequence is used, and it must be enabled.
- The performance figures in this document come from a 14-core Mac; other machines will vary.

## Releases

Binaries for Linux, macOS and Windows (x86_64 and ARM64) are published on [Releases](../../releases) via
release-please. How a version is cut: [`docs/RELEASING.md`](docs/RELEASING.md) (in Spanish).

## Build

```sh
cargo build --release          # binary at target/release/slowlog
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings && cargo fmt --check
```

## Usage

```
slowlog [OPTIONS] FILE...            # '-' = stdin

  --no-tui                 text output (summary + profile + detail) instead of the TUI
  --order-by ATTR:AGG      Query_time:sum (default) | Rows_examined:max | Query_time:p95 | count
                           (aggregates: sum avg max min p95 median stddev count vm; add :asc for
                           low to high, e.g. Query_time:vm:asc; vm = variance/mean)
  --limit N                classes to detail (10)
  --profile-only           summary + profile only
  --since DATE / --until DATE       ISO (2026-11-27 or 2026-11-27T23:30:00); no zone = UTC
  --db X (repeatable) / --user X (repeatable) / --min-time S
  --table T (repeatable)   only classes that use table T; wildcards allowed: orders, order_*, *_details
  --min-calls N / --max-calls N    only classes with between N and M calls (weighted, after the other filters)
  --show-id                show each class's hex ID (hidden by default)
  --rate-limit N           sampling factor if the log has no Log_slow_rate_limit
  --always-write-time S    (0.5) entries at least this slow weigh 1
  --no-weights             do not scale sampling; the warning says totals are NOT scaled
  --max-sql-chars N        truncate the sample in the text output (2000); EXPLAIN is never truncated
  --json PATH              export the result (permissions 0600)
  --lang es|en             language of the interface and reports (also SLOWLOG_LANG); default: English
```

Examples:

```sh
slowlog slow.log.old.gz slow.log.gz                         # TUI with two files
slowlog --no-tui --limit 20 --order-by Rows_examined:max slow.log
slowlog --no-tui --db shop --min-time 0.5 --since 2026-11-27 --json out.json slow.log.gz
ssh db 'cat /var/log/mysql/slow.log' | slowlog --no-tui --profile-only -
```

Exit codes: `0` ok, `1` no entries after the filters, `2` usage or file error (including a truncated `.gz` and the
lack of a terminal without `--no-tui`), `130` Ctrl-C.

The table and calls filters are **class-level**: they are evaluated on what remains after the other filters (for example, `--min-calls 100 --db shop` counts the calls inside `shop`) and the totals, the Summary and the timeline are recomputed with the passing classes only. The table is compared by exact name (case-insensitive, with or without `db.`), not by substring; use `*` for patterns.

With `--no-tui` the filters (`--db`, `--user`, `--since`, `--until`, `--min-time`) are applied **while reading**:
what does not pass the filter is not stored, and each class's sample query is the slowest among the accepted
entries. In the TUI the whole log is loaded and filters are applied dynamically over the in-memory columns.

## Language (Spanish / English)

The whole interface (TUI, text reports, findings, warnings, errors and `--help`) is complete in **English** (default)
and **Spanish**, never mixed. It is chosen in three ways, highest priority first:

1. `--lang es` or `--lang en` when running.
2. The environment variable `SLOWLOG_LANG=es` (to always get Spanish, put `export SLOWLOG_LANG=es` in your
   `~/.zshrc`). It also accepts `es_PE.UTF-8`, `en_US`, etc.; an unknown value gives English.
3. Inside the TUI, the **`L`** key switches language instantly, without reloading the log.

```sh
slowlog --lang es $D/slow.log.old.gz $D/slow.log.gz
SLOWLOG_LANG=es slowlog --no-tui --profile-only $D/slow.log.gz
```

MySQL attribute names (`Query_time`, `Rows_examined`…) and SQL are not translated. `clap`'s own messages for invalid
arguments (`error: invalid value …`) are in English in both languages.

## Opening both logs at once

Pass both files in the same command; they are combined into **a single analysis** (classes, times and the timeline
add up). They can be `.gz` or plain and are read in parallel with each other:

```sh
D=/var/log/mysql   # or wherever your slow logs are
slowlog $D/slow.log.old.gz $D/slow.log.gz            # TUI with both
slowlog --no-tui $D/slow.log.old.gz $D/slow.log.gz   # the same analysis as text
slowlog $D/*.gz                                       # every .gz in the folder
```

The Summary shows the loaded files in the `Files:` line. To see each log separately, open two terminals, one per
file. If the second log starts where the first ends, the timeline shows them back to back.

## The views in detail

`Tab` / `Shift+Tab` cycle through the five views; the top bar marks the active one and, on the right, whether the
sampling weights are `ON ×N` (estimated totals) or `OFF (raw)`. Below it, the filter bar shows the active filters,
the order, the zoom, the search and how long the last refresh took in milliseconds.

### 1. Summary

The overall state of the log (with the current filters and zoom):

- Total **queries** (estimated if the log is sampled, with the «logged» ones in parentheses) and **unique classes**.
- **QPS** (queries per second) and **Concurrency** (total query time divided by the duration: 3.0x means that on
  average 3 queries were running at the same time).
- Date **range** (UTC) and loaded **files**.
- The **sampling warning** in yellow when the log carries `Log_slow_rate_limit`.
- A table with **all attributes**: `total`, `min`, `max`, `avg`, `95%`, `stddev` and `median` of `Query_time`,
  `Lock_time`, `Rows_sent`, `Rows_examined`, `InnoDB_*`, etc. `↑↓` scrolls when there are more rows than fit.

The global statistics are computed in the background: after applying a filter it shows «Computing…» for a few
milliseconds. Use it to get your bearings: how much time does it span?, is it sampled?, is `max` far above `95%`?

### 2. Profile (the main view)

One row per query class (the same query with its literals replaced by `?`), sorted by the active criterion (by
default, total time). Columns:

| Column | What it is |
|---|---|
| Rank | Position according to the active order |
| ID | Class identifier (`0x` + 16 hex of the fingerprint's MD5, like `pt-query-digest`). **Hidden by default**: `i` shows it (shortened at 80 columns) and hides it again |
| Response | Total time accumulated by the class |
| % load | Share of the total time, with a bar: yellow ≥ 10 %, red ≥ 25 % |
| Calls | Executions (estimated when sampled) |
| R/Call | Average time per execution (yellow ≥ 1 s, red ≥ 10 s) |
| V/M | Variance over mean of the time. `!` ≥ 1 (erratic), `!!` ≥ 10 (very erratic) |
| Item | Label (verb and up to 3 tables, like `pt-query-digest`) followed by the **traits** that tell the query apart: `SELECT orders order_details · select * · 1 join · where customer_id, status · order created_at desc · limit`. Two classes with the same label differ by their traits (`WHERE`, `GROUP BY`, `ORDER BY` columns, joins, `LIMIT`…). Below 100 columns the ID column and the `select` summary are dropped to make room |

With enough height, a **bottom pane** shows the full fingerprint (the query with `?` in place of literals) of the selected row, with its ID. The last row, `MISC`, groups the remaining classes. Move the cursor with `↑↓`/`j k`, `PgUp/PgDn`, `g/G`; `Enter` opens
the detail. With `/` you search text in the fingerprint, label and sample SQL (matches are marked in yellow; `n`/`N`
jump between them). `o` and `1`–`5` change the order, `f` filters.

How to read it: at the top there are usually (a) classes with **many calls** of moderate cost (volume is the problem:
cache, N+1, indexes) and (b) classes with **few, very slow and erratic calls** (high V/M: occasional heavy queries,
locks or bad plans). Sort by `count` (`3`) to see the most frequent ones, by `Query_time:p95` (`2`) for the slowest
«in the worst case» and by `Rows_examined:max` (`4`) for those that read the most rows.

### 3. Class detail

`Enter` on a Profile row. Everything to know about that class, top to bottom:

1. **Header:** label, ID, `Count` (with `[N logged]` when sampled), time and its **% of the load**, date range, QPS
   and concurrency of the class, and the full **fingerprint** with its traits.
2. **Attribute table** with `total/min/max/avg/95%/stddev/median` of each metric; outlier cells are highlighted (see
   below).
3. **Users, hosts and databases** most frequent (top 5).
4. **Latency:** weighted histogram with buckets from 1µs to 10s+; executions of 1 s or more are yellow and those of
   10 s or more are red, marked `<- slow`.
5. **Findings** in yellow, with the real numbers: missing index (rows examined per row returned), lock waits,
   erratic time, high disk reads, full scan / join without index / temp table / filesort with «x of y runs».
6. **Slowest execution** with highlighted SQL (keywords, strings, numbers and comments). With active filters it says
   whether it is approximate or its SQL was not kept (the 3 slowest per class are stored).
7. **`USE <db>; EXPLAIN <sql>;` block**, ready to paste. **`y` copies it** to the clipboard (with an OSC 52 fallback over
   SSH) and **`Enter` copies the whole detail** (items 1 to 7) as plain text, without truncating the SQL. EXPLAIN is
   never truncated.

`↑↓`/`PgUp/PgDn` scroll; `←→` (or `h`/`l`) move to the previous or next class without going back to the Profile;
`Esc` goes back.

### 4. Timeline

Bar chart of the load per interval (total time or calls, `t` toggles). Axis with the start and end time, and below the
chart the reading of the interval under the cursor. With `[` `]` (or `←→`; `{` `}` jump 10) you move the cursor; `m`
marks the start of a range (painted yellow); **`z` zooms** into that range (or the cursor's interval) and the Profile,
the Summary and the charts are recomputed for that range only; `Z` removes the zoom. Use it to ask «what happened at
14:30?»: mark the spike, `z`, go back to the Profile with `Tab` and see which classes caused it.

### 5. Compare

The timeline of the **total** (top) against the one of the **selected class** (bottom), with the same time scale and a
shared cursor. Below the charts it shows how much of the interval's time belongs to that class («x % of the time»).
With `↑↓` you change class without leaving. Use it to check whether a class explains a spike (its bars match the
total's) or is independent of it.

### Pop-up windows

`o` order (attribute and aggregate), `f` filters (database, user, host, flag, table, minimum time, minimum/maximum calls, dates), `?` help, `e`
export (warning that the JSON contains real SQL). All close with `Esc`.

## What is highlighted

So that what matters stands out (yellow = unusual, red = severe; **without color** bold, underline and the `!`/`!!`
markers are used):

- **% of load** of a class (≥ 10 % yellow, ≥ 25 % red), **R/Call** (≥ 1 s, ≥ 10 s) and **V/M** (≥ 1, ≥ 10).
- In the attribute tables (Summary and Detail): **max ≥ 10× the 95 %** (isolated spikes; ≥ 100× is severe),
  **stddev ≥ the mean** (erratic behavior; ≥ 3× severe), average **Rows_examined** ≥ 1,000 with ≥ 20 rows examined
  per row returned (≥ 100 severe), **locks** (`Lock_time`, `InnoDB_rec_lock_wait`) ≥ 20 % of the time (≥ 50 % severe),
  average **InnoDB_IO_r_ops** ≥ 1,000 (≥ 10,000 severe), temp tables on disk and `Merge_passes` > 0.
  If any cell is highlighted, a gray line says so under the table.
- **Histogram:** executions of 1 s or more in yellow, of 10 s or more in red.
- **Findings** and sampling warnings in yellow; search matches in yellow.

## TUI keys

| Key | Action |
|---|---|
| `Tab` / `Shift+Tab` | Switch view: Summary · Profile · Detail · Timeline · Compare |
| `↑↓` / `j k`, `PgUp/PgDn`, `g/G` | Move the cursor or scroll |
| `Enter` | In the Profile, opens the detail of the class under the cursor (in the Detail, copies the EXPLAIN; `←→` change class) |
| `Esc` / `q` | Close a window, go back to the Profile or quit (in the Profile) |
| `o` | Order menu: attribute and aggregate (`←→` changes column, `Enter` applies) |
| Click a header | In the Profile, sorts by that column (`Response`, `Calls`, `R/Call`, `V/M`; `% load` sorts like `Response`): ▼ high to low, and clicking it again ▲ low to high. Also: clicking a row selects it and the wheel scrolls |
| `<` / `>` / `r` | Keyboard equivalent: previous / next sortable column, and reverse the direction |
| `1`–`5` | Shortcuts: `Query_time:sum`, `Query_time:p95`, `count`, `Rows_examined:max`, `Lock_time:sum` |
| `f` | Filters: database, user, host, **table** (type to filter the list, `Enter` toggles), flag set to `Yes` (`Full_scan`…), minimum time, **minimum / maximum calls**, since, until |
| `F` | Remove all filters (they are always shown in the top bar) |
| `i` | Show / hide the hex class ID (Profile column, pane title and Detail); hidden by default |
| `/`, `n`, `N` | Search fingerprint, label and sample SQL (case-insensitive); next/previous |
| `w` | Turn the sampling weights on/off; the active state is always shown top right |
| `[` `]` / `←→`, `{` `}` | Move the timeline cursor (×10 with braces) |
| `m` | Mark the start of a range on the timeline |
| `z` / `Z` | Zoom to the marked range (or the cursor's interval) / remove the zoom; the profile is recomputed |
| `t` | Timeline by total time or by calls |
| `Enter` (in the Detail) | **Copy the whole detail** as text (header, fingerprint, attributes, users/hosts/databases, histogram, findings, sample and EXPLAIN) |
| `y` | Copy only the class's `USE <db>; EXPLAIN <sql>;` (clipboard, with OSC 52 fallback); works in the Detail and in the Profile |
| `e` | Export the current state as JSON (filters and order included), permissions 0600, with a warning |
| `L` | Switch language (Spanish / English) |
| `?` | Help with all the keys |
| `Ctrl-C` | Quit (code 130) |

The mouse is active in the TUI (to click headers): to select text with the mouse hold **Shift** (in macOS iTerm2 and Terminal.app, **Option**); the usual way to copy is `y` or `Enter` in the Detail.

Colors with meaning: red = highest % of load, yellow = findings and warnings. With `NO_COLOR` set no color is used
(states are told apart by bold, underline and reverse video). It is usable from 80×24 and adapts to resizing; the
terminal is always restored on exit, also on a `panic` or Ctrl-C.

## Supported format

MySQL 5.7/8.x, MariaDB and Percona Server (`log_slow_verbosity=full`), with ISO time (`2026-11-27T23:33:55.015659Z`)
or the old format (`240501 10:00:00`); `use db;` before or after `SET timestamp`; multi-line queries; `\r\n` lines;
UTF-8 with replacement of invalid bytes; preamble (`.../mysqld, Version:`, `Tcp port:`, `Time Id Command Argument`,
`DELIMITER`) ignored. A truncated `.gz` gives a clear error, never a `panic`.

Header fields `Name: number` are metrics, except the identifiers `Thread_id`, `Id`, `Log_slow_rate_limit`,
`Last_errno`, `Killed` and `InnoDB_trx_id`. `Name: Yes|No` are flags and only the `Yes` ones are counted.

## Sampling (`Log_slow_rate_limit`)

If the entry declares `Log_slow_rate_limit: N` (N > 1) or `--rate-limit N` is passed, entries with `Query_time` below
`--always-write-time` weigh N and the others 1. The weight applies to **everything**: counts, sums, average,
percentiles, deviation, histogram, users, hosts, databases, flags, QPS and concurrency. The warning «Sampled log
(rate limit N): …» is always shown and, in the detail, `Count 209,386 [35,992 logged]`.

## Differences from `pt-query-digest`

- **Exact percentiles**: `pt-query-digest` approximates them with bucket histograms; here they are the real value that
  satisfies «first value whose cumulative weight ≥ ceil(fraction × total_weight)». The same goes for median,
  deviation and V/M.
- **Automatic sampling weights**: it reads `Log_slow_rate_limit` from the entry itself and scales everything without
  being asked (`--no-weights` turns it off).
- **Dynamic analysis**: every filter, zoom or order re-aggregates in-memory columns in milliseconds; the file is not
  re-read.
- **Plain-language findings** per class (missing index, lock waits, erratic time, disk reads, full scan / temp tables
  / filesort) and a ready-to-paste `USE <db>; EXPLAIN <sql>;` block.
- It does not implement `--review`/`--history` (tables in a database), `--processlist` or the `binlog`/`tcpdump`
  formats.

## Measured performance

Real production log (not in the repo): `slow.log.old.gz` (227 MB) + `slow.log.gz` (40 MB), 864,720 logged entries
(15.3 million estimated queries with the sampling), 2,113 classes, a 14-core Apple Silicon machine.

| | Python reference version | `slowlog` |
|---|---|---|
| Read + analysis (`--no-tui`) | 132 s | 1.0 s |
| Peak RAM | 3.1 GB | 221–232 MB (TUI: 226 MB) |
| Read only (criterion, 10 samples) | – | ≈930 ms |
| Just decompressing `slow.log.old.gz` with `gzip -dc` | – | 0.93 s |
| Refreshing a filter/order in the TUI | – | 1–5 ms (filter + aggregation + order: 1.3 ms) |
| Summary global statistics (16 attributes) | – | 59 ms, in the background (they do not block the refresh) |

Read time is bounded by decompressing the big `.gz` (a `.gz` cannot be decompressed in parallel): `gzip -dc` alone
already takes 0.93 s, almost the same as the whole analysis. The columns take 74 MB (they were 138 MB with `f64`).

The default block size is **1 MB**: with 8 MB blocks peak RAM was 747 MB for the same read time (each thread keeps its
working memory, which grows with the block).

## Known differences from the Python version

Compared on the real log, the total (15,308,957), the unique classes (2,113) and the counts match. Differences:

- **Comments in the fingerprint**: Python removed them in pieces between literals, so a comment with numbers or quotes
  left remnants and split one class into several. Here they are removed in a single pass, outside strings and
  identifiers. On the real log it affects 80 classes (633 executions) that Python groups differently; for all 80,
  Python's fingerprint of the same SQL falls into one of the «Python-only» classes.
- Empty `# Schema:`: Python stored the next key (`Last_errno:`) as the database.
- Label of `TRUNCATE TABLE x`: here `TRUNCATE x` (Python gave `TRUNCATE table`).
- Deviation with variance ≈ 0: Python leaves floating-point noise (e.g. 9e-10) where here it is exactly 0.
- Times are stored in whole seconds (`u32`); the fraction of `# Time:` without `SET timestamp` is truncated.
- The 3 slowest executions of each class are kept (the SQL of the rest is dropped while reading). In the TUI, with
  filters, the sample is the slowest of the selection if its SQL was kept; otherwise the detail says so and shows the
  fingerprint instead of a sample that does not match. With `--no-tui` filters are applied while reading, like Python.
- The result is deterministic: classes ordered by ID and rows in log order, so two runs give exactly the same JSON
  regardless of block size or thread scheduling.
- The interface and reports exist in Spanish and English (`--lang`, `SLOWLOG_LANG`, `L` key); the Python version was
  English only.
- Columns are `u32` (integers) or `u32` in exact microseconds, and widen to `f64` only if a value does not fit; they
  read back identical to what was parsed. `f32` is not used: it would not meet the 1e-9 tolerance of the equivalence
  test.

## Architecture

A workspace with two crates:

- `slowlog-core` (library, no TUI dependency): `parser`, `fingerprint`, `store` (columnar store), `reader` (streaming
  + parallel parsing), `stats`, `analysis` (filters, weights, aggregation, order, detail, timeline, findings),
  `report` (text), `export` (0600 JSON) and `i18n`. `synth` generates deterministic synthetic logs.
- `slowlog` (binary): CLI (`clap`), text mode and TUI (`ratatui` + `crossterm`).

Reading uses one thread per file (a `.gz` is not parallelized when decompressing, but several files do run in
parallel with each other), splits the stream into blocks cut at an entry boundary (`# Time:`) and parses the blocks
in parallel with `rayon`. Events are not stored as objects: the store is parallel vectors per row (class, time,
interned user/host/database, flag mask, `Log_slow_rate_limit` and one compact column per metric). Per class only the
fingerprint, the label and the slowest executions are kept.

## Security

Slow logs and exports contain queries with real data. The program does not print them in debug logs; the exported
JSON is created with 0600 permissions and the TUI warns that the sample SQL contains real literals. Test fixtures are
synthetic (`crates/slowlog-core/tests/fixtures`, generator in `slowlog_core::synth`).

## Tests and benchmark

```sh
cargo test --workspace                                   # parser, fingerprint, statistics, formatting, TUI (TestBackend + insta), language
SLOWLOG_PY_REF=/path/to/database/slowlog cargo test -p slowlog --test equivalence -- --nocapture
# performance test with budgets (read < 20 s, RAM < 400 MB, refresh < 100 ms); release only
cargo test --release -p slowlog --test performance -- --nocapture
SLOWLOG_PERF_FILES=/path/a.log.gz:/path/b.log.gz cargo test --release -p slowlog --test performance -- --nocapture
SLOWLOG_BENCH_FILES=/path/a.log.gz:/path/b.log.gz cargo bench -p slowlog-core   # without the variable it uses a synthetic log
/usr/bin/time -l target/release/slowlog --no-tui --profile-only a.log.gz b.log.gz > /dev/null   # time and RSS (macOS)
```

The equivalence test generates synthetic logs of 50 thousand entries, runs the Python reference version and this one,
and compares class IDs, counts, sums and percentiles with a relative tolerance of 1e-9. It is skipped (with a notice)
if `SLOWLOG_PY_REF` is not set.
