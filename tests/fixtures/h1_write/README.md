# Writer fixtures

Created with the QuestDB 10.1.0 binary (`e11c837f8a169b533540bd6fa57ef3d520b68ad9`)
in an isolated root with WAL disabled, then copied before any Rust writes.

```sql
CREATE TABLE append_probe (ts TIMESTAMP, value LONG)
TIMESTAMP(ts) PARTITION BY NONE;
INSERT INTO append_probe VALUES
  ('2020-01-01T00:00:00.000000Z', 10),
  ('2020-01-01T00:00:01.000000Z', 20);

CREATE TABLE tag_probe (ts TIMESTAMP, site SYMBOL, value LONG)
TIMESTAMP(ts) PARTITION BY NONE;
INSERT INTO tag_probe VALUES
  ('2020-01-01T00:00:00.000000Z', 'north', 10),
  ('2020-01-01T00:00:01.000000Z', 'south', 20);

CREATE TABLE string_probe (ts TIMESTAMP, text STRING)
TIMESTAMP(ts) PARTITION BY NONE;
INSERT INTO string_probe VALUES ('2020-01-01T00:00:00.000000Z', 'seed');

CREATE TABLE varchar_probe (ts TIMESTAMP, text VARCHAR)
TIMESTAMP(ts) PARTITION BY NONE;
INSERT INTO varchar_probe VALUES ('2020-01-01T00:00:00.000000Z', 'seed');
```

The original column files were padded to 4096 bytes after copying; this is
valid QuestDB column-file allocation. The fixture is not one of the read-only
H1/H2 query fixtures.

`string_probe` and `varchar_probe` were opened cross-engine after Rust appended
Unicode text, empty text, and NULL. The VARCHAR fixture also crosses the 9-byte
inline boundary. QuestDB responses are captured under `oracle/`.

`multi_values/db/comments` is a native table written by the Rust server from a
single two-row `INSERT ... VALUES (...), (...)` statement. QuestDB 10.1.0
opened an isolated copy and returned both rows, including the UTF-8 text with a
comma. The complete `/exec` response is `multi_values_oracle.json`; its SQL is
`SELECT id, article_id, body FROM comments ORDER BY id`.

`oracle/recovery_crossopen.json` contains the live QuestDB 10.1.0 responses
after a simulated torn block, recovery and one retry. To produce the four
Rust directories under `target/`, run

```bash
QDB_APPEND_KEEP=1 cargo test -p qdb-storage interrupted_append_restores_torn_committed_pages_before_decoding -- --nocapture
```

Query each directory with the Rust server. Copy the recovered tables to
fresh reference roots before starting QuestDB. Keep `tag_probe` separate
from `append_probe` because both fixtures have table ID 8. For each query
in the capture compare `columns`, `timestamp`, `dataset` and `count`. Never
let both servers write to the same directory.
