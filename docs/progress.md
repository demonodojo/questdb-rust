# Progreso

## Hito actual

H0 y H1 cumplidos. La lectura de `PARTITION BY DAY` de dos días también, el 2026-11-06. El port no está terminado.

## Qué hay

- Referencia fijada: tag `10.1.0`, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`. Detalle en `docs/upstream.md`.
- Inventario medido en `docs/inventory.md`.
- Fixture real `tests/fixtures/h1`: tabla `sensors`, 4 filas, `PARTITION BY NONE`.
- Fixture real `tests/fixtures/h2`: tabla `days`, 4 filas en `2020-01-02` y `2020-01-03.1`, `PARTITION BY DAY`, WAL off. El sufijo `.1` es el name txn de la segunda partición.
- Workspace `qdb-types`, `qdb-platform`, `qdb-storage`, `qdb-sql`, `qdb-server`.
- CLI: `qdb query --data-dir tests/fixtures/h1 --sql "..."`.

## Comandos y resultados

`cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --offline -- -D warnings` y `cargo test --workspace --offline` terminaron con código 0.

Tests que pasaron:

| Crate | Resultado |
| --- | --- |
| qdb-types | 3 ok |
| qdb-platform | 1 ok |
| qdb-storage | 4 ok, incluido `reads_original_sensors_fixture` y `reads_two_day_partitions_including_name_txn_suffix` |
| qdb-sql | 263 ok, incluido `sv_matches_captured_exec` |
| qdb-server | 2 ok (`query_fixture`) |

`tools/run_differential.sh`:

```text
captured-oracle: 3203 queries match tests/fixtures/h1/expected
captured-oracle: 376 queries match tests/fixtures/h2/expected
live-reference: 3579 queries matched row counts against http://127.0.0.1:19011/exec
```

Las salidas de `h1` y de `h2` se capturaron con el servidor vivo, desde `GET /exec`, antes de copiar los directorios. El TSV de `sensors` incluye `NULL`, cadena vacía, `-0.0`, `héllo` y `東京`. El de `days` incluye el símbolo `東京` compartido entre los dos días y el `NULL` de `id`.

`cargo tree -p qdb-server` solo muestra los cinco crates del workspace.

## Limitaciones

- `PARTITION BY NONE` y `DAY`, WAL desactivado, `_meta` versión 426, ficheros de columna sin sufijo de txn.
- Parquet y particiones composite se rechazan.
- La última partición usa `transient_row_count`. El tamaño guardado en su registro puede ser 0.
- `LIMIT`, `ORDER BY`, `JOIN`, `LEFT JOIN`, `RIGHT JOIN`, `FULL JOIN`, `CROSS JOIN`, `AS`, `count()`, `min()`, `max()`, `sum()`, `avg()`, `first()`, `last()`, `count_distinct()`, `concat()`, `||`, `length()`, `lower()`, `upper()`, `left()`, `right()`, `substring()`, `trim()`, `ltrim()`, `rtrim()`, `replace()`, `starts_with()`, `strpos()`, `position()`, `split_part()`, `to_lowercase()`, `to_uppercase()`, `lpad()`, `rpad()`, `quote_ident()`, `length_bytes()`, `size_pretty()`, `abs()`, `round()`, `floor()`, `ceil()`, `ceiling()`, `sign()`, `sqrt()`, `power()`, `ln()`, `log()`, `exp()`, `pi()`, `greatest()`, `least()`, `round_down()`, `round_up()`, `round_half_even()`, `coalesce()`, `nullif()`, `cast()`, `dateadd()`, `datediff()`, `year()`, `month()`, `day()`, `hour()`, `minute()`, `second()`, `millis()`, `micros()`, `nanos()`, `to_utc()`, `to_timezone()`, `to_pg_date()`, `current_schema()`, `current_database()`, `current_user()`, `session_user()`, `current_catalog()`, `version()`, `pg_is_in_recovery()`, `format_type()`, `regexp_replace()`, `current_setting()`, `pg_get_partkeydef()`, `pg_get_expr()`, `netmask()`, `geo_distance_meters()`, `geo_within_radius_latlon()`, `within_radius()`, `within_box()`, `make_geohash()`, `to_uuid()`, `json_extract()`, `to_char()`, `pg_catalog.version()`, `pg_catalog.pg_get_userbyid()`, `pg_catalog.pg_table_is_visible()`, `pg_catalog.age()`, `pg_catalog.current_schema()`, `pg_catalog.current_database()`, `pg_catalog.pg_is_in_recovery()`, `pg_catalog.pg_get_partkeydef()`, `pg_catalog.pg_get_expr()`, `long_sequence()`, `generate_series()`, `day_of_week()`, `week_of_year()`, `date_trunc()`, `timestamp_floor()`, `timestamp_ceil()`, `is_leap_year()`, `days_in_month()`, `to_str()`, `is_end_of_month()`, `day_of_week_sunday_first()`, `to_timestamp()` de un texto numérico o con un patrón constante, `extract()`, `to_date()`, `md5()`, `sha1()`, `sha256()`, `sin()`, `cos()`, `tan()`, `asin()`, `acos()`, `atan()`, `atan2()`, `degrees()`, `radians()`, `cot()`, `typeof()`, `not()`, `stddev()`, `variance()`, `var_pop()`, `stddev_pop()`, `ksum()`, `nsum()`, `approx_count_distinct()`, `string_agg()`, `covar_pop()`, `covar_samp()`, `corr()`, `regr_slope()`, `regr_intercept()`, `regr_r2()`, `stddev_samp()`, `var_samp()`, `bool_and()`, `bool_or()`, `first_not_null()`, `last_not_null()`, `bit_and()`, `bit_or()`, `bit_xor()`, `geomean()`, `skewness()`, `mode()`, `approx_median()`, `approx_percentile()`, `arg_max()`, `arg_min()`, `string_distinct_agg()`, `kurtosis_pop()`, `kurtosis_samp()`, `kurtosis()`, `skewness_pop()`, `vwap()`, `twap()`, `sparkline()`, `weighted_avg()`, `weighted_stddev()`, `weighted_stddev_rel()`, `weighted_stddev_freq()`, `isOrdered()`, `percentile_disc()`, `percentile_cont()`, `skewness_samp()`, `quantile_cont()`, `quantile_disc()`, `glob()`, `ilike()`, `like()`, `switch()`, `bar()`, `haversine_dist_deg()`, `timestamp_sequence()`, `mid()`, `spread()`, `spread_bps()`, `wmid()`, `between()`, `in`, `=`, `<>`, `<`, `>`, `>=`, `<=`, `+`, `-`, `*`, `/`, `%`, `-value`, `~value`, `and`, `or`, `||`, `IS NULL`, `IS NOT NULL`, `BETWEEN`, `NOT BETWEEN`, `LIKE`, `NOT LIKE`, `ILIKE`, `NOT ILIKE`, `~`, `!~`, `&`, `|`, `^`, `=`, `<>`, `!=`, `<`, `>`, `>=`, `<=`, `::string`, `::long`, `::int`, `::double`, `::float`, `::boolean`, `::byte`, `::short`, `::char`, `::symbol`, `::varchar`, `::date`, `::timestamp` y `GROUP BY` de una columna están verificados. Un `SELECT` admite un solo agregado. El resto de SQL no.
- Sin escritura, sin red, sin el resto de tipos ni de SQL.
- BOOLEAN/BYTE/SHORT/CHAR no separan NULL de 0; es el formato upstream.
- Maven no está instalado, así que la suite Java no se ejecutó (`docs/blockers.md`).

## 2026-11-14 — skills del proyecto

Añadidas cuatro skills locales en `.agents/skills/`: `qdb-port`, `qdb-oracle`, `qdb-storage` y `qdb-status`, con guía de uso en `docs/skills.md` y enlace desde `AGENTS.md`. Recogen los procedimientos del repositorio y distinguen la comparación TSV capturada de las cuentas de filas del runner vivo. Este cambio no amplía la compatibilidad del motor.

Comprobaciones de esta sesión:

- `tools/check.sh` terminó con código 0: formato, Clippy y 273 tests.
- El validador `quick_validate.py` de `skill-creator` aceptó las cuatro skills. Se comprobaron además nombres iguales a sus directorios, enlaces locales y ausencia de plantillas pendientes. Los casos de selección de `docs/skills.md` se revisaron manualmente; la activación automática en una sesión nueva de Codex no se probó.
- `mkdir -p target/oracle-tmp` y `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` terminaron con código 0: 3203 consultas de h1 y 376 de h2 coinciden con los TSV capturados. El runner informó `live-reference: NOT RUNNING`; no se ejecutó comparación viva. Log local ignorado: `target/skills-differential.log`.

## 2026-11-14 — `trim` con columna cualificada

`strip_alias_refs` ya quita el alias de tabla de los argumentos de `trim`, como ya hacía para otras funciones de texto. La etiqueta de salida conserva `trim(s.note)`. Se añadió `tests/fixtures/h1/expected/trim_qualified_note.tsv` con la respuesta de QuestDB 10.1.0 para `SELECT trim(s.note) FROM sensors AS s`: columna `STRING`, filas `alpha`, NULL, cadena vacía y `βeta`. El test `trim_matches_captured_exec` consume esa captura y `tools/run_differential.sh` incluye el caso.

Verificación: `tools/check.sh` terminó con código 0 (273 tests). Las tres consultas se observaron por `/exec` en el binario 10.1.0; el runner diferencial terminó con código 0: 3206 consultas h1 y 376 h2 coinciden con capturas. El tramo de referencia viva no estaba activo durante ese runner.

## 2026-11-14 — `ltrim` y `rtrim` con columna cualificada

Las dos funciones usan el mismo recorrido de `Proj::Trim`, así que el arreglo del alias cubre ambas. Se añadieron capturas independientes de `/exec` para `SELECT ltrim(s.note)` y `SELECT rtrim(s.note)` sobre `sensors AS s`. QuestDB declara `STRING` en ambos casos y devuelve `alpha`, NULL, cadena vacía y `βeta`. `ltrim_rtrim_matches_captured_exec` y el runner cubren las salidas.

Verificación: `cargo test -p qdb-sql ltrim_rtrim_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (suite: 273 tests). El runner terminó con código 0: 3206 consultas h1 y 376 h2 coinciden con capturas; el tramo vivo no estaba activo.

## Próxima tarea

## 2026-11-14 — `right` con columna cualificada

Se comprobó `SELECT right(s.note, 2) FROM sensors AS s` contra QuestDB 10.1.0 (`STRING`, encabezado `right(s.note, 2)`, valores `ha`, NULL, cadena vacía y `ta`). La función comparte la ruta `Proj::Side`, que ya quita el alias. Se añadió la captura a `expected/right_qualified_note.tsv`, a `left_right_matches_captured_exec` y al runner diferencial.

Verificación: `cargo test -p qdb-sql right_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (273 tests). El runner confirmó 3207 consultas h1 y 376 h2 contra capturas. La comparación viva no estaba activa.

## 2026-11-14 — `starts_with` con columna cualificada

Se añadió el manejo de `Proj::StartsWith` al retiro del alias de tabla. La captura compara `starts_with(s.note, 'a')` y el prefijo vacío: QuestDB declara `BOOLEAN`; el texto NULL da `false`, y el prefijo vacío devuelve `true` para cadena vacía y `βeta`. El caso está en `starts_with_matches_captured_exec` y en el runner.

Verificación: el test enfocado y `tools/check.sh` terminaron con código 0 (273 tests). El runner terminó con código 0: 3208 consultas h1 y 376 h2 coinciden con capturas; comparación viva no activa.

## Próxima tarea

## 2026-11-14 — `replace` con columna cualificada

Se añadió el manejo de `Proj::Replace` al retiro del alias. `/exec` confirma `STRING`, encabezado `replace(s.note, 'a', 'A')` y los valores `AlphA`, NULL, cadena vacía y `βetA`. La captura está en `rep_qualified_note.tsv`; `replace_matches_captured_exec` y el runner diferencial la comprueban.

Verificación: `cargo test -p qdb-sql replace_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (273 tests). El runner terminó con código 0: 3209 consultas h1 y 376 h2 coinciden con capturas; no había referencia viva activa.

## Próxima tarea

## 2026-11-14 — `regexp_replace` con columna cualificada

Se añadió el retiro del alias para todos los argumentos de `Proj::RegexpReplace`. `/exec` confirma `STRING`, encabezado `regexp_replace(s.note, 'a', 'A')` y las filas `AlphA`, NULL, cadena vacía y `βetA`. El caso tiene captura y regresión en `rr_matches_captured_exec`, además del runner.

Verificación: `cargo test -p qdb-sql rr_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (273 tests). El runner terminó con código 0: 3210 consultas h1 y 376 h2 coinciden con capturas; no había referencia viva activa.

## Próxima tarea

## 2026-11-14 — `strpos` con columna cualificada

Se añadió el retiro del alias para `Proj::StrPos`. `/exec` confirmó tipo `INT`, encabezados cualificados y las posiciones para `strpos(s.note, 'a')` y `strpos(s.note, '')`: `1/1`, NULL/NULL, `0/1` y `4/1`. La captura `sp_qualified_note.tsv` está en el test y el runner diferencial.

Verificación: `cargo test -p qdb-sql strpos_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (273 tests). El runner terminó con código 0: 3211 consultas h1 y 376 h2 coinciden con capturas; no había referencia viva activa.

## Próxima tarea

## 2026-11-14 — `position` con columna cualificada

Se reutilizó la ruta `Proj::StrPos`, ya cubierta para aliases. La sintaxis soportada por este parser y verificada contra QuestDB es `position(s.note, 'a')`; el caso captura también la búsqueda vacía. `/exec` declara `INT` y devuelve `1/1`, NULL/NULL, `0/1` y `4/1`. Se añadió a `strpos_matches_captured_exec` y a los dos tramos de h1 del runner.

Verificación: `cargo test -p qdb-sql strpos_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (273 tests). El runner terminó con código 0: 3212 consultas h1 y 376 h2 coinciden con capturas; no había referencia viva activa.

## Próxima tarea

## 2026-11-14 — `split_part` con columna cualificada

Se añadió el retiro del alias a los argumentos de `Proj::SplitPart`. `/exec` confirmó dos columnas `STRING`, `split_part(s.note, 'a', 1)` y `(s.note, 'a', 2)`, con filas `('', 'lph')`, `(NULL, NULL)`, `('', '')` y `('βet', '')`. Se añadió la captura `part_qualified_note.tsv` al test y al runner.

Verificación: `cargo test -p qdb-sql split_part_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (273 tests). El runner terminó con código 0: 3213 consultas h1 y 376 h2 coinciden con capturas; la comparación viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `quote_ident` con columna cualificada

Se añadió el retiro del alias para el argumento de `Proj::QuoteIdent`. `/exec` confirma tipo `STRING`, encabezado `quote_ident(s.note)` y valores `alpha`, NULL, cadena vacía y `βeta`. La captura está en `qi_qualified_note.tsv`, consumida por `quote_ident_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql quote_ident_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (273 tests). El runner terminó con código 0: 3214 consultas h1 y 376 h2 coinciden con capturas; no había referencia viva activa.

## Próxima tarea

## 2026-11-14 — `size_pretty` con columna cualificada

Se añadió el retiro del alias para `Proj::SizePretty`. `/exec` confirma tipo `STRING`, encabezado `size_pretty(s.id)` y valores `1.0 B`, `2.0 B`, NULL y `-0.0 EiB`. El caso quedó capturado en `sz_qualified_id.tsv` y agregado al test y runner.

Verificación: `cargo test -p qdb-sql size_pretty_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (273 tests). El runner terminó con código 0: 3215 consultas h1 y 376 h2 coinciden con capturas; la comparación viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `abs` con columna cualificada

Se añadió el retiro del alias para `Proj::Abs`. `/exec` confirma tipo `LONG`, encabezado `abs(s.id)` y valores `1`, `2`, NULL y `1`. La captura `abs_qualified_id.tsv` está cubierta por el test y el runner.

Verificación: `cargo test -p qdb-sql abs_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (273 tests). El runner terminó con código 0: 3216 consultas h1 y 376 h2 coinciden con capturas; la comparación viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `round` con columna cualificada

Se añadió el retiro del alias para los argumentos de `Proj::Round`. `/exec` confirma `DOUBLE`, encabezado `round(s.reading)` y valores `2.0`, NULL, `0.0`, `0.0`; el `-0.0` de entrada da `0.0`. La captura está cubierta en el test y el runner.

Verificación: `cargo test -p qdb-sql round_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (273 tests). El runner terminó con código 0: 3217 consultas h1 y 376 h2 coinciden con capturas; no había referencia viva activa.

## Próxima tarea

## 2026-11-14 — `round_down` con columna cualificada

`strip_alias_refs` ahora elimina el alias de tabla en los argumentos de `Proj::RoundDown`. `/exec` confirmó tipo `DOUBLE`, encabezado `round_down(s.reading, 1)`, NULL en la segunda fila y conservación de `-0.0` en la cuarta. La captura `rdn_qualified_reading.tsv` se consume desde `round_down_matches_captured_exec` y `tools/run_differential.sh`.

Verificación: `cargo test -p qdb-sql round_down_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3218 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `round_up` con columna cualificada

`strip_alias_refs` también elimina el alias en los argumentos de `Proj::RoundUp`. `/exec` confirmó tipo `DOUBLE`, encabezado `round_up(s.reading, 1)`, NULL en la segunda fila y conservación de `-0.0` en la cuarta. La captura `rup_qualified_reading.tsv` se consume desde `round_up_matches_captured_exec` y `tools/run_differential.sh`.

Verificación: `cargo test -p qdb-sql round_up_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3219 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `round_half_even` con columna cualificada

`strip_alias_refs` ahora procesa los argumentos de `Proj::RoundHalfEven`. `/exec` confirmó tipo `DOUBLE`, encabezado `round_half_even(s.reading, 1)`, NULL en la segunda fila y `-0.0` en las dos últimas. La captura `rhe_qualified_reading.tsv` se consume desde `round_half_even_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql round_half_even_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3220 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `greatest` con columnas cualificadas

`strip_alias_refs` retira el alias de cada argumento de `Proj::Greatest`. `/exec` confirmó tipo `DOUBLE`, encabezado `greatest(s.reading, s.score)`, NULL en la segunda fila y `-0.0` en la última. La captura `gt_qualified_reading_score.tsv` se consume desde `greatest_matches_captured_exec` y el runner diferencial.

Verificación: `cargo test -p qdb-sql greatest_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3221 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `least` con columnas cualificadas

`strip_alias_refs` también retira el alias de los argumentos de `Proj::Least`. `/exec` confirmó tipo `DOUBLE`, encabezado `least(s.reading, s.score)`, NULL en la segunda fila y resultados `0.0` y `-1.5` en las últimas filas. La captura `ls_qualified_reading_score.tsv` se consume desde `least_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql least_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3222 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `coalesce` con columnas cualificadas

`strip_alias_refs` ahora elimina los alias de los argumentos de `Proj::Coalesce`. `/exec` confirmó tipo `DOUBLE`, encabezado `coalesce(s.reading, s.score)`, NULL en la segunda fila y conservación de `-0.0` en la última. La captura `ca_qualified_reading_score.tsv` se consume desde `coalesce_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql coalesce_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3223 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `nullif` con columnas cualificadas

`strip_alias_refs` ahora retira el alias de los argumentos de `Proj::NullIf`. `/exec` confirmó tipo `DOUBLE`, encabezado `nullif(s.reading, s.score)`, NULL cuando los dos valores son iguales y `-0.0` en la última fila. La captura `ni_qualified_reading_score.tsv` se consume desde `nullif_matches_captured_exec` y el runner diferencial.

Verificación: `cargo test -p qdb-sql nullif_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3224 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `glob`, `like` e `ilike` con columna cualificada

Se añadieron las referencias cualificadas de `Proj::Glob`, `Proj::Like` y `Proj::Ilike` a `strip_alias_refs`, con capturas `/exec` para `s.note`. QuestDB devuelve los encabezados `s.note like 'a%'` y `s.note ilike 'A%'`. La comparación reveló que el port rotulaba las llamadas `ilike(...)` con sintaxis de función; se ajustó el rótulo a la forma `valor ilike patrón` que usa QuestDB y se corrigieron los encabezados capturados afectados en h1 y h2.

Verificación: las pruebas focales `glob_matches_captured_exec`, `like_matches_captured_exec` e `ilike_matches_captured_exec` pasan; `tools/check.sh` terminó con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3227 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa en el runner. Los casos cualificados y las variantes ILIKE normalizadas se contrastaron directamente con `/exec`.

## Próxima tarea

## 2026-11-14 — `switch` con columna cualificada

`strip_alias_refs` ahora elimina alias en los argumentos de `Proj::Switch`. `/exec` confirmó tipo `STRING`, encabezado `switch(s.id, 1, 'one', 'other')`, y valores `one`, `other`, `other`, `other`. La captura `sx_qualified_id.tsv` se verifica en `switch_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql switch_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3228 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `bar` con columna cualificada

`strip_alias_refs` elimina el alias de los argumentos de `Proj::Bar`. `/exec` confirmó tipo `VARCHAR`, encabezado `bar(s.flags, 0, 42, 4)` y valores `▉`, NULL, cadena vacía y `████`. La captura `bn_qualified_flags.tsv` se verifica en `bar_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql bar_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3229 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `timestamp_sequence` con columna inicial cualificada

`strip_alias_refs` elimina el alias de los argumentos de `Proj::TimestampSequence`. `/exec` confirmó tipo `TIMESTAMP`, encabezado `timestamp_sequence(s.ts, 1)` y una secuencia que avanza un microsegundo por fila desde `s.ts`. El caso está capturado en `tq_qualified_ts.tsv`, cubierto por `timestamp_sequence_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql timestamp_sequence_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3230 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `lpad` con columna cualificada

`strip_alias_refs` retira el alias de los argumentos de `Proj::Pad`. `/exec` confirmó tipo `STRING`, encabezado `lpad(s.note, 5, '_')`, NULL conservado y relleno de `''` y `βeta` como `_____` y `_βeta`. La captura `lp_qualified_note.tsv` se consume desde `pad_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql pad_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3231 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `rpad` con columna cualificada

La cobertura de `Proj::Pad` incluye ahora ambas direcciones. `/exec` confirmó tipo `STRING`, encabezado `rpad(s.note, 5, '_')`, NULL conservado y salida `_____` y `βeta_` para los valores vacío y Unicode. La captura `rp_qualified_note.tsv` se verifica desde `pad_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql pad_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3232 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `dateadd` con timestamp cualificado

`strip_alias_refs` elimina el alias de los argumentos de `Proj::DateAdd`. `/exec` confirmó tipo `TIMESTAMP`, encabezado `dateadd('d', 1, s.ts)` y desplazamiento de un día que conserva microsegundos. La captura `da_qualified_ts.tsv` se consume desde `dateadd_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql dateadd_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3233 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `datediff` con timestamps cualificados

`strip_alias_refs` elimina alias de los argumentos de `Proj::DateDiff`. `/exec` confirmó tipo `LONG`, encabezado `datediff('d', s.ts, s.ts)` y cuatro ceros para timestamps iguales. La captura `df_qualified_ts.tsv` se verifica desde `datediff_matches_captured_exec` y el runner diferencial.

Verificación: `cargo test -p qdb-sql datediff_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3234 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `year` con timestamp cualificado

`strip_alias_refs` elimina alias de los argumentos de `Proj::Year`. `/exec` confirmó tipo `INT`, encabezado `year(s.ts)` y valor 2020 en las cuatro filas. La captura `yr_qualified_ts.tsv` se verifica desde `year_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql year_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3235 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `month` con timestamp cualificado

`strip_alias_refs` elimina alias de los argumentos de `Proj::Month`. `/exec` confirmó tipo `INT`, encabezado `month(s.ts)` y valor 1 en las cuatro filas. La captura `mo_qualified_ts.tsv` está cubierta por `month_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql month_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3236 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `day` con timestamp cualificado

`strip_alias_refs` elimina alias de los argumentos de `Proj::Day`. `/exec` confirmó tipo `INT`, encabezado `day(s.ts)` y valor 2 en las cuatro filas. La captura `dy_qualified_ts.tsv` se verifica desde `day_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql day_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3237 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## 2026-11-14 — Partes de tiempo con timestamp cualificado

`strip_alias_refs` cubre `Proj::Hour`, `Minute`, `Second`, `Millis`, `Micros` y `Nanos`. `/exec` confirmó tipo `INT`; los valores son hora 3, minuto 4, segundos 5–8, y milisegundos, microsegundos y nanosegundos 0 en este fixture. Las capturas `_qualified_ts.tsv` de cada función se prueban y se comparan desde el runner.

Verificación: las seis pruebas focales terminaron con código 0; `tools/check.sh` terminó con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3243 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `day_of_week` con timestamp cualificado

`strip_alias_refs` elimina el alias de `Proj::DayOfWeek`. `/exec` confirmó tipo `INT`, encabezado `day_of_week(s.ts)` y valor 4 para jueves (lunes = 1). La captura `dw_qualified_ts.tsv` está cubierta por `day_of_week_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql day_of_week_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3244 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `week_of_year` con timestamp cualificado

`strip_alias_refs` retira el alias de `Proj::WeekOfYear`. `/exec` confirmó tipo `INT`, encabezado `week_of_year(s.ts)` y semana 1 para las cuatro filas. La captura `wy_qualified_ts.tsv` se verifica en `week_of_year_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql week_of_year_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3245 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `date_trunc` con timestamp cualificado

`strip_alias_refs` retira el alias de los argumentos de `Proj::DateTrunc`. `/exec` confirmó tipo `TIMESTAMP`, encabezado `date_trunc('day', s.ts)` y truncamiento de cada fila a medianoche UTC del mismo día. La captura `dt_qualified_ts.tsv` se verifica en `date_trunc_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql date_trunc_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3246 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `timestamp_floor` con timestamp cualificado

`strip_alias_refs` retira el alias de `Proj::TimestampFloor`. `/exec` confirmó tipo `TIMESTAMP`, encabezado `timestamp_floor('d', s.ts)` y truncamiento a medianoche UTC. La captura `tf_qualified_ts.tsv` se verifica en `timestamp_floor_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql timestamp_floor_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3247 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `timestamp_ceil` con timestamp cualificado

`strip_alias_refs` retira el alias de `Proj::TimestampCeil`. `/exec` confirmó tipo `TIMESTAMP`, encabezado `timestamp_ceil('d', s.ts)` y redondeo de cada timestamp del fixture a la medianoche del día siguiente. La captura `tc_qualified_ts.tsv` se verifica desde `timestamp_ceil_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql timestamp_ceil_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3248 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `is_leap_year` con timestamp cualificado

`strip_alias_refs` retira el alias de `Proj::IsLeapYear`. `/exec` confirmó tipo `BOOLEAN`, encabezado `is_leap_year(s.ts)` y `true` en todas las filas del año 2020. La captura `ly_qualified_ts.tsv` se verifica en `is_leap_year_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql is_leap_year_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3249 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `days_in_month` con timestamp cualificado

`strip_alias_refs` retira el alias de `Proj::DaysInMonth`. `/exec` confirmó tipo `INT`, encabezado `days_in_month(s.ts)` y 31 días en todas las filas de enero. La captura `dm_qualified_ts.tsv` se verifica en `days_in_month_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql days_in_month_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3250 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `is_end_of_month` con timestamp cualificado

`strip_alias_refs` retira el alias de `Proj::IsEndOfMonth`. `/exec` confirmó tipo `BOOLEAN`, encabezado `is_end_of_month(s.ts)` y `false` para las cuatro fechas de enero 2. La captura `em_qualified_ts.tsv` se verifica en `is_end_of_month_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql is_end_of_month_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3251 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `day_of_week_sunday_first` con timestamp cualificado

`strip_alias_refs` elimina el alias de `Proj::DayOfWeekSundayFirst`. `/exec` confirmó tipo `INT`, encabezado `day_of_week_sunday_first(s.ts)` y valor 5 para jueves (domingo = 1). La captura `ds_qualified_ts.tsv` se verifica desde `day_of_week_sunday_first_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql day_of_week_sunday_first_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3252 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `to_utc` con timestamp cualificado

`strip_alias_refs` retira el alias de los argumentos de `Proj::ToUtc`. `/exec` confirmó tipo `TIMESTAMP`, encabezado `to_utc(s.ts, 'UTC')` y los mismos instantes en UTC. La captura `uc_qualified_ts.tsv` está cubierta por `uc_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql uc_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3253 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `to_timezone` con timestamp cualificado

`strip_alias_refs` retira el alias de los argumentos de `Proj::ToTimezone`. `/exec` confirmó tipo `TIMESTAMP`, encabezado `to_timezone(s.ts, 'Europe/Madrid')` y hora mostrada adelantada una hora en enero. La captura `tz_qualified_ts.tsv` se verifica desde `tz_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql tz_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3254 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## Próxima tarea

## 2026-11-14 — `to_pg_date` con texto cualificado

La consulta candidata con timestamp fue rechazada por QuestDB (`TIMESTAMP` no encaja); se probó el tipo real admitido, `STRING`. `strip_alias_refs` elimina alias de `Proj::ToPgDate`. `/exec` confirmó tipo `DATE`, encabezado `to_pg_date(s.note)` y NULL para los cuatro textos del fixture. La captura `pg_qualified_note.tsv` se verifica desde `pg_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql pg_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). El runner terminó con código 0: 3255 consultas h1 y 376 h2 coinciden con capturas; la referencia viva no estaba activa.

## 2026-11-14 — `to_date` con texto cualificado

`strip_alias_refs` retira el alias de `Proj::ToDate`. La respuesta viva de `/exec` para `SELECT to_date(s.note, 'yyyy-MM-dd') FROM sensors AS s ORDER BY s.id` declaró tipo `DATE`, encabezado `to_date(s.note, 'yyyy-MM-dd')` y cuatro NULL; los valores de `note` del fixture no son fechas. La salida de fecha válida conserva el formato ya capturado en `td_date.tsv` (`2020-01-02T00:00:00.000Z`). La captura `td_qualified_note.tsv` se verifica en `to_date_matches_captured_exec` y el runner.

Verificación: `cargo test -p qdb-sql to_date_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). `git diff --check` pasó. El runner terminó con código 0: 3256 consultas h1 y 376 h2 coinciden con capturas; la comparación viva no se ejecutó.

## Próxima tarea

## 2026-11-14 — `to_str` con timestamp cualificado

`strip_alias_refs` retira el alias de `Proj::ToStr`. La respuesta viva de `/exec` para `SELECT to_str(s.ts, 'yyyy-MM-dd HH:mm:ss.SSSUUU') FROM sensors AS s ORDER BY s.ts` declaró tipo `STRING`, encabezado `to_str(s.ts, 'yyyy-MM-dd HH:mm:ss.SSSUUU')` y las cuatro marcas `2020-01-02 03:04:05.000000` a `2020-01-02 03:04:08.000000`. La captura `tostr_qualified_ts.tsv` se verifica en `to_str_matches_captured_exec` y el runner.

Verificación: antes del arreglo, la regresión falló con `Invalid column: s.ts`; después, `cargo test -p qdb-sql to_str_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). `git diff --check` pasó. El runner terminó con código 0: 3257 consultas h1 y 376 h2 coinciden con capturas; la comparación viva no se ejecutó.

## Próxima tarea

## 2026-11-14 — `to_timestamp` con texto cualificado y patrón

`strip_alias_refs` retira el alias de `Proj::ToTimestamp`. La respuesta viva de `/exec` para `SELECT to_timestamp(s.note, 'yyyy-MM-dd') FROM sensors AS s ORDER BY s.id` declaró tipo `TIMESTAMP`, encabezado `to_timestamp(s.note, 'yyyy-MM-dd')` y cuatro NULL; ninguno de los textos del fixture coincide con el patrón. Las fechas válidas y su formato UTC se cubren por separado en `tp_date.tsv`. La captura `tp_qualified_note.tsv` se verifica en `to_timestamp_format_matches_captured_exec` y el runner.

Verificación: antes del arreglo, la regresión falló con `Invalid column: s.note`; después, `cargo test -p qdb-sql to_timestamp_format_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). `git diff --check` pasó. El runner terminó con código 0: 3258 consultas h1 y 376 h2 coinciden con capturas; la comparación viva no se ejecutó.

## Próxima tarea

## 2026-11-14 — `extract` con timestamp cualificado

`strip_alias_refs` elimina el alias de `ExtractExpr.arg` cuando es una columna. La respuesta viva de `/exec` para `SELECT extract(year FROM s.ts) FROM sensors AS s ORDER BY s.ts` declaró tipo `INT`, encabezado normalizado `extract(year, s.ts)` y valor `2020` en las cuatro filas. La captura `xt_qualified_ts.tsv` se verifica en `extract_matches_captured_exec` y el runner.

Verificación: antes del arreglo, la regresión falló con `Invalid column: s.ts`; después, `cargo test -p qdb-sql extract_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). `git diff --check` pasó. El runner terminó con código 0: 3259 consultas h1 y 376 h2 coinciden con capturas; la comparación viva no se ejecutó.

## Próxima tarea

## 2026-11-14 — firma candidata de `to_char` descartada

La consulta `SELECT to_char(s.ts, 'yyyy-MM-dd') FROM sensors AS s ORDER BY s.ts` fue rechazada por QuestDB 10.1.0 con el error `wrong number of arguments for function to_char; expected: 1, provided: 2`. No se añade esa forma; la función `to_char` probada en el port es el conversor binario de un argumento.

## 2026-11-14 — `typeof` con columna cualificada

`strip_alias_refs` retira el alias de los argumentos de `Proj::Typeof`. La respuesta viva de `/exec` para `SELECT typeof(s.ts) FROM sensors AS s ORDER BY s.ts` declaró tipo de salida `STRING`, encabezado `typeof(s.ts)` y `TIMESTAMP` en las cuatro filas. La captura `ty_qualified_ts.tsv` se verifica en `typeof_matches_captured_exec` y el runner.

Verificación: antes del arreglo, la regresión falló con `Invalid column: s.ts`; después, `cargo test -p qdb-sql typeof_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). `git diff --check` pasó. El runner terminó con código 0: 3260 consultas h1 y 376 h2 coinciden con capturas; la comparación viva no se ejecutó.

## Próxima tarea

## 2026-11-14 — `json_extract` con texto cualificado y alias

`strip_alias_refs` elimina el alias de los argumentos de `Proj::JsonExtract`. `/exec` confirmó tipo `VARCHAR`, encabezado `json_extract(s.tag, '$')` y filas NULL, NULL, NULL, `0123456789ABCDEF`. El último valor evidenció que QuestDB conserva un texto completo que empieza por dígitos aunque el parser de JSON pueda leer un prefijo numérico; `extract_json_varchar` ahora devuelve el texto entero si tras ese prefijo queda contenido no blanco. `/exec` también confirmó `json_extract('123abc', '$')` → `123abc`. Las capturas `je_qualified_tag.tsv` y `je_num_suffix.tsv` se verifican en `je_matches_captured_exec` y el runner.

Verificación: la regresión primero falló por `Invalid column: s.tag` y, tras retirar el alias, detectó la discrepancia `0123456789` frente a `0123456789ABCDEF`; ambos casos pasan con el arreglo. `cargo test -p qdb-sql je_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). `git diff --check` pasó. El runner terminó con código 0: 3262 consultas h1 y 376 h2 coinciden con capturas; la comparación viva no se ejecutó.

## Próxima tarea

## 2026-11-14 — `typeof(json_extract(...))` con alias anidado

Dentro de `Proj::Typeof`, `strip_alias_refs` también elimina el alias de las columnas en `TypeofExpr.json.args`. La respuesta viva de `/exec` para `SELECT typeof(json_extract(s.tag, '$')) FROM sensors AS s ORDER BY s.ts` declaró tipo de salida `VARCHAR`, encabezado `typeof(json_extract(s.tag, '$'))` y `VARCHAR` en las cuatro filas. La captura `ty_json_qualified_tag.tsv` se verifica en `typeof_matches_captured_exec` y el runner.

Verificación: antes del arreglo, la regresión falló con `Invalid column: s.tag`; después, `cargo test -p qdb-sql typeof_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). `git diff --check` pasó. El runner terminó con código 0: 3263 consultas h1 y 376 h2 coinciden con capturas; la comparación viva no se ejecutó.

## Próxima tarea

## 2026-11-14 — `typeof(to_uuid(...))` con alias anidado

Dentro de `Proj::Typeof`, `strip_alias_refs` también retira el alias de `TypeofExpr.uuid.args`. La respuesta viva de `/exec` para `SELECT typeof(to_uuid(s.id, s.id)) FROM sensors AS s ORDER BY s.ts` declaró tipo de salida `STRING`, encabezado `typeof(to_uuid(s.id, s.id))` y `UUID` en las cuatro filas. La captura `ty_uuid_qualified_id.tsv` se verifica en `typeof_matches_captured_exec` y el runner.

Verificación: antes del arreglo, la regresión falló con `Invalid column: s.id`; después, `cargo test -p qdb-sql typeof_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). `git diff --check` pasó. El runner terminó con código 0: 3264 consultas h1 y 376 h2 coinciden con capturas; la comparación viva no se ejecutó.

## Próxima tarea

## 2026-11-14 — `typeof(make_geohash(...))` con alias anidado

Dentro de `Proj::Typeof`, `strip_alias_refs` también elimina el alias de las columnas en `TypeofExpr.geohash.args`. La respuesta viva de `/exec` para `SELECT typeof(make_geohash(s.reading, 41.0, 5)) FROM sensors AS s ORDER BY s.ts` declaró tipo de salida `STRING`, encabezado `typeof(make_geohash(s.reading, 41.0, 5))` y `GEOHASH(1c)` en las cuatro filas. La captura `ty_geohash_qualified_reading.tsv` se verifica en `typeof_matches_captured_exec` y el runner.

Verificación: antes del arreglo, la regresión falló con `Invalid column: s.reading`; después, `cargo test -p qdb-sql typeof_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). `git diff --check` pasó. El runner terminó con código 0: 3265 consultas h1 y 376 h2 coinciden con capturas; la comparación viva no se ejecutó.

## Próxima tarea

## 2026-11-14 — `typeof(to_char(from_base64(...)))` con alias anidado

Dentro de `Proj::Typeof`, `strip_alias_refs` retira el alias de `TypeofExpr.to_char.args` y también del argumento de `FromBase64Expr` que contiene. La respuesta viva de `/exec` para `SELECT typeof(to_char(from_base64(s.tag))) FROM sensors AS s ORDER BY s.ts` declaró tipo de salida `STRING`, encabezado `typeof(to_char(from_base64(s.tag)))` y `STRING` en las cuatro filas. La captura `ty_to_char_qualified_tag.tsv` se verifica en `typeof_matches_captured_exec` y el runner.

Verificación: antes del arreglo, la regresión falló con `Invalid column: s.tag`; después, `cargo test -p qdb-sql typeof_matches_captured_exec --offline` y `tools/check.sh` terminaron con código 0 (263 tests de qdb-sql). `git diff --check` pasó. El runner terminó con código 0: 3266 consultas h1 y 376 h2 coinciden con capturas; la comparación viva no se ejecutó.

## Próxima tarea

Añadir `pg_catalog.pg_get_userbyid(s.flags)` con alias; verificar nombre, tipo y valor frente a `/exec`.

## 2026-11-14 — `pg_catalog.pg_get_userbyid` con alias

`strip_alias_refs` ahora elimina el alias de tabla de las columnas en los argumentos de `PgGetUserByIdExpr`. La respuesta viva de QuestDB 10.1.0 para `SELECT pg_catalog.pg_get_userbyid(s.flags) FROM sensors AS s ORDER BY s.ts` declaró el encabezado `pg_catalog.pg_get_userbyid(s.flags)`, tipo `STRING`, cuatro filas y el valor `public` en cada una. Se guardó la respuesta JSON completa en `target/pg_get_userbyid_qualified_flags.json`; la captura TSV `ub_qualified_flags.tsv` se comprueba en `ub_matches_captured_exec` y en el runner diferencial.

Verificación: antes del arreglo, la regresión falló con `Invalid column: s.flags`; después, `cargo test -p qdb-sql ub_matches_captured_exec --offline`, `tools/check.sh` y `git diff --check` terminaron con código 0 (263 pruebas de `qdb-sql`). El runner comparó 3267 consultas h1 y 376 h2 con capturas; su comparación viva por conteo no se ejecutó. La respuesta completa de `/exec` quedó guardada en `target/pg_get_userbyid_qualified_flags.json`. La identidad verificada del oráculo es QuestDB 10.1.0, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.

## Próxima tarea

Añadir `pg_catalog.pg_table_is_visible(s.flags)` con alias; verificar nombre, tipo y valor frente a `/exec`.

## 2026-11-14 — `pg_catalog.pg_table_is_visible` con alias

`strip_alias_refs` también elimina el alias de tabla de las columnas en los argumentos de `PgTableIsVisibleExpr`. La respuesta viva de QuestDB 10.1.0 para `SELECT pg_catalog.pg_table_is_visible(s.flags) FROM sensors AS s ORDER BY s.ts` declaró el encabezado `pg_catalog.pg_table_is_visible(s.flags)`, tipo `BOOLEAN`, cuatro filas y `true` en cada una. La respuesta JSON completa se guardó en `target/pg_table_is_visible_qualified_flags.json`; la captura `tv_qualified_flags.tsv` se comprueba en `tv_matches_captured_exec` y en el runner diferencial.

Verificación: antes del arreglo, la regresión falló con `Invalid column: s.flags`; después, `cargo test -p qdb-sql tv_matches_captured_exec --offline` y `git diff --check` terminaron con código 0. La identidad del oráculo coincide con QuestDB 10.1.0, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.

El runner volvió a pasar con 3268 capturas h1 y 376 h2; su comprobación viva de conteos no encontró el servidor activo. La respuesta completa de `/exec` quedó guardada en `target/pg_table_is_visible_qualified_flags.json`.

## Próxima tarea

Añadir `pg_catalog.age(s.id)` con alias; verificar nombre, tipo y valor frente a `/exec`.

## 2026-11-14 — `pg_catalog.age` con alias

`strip_alias_refs` también retira el alias de las columnas de los argumentos de `PgAgeExpr`. La respuesta viva de QuestDB 10.1.0 para `SELECT pg_catalog.age(s.id) FROM sensors AS s ORDER BY s.ts` declaró encabezado `pg_catalog.age(s.id)`, tipo `LONG`, cuatro filas y el valor `0` en cada una. La respuesta completa se guardó en `target/pg_age_qualified_id.json`; la captura `ag_qualified_id.tsv` se comprueba en `ag_matches_captured_exec` y en el runner diferencial.

Verificación: antes del arreglo, el test falló con `Invalid column: s.id`; después, `cargo test -p qdb-sql ag_matches_captured_exec --offline`, `tools/check.sh` (263 pruebas de `qdb-sql`), el runner y `git diff --check` terminaron con código 0. El runner comparó 3269 consultas h1 y 376 h2 con capturas; su comprobación viva de conteos no encontró el servidor activo. Oráculo: QuestDB 10.1.0, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.

## Próxima tarea

Añadir `pg_catalog.pg_get_expr(s.note, s.flags)` con alias; verificar nombre, tipo y valor frente a `/exec`.

## 2026-11-14 — `pg_catalog.pg_get_expr` con argumentos cualificados y alias

`strip_alias_refs` también normaliza los argumentos de `PgGetExprExpr`, incluidos ambos nombres de columna. La respuesta de QuestDB 10.1.0 para `SELECT pg_catalog.pg_get_expr(s.note, s.flags) FROM sensors AS s ORDER BY s.ts` declaró encabezado `pg_catalog.pg_get_expr(s.note, s.flags)`, tipo `STRING`, cuatro filas y NULL en cada una. La respuesta completa está guardada en `target/pg_get_expr_qualified_args.json`; `ge_qualified_args.tsv` se comprueba en `ge_matches_captured_exec` y en el runner diferencial.

Verificación: antes del arreglo, la regresión falló con `Invalid column: s.note`; después, `cargo test -p qdb-sql ge_matches_captured_exec --offline`, `tools/check.sh` (263 pruebas de `qdb-sql`), el runner y `git diff --check` terminaron con código 0. El runner comparó 3270 consultas h1 y 376 h2 con capturas; no ejecutó la comparación viva de conteos. Oráculo: QuestDB 10.1.0, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.

## Próxima tarea

Añadir `pg_catalog.pg_get_partkeydef(s.flags)` con alias; verificar nombre, tipo y valor frente a `/exec`.

## 2026-11-14 — `pg_catalog.pg_get_partkeydef` con alias

`strip_alias_refs` también retira el alias de las columnas en `PgGetPartKeyDefExpr.args`. La respuesta de QuestDB 10.1.0 para `SELECT pg_catalog.pg_get_partkeydef(s.flags) FROM sensors AS s ORDER BY s.ts` declaró encabezado `pg_catalog.pg_get_partkeydef(s.flags)`, tipo `STRING`, cuatro filas y NULL en cada una. La respuesta completa está en `target/pg_get_partkeydef_qualified_flags.json`; `kf_qualified_flags.tsv` se comprueba en `kf_matches_captured_exec` y en el runner diferencial.

Verificación: antes del arreglo, el test falló con `Invalid column: s.flags`; después, `cargo test -p qdb-sql kf_matches_captured_exec --offline`, `tools/check.sh` (263 pruebas de `qdb-sql`), el runner y `git diff --check` terminaron con código 0. El runner comparó 3271 consultas h1 y 376 h2 con capturas; no ejecutó la comparación viva por conteo. Oráculo: QuestDB 10.1.0, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.

## Próxima tarea

Verificar `pg_catalog.pg_get_expr(s.note, s.flags, s.ok)` para cubrir el tercer argumento opcional cualificado frente a `/exec`.

## 2026-11-14 — `pg_catalog.pg_get_expr` con tercer argumento cualificado

La regresión amplía `ge_matches_captured_exec` para cubrir los dos argumentos obligatorios y el tercero opcional con alias de tabla. La respuesta de QuestDB 10.1.0 para `SELECT pg_catalog.pg_get_expr(s.note, s.flags, s.ok) FROM sensors AS s ORDER BY s.ts` declaró encabezado completo, tipo `STRING`, cuatro filas y NULL en cada una. La respuesta JSON está en `target/pg_get_expr_qualified_optional.json`; la captura `ge_qualified_optional.tsv` quedó añadida al runner.

Verificación: `cargo test -p qdb-sql ge_matches_captured_exec --offline`, `tools/check.sh` (263 pruebas de `qdb-sql`), el runner y `git diff --check` terminaron con código 0. El runner comparó 3272 consultas h1 y 376 h2 con capturas; no ejecutó la comparación viva por conteo. El alias de los argumentos se normaliza mediante la rama ya añadida para `PgGetExprExpr`. Oráculo: QuestDB 10.1.0, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.

## Próxima tarea

Verificar `current_setting(s.note)` con alias; confirmar si QuestDB acepta la columna como nombre de setting y capturar su respuesta completa.

## 2026-11-14 — `current_setting` con argumento cualificado

QuestDB 10.1.0 rechaza `SELECT current_setting(s.note) FROM sensors AS s ORDER BY s.ts`: la respuesta `/exec` contiene el error `argument type mismatch for function current_setting at #1 expected: STRING constant, actual: STRING`, posición 23. La respuesta íntegra se guardó en `target/current_setting_qualified_note.json`. `strip_alias_refs` ahora elimina el alias de `CurrentSettingExpr.args`, permitiendo que el ejecutor reporte el mismo error de tipo que el oráculo.

Verificación: antes del cambio, `cw_matches_captured_exec` falló con `Invalid column: s.note`; después, la prueba enfocada, `tools/check.sh` (263 pruebas de `qdb-sql`) y `git diff --check` pasaron. El runner comparó 3272 consultas h1 y 376 h2; no incluye esta consulta de error porque compara resultados TSV. La respuesta completa del oráculo, con posición 23, está guardada en `target/current_setting_qualified_note.json`.

## Próxima tarea

Verificar `format_type(s.flags, s.flags)` con alias frente a `/exec` y comparar encabezado, tipo, valores o error.

## 2026-11-14 — `format_type` con argumentos cualificados y alias

`strip_alias_refs` también normaliza los dos argumentos de `FormatTypeExpr`. La respuesta de QuestDB 10.1.0 para `SELECT format_type(s.flags, s.flags) FROM sensors AS s ORDER BY s.ts` declaró encabezado `format_type(s.flags, s.flags)`, tipo `STRING`, cuatro filas y NULL en cada una. La respuesta completa está en `target/format_type_qualified_flags.json`; la captura `ft_qualified_flags.tsv` se prueba en `ft_matches_captured_exec` y el runner.

Verificación: antes del arreglo, el test falló con `Invalid column: s.flags`; después, `cargo test -p qdb-sql ft_matches_captured_exec --offline`, `tools/check.sh` (263 pruebas de `qdb-sql`), el runner y `git diff --check` terminaron con código 0. El runner comparó 3273 consultas h1 y 376 h2 con capturas; no ejecutó la comparación viva por conteo. Oráculo: QuestDB 10.1.0, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.

## Próxima tarea

Verificar `netmask(s.tag)` con alias frente a `/exec` y comparar encabezado, tipo y valores.

## 2026-11-14 — `netmask` con texto cualificado y alias

`strip_alias_refs` también normaliza `NetmaskExpr.args`. La respuesta de QuestDB 10.1.0 para `SELECT netmask(s.tag) FROM sensors AS s ORDER BY s.ts` declaró encabezado `netmask(s.tag)`, tipo `IPv4`, cuatro filas y los valores `255.255.255.255`, NULL, `255.255.255.255`, `255.255.255.255`. La respuesta íntegra está en `target/netmask_qualified_tag.json`; la captura `nm_qualified_tag.tsv` quedó conectada a `nm_matches_captured_exec` y al runner.

Verificación: antes del arreglo, el test falló con `Invalid column: s.tag`; después, `cargo test -p qdb-sql nm_matches_captured_exec --offline`, `tools/check.sh` (263 pruebas de `qdb-sql`), el runner y `git diff --check` terminaron con código 0. El runner comparó 3274 consultas h1 y 376 h2 con capturas; no ejecutó la comparación viva por conteo. Oráculo: QuestDB 10.1.0, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.

## Próxima tarea

Verificar `geo_distance_meters` con cuatro argumentos cualificados y alias frente a `/exec`.

## 2026-11-14 — `geo_distance_meters` con cuatro columnas cualificadas

`strip_alias_refs` normaliza los cuatro argumentos de `GeoDistanceExpr`. La respuesta de QuestDB 10.1.0 para `SELECT geo_distance_meters(s.flags, s.flags, s.flags, s.flags) FROM sensors AS s ORDER BY s.ts` declaró tipo `DOUBLE`, cuatro filas con valores `0.0`, NULL, `0.0`, `0.0`. La respuesta completa está en `target/geo_distance_qualified_flags.json`; la captura `gd_qualified_flags.tsv` se compara en `gd_matches_captured_exec` y en el runner.

Verificación: antes del arreglo, el test falló con `Invalid column: s.flags`; después, `cargo test -p qdb-sql gd_matches_captured_exec --offline`, `tools/check.sh` (263 pruebas de `qdb-sql`), el runner y `git diff --check` terminaron con código 0. El runner comparó 3275 consultas h1 y 376 h2 con capturas; no ejecutó la comparación viva por conteo. Oráculo: QuestDB 10.1.0, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.

## Próxima tarea

Verificar `geo_within_radius_latlon` con columnas cualificadas y alias frente a `/exec`.

## 2026-11-14 — `geo_within_radius_latlon` con cinco columnas cualificadas

`strip_alias_refs` normaliza los cinco argumentos de `GeoWithinExpr`. La respuesta de QuestDB 10.1.0 para `SELECT geo_within_radius_latlon(s.id, s.id, s.id, s.id, s.id) FROM sensors AS s ORDER BY s.ts` declaró tipo `BOOLEAN`, cuatro filas y valores `true`, `true`, `false`, `false`. La respuesta completa está en `target/geo_within_radius_qualified_id.json`; la captura `gw_qualified_id.tsv` se compara en `gw_matches_captured_exec` y en el runner.

Verificación: antes del arreglo, el test falló con `Invalid column: s.id`; después, `cargo test -p qdb-sql gw_matches_captured_exec --offline`, `tools/check.sh` (263 pruebas de `qdb-sql`), el runner y `git diff --check` terminaron con código 0. El runner comparó 3276 consultas h1 y 376 h2 con capturas; no ejecutó la comparación viva por conteo. Oráculo: QuestDB 10.1.0, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.

## Próxima tarea

Verificar `within_radius(s.id, s.id, s.id, s.id, s.id)` con alias frente a `/exec`.

## 2026-11-14 — `within_radius` con cinco columnas cualificadas

`strip_alias_refs` normaliza los argumentos de `WithinRadiusExpr`. La respuesta de QuestDB 10.1.0 para `SELECT within_radius(s.id, s.id, s.id, s.id, s.id) FROM sensors AS s ORDER BY s.ts` declaró tipo `BOOLEAN`, cuatro filas y valores `true`, `true`, `false`, `false`. La respuesta completa está en `target/within_radius_qualified_id.json`; la captura `wn_qualified_id.tsv` se compara en `wn_matches_captured_exec` y en el runner.

Verificación: antes del arreglo, el test falló con `Invalid column: s.id`; después, `cargo test -p qdb-sql wn_matches_captured_exec --offline`, `tools/check.sh` (263 pruebas de `qdb-sql`), el runner y `git diff --check` terminaron con código 0. El runner comparó 3277 consultas h1 y 376 h2 con capturas; no ejecutó la comparación viva por conteo. Oráculo: QuestDB 10.1.0, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.

## Próxima tarea

Verificar `within_box` con seis argumentos cualificados y alias frente a `/exec`.

## 2026-11-14 — `within_box` con seis columnas cualificadas

`strip_alias_refs` normaliza los seis argumentos de `WithinBoxExpr`. La respuesta de QuestDB 10.1.0 para `SELECT within_box(s.id, s.id, s.id, s.id, s.id, s.id) FROM sensors AS s ORDER BY s.ts` declaró tipo `BOOLEAN`, cuatro filas y valores `true`, `true`, `false`, `true`. La respuesta completa está en `target/within_box_qualified_id.json`; la captura `wb_qualified_id.tsv` se compara en `wb_matches_captured_exec` y en el runner.

Verificación: antes del arreglo, el test falló con `Invalid column: s.id`; después, `cargo test -p qdb-sql wb_matches_captured_exec --offline`, `tools/check.sh` (263 pruebas de `qdb-sql`), el runner y `git diff --check` terminaron con código 0. El runner comparó 3278 consultas h1 y 376 h2 con capturas; no ejecutó la comparación viva por conteo. Oráculo: QuestDB 10.1.0, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.

## Próxima tarea

Verificar `make_geohash(s.reading, s.reading, 5)` con alias frente a `/exec`.

## 2026-11-14 — `make_geohash` con coordenadas cualificadas

`strip_alias_refs` normaliza los argumentos de `MakeGeohashExpr`, incluidas las columnas de longitud y latitud. QuestDB 10.1.0 devolvió tipo `GEOHASH(1c)` y los valores `s`, `0`, `s`, `s` para `SELECT make_geohash(s.reading, s.reading, 5) FROM sensors AS s ORDER BY s.ts`. La respuesta completa está en `target/make_geohash_qualified_reading.json`; `mg_qualified_reading.tsv` se conecta al test `mg_matches_captured_exec` y al runner.

Verificación: antes del arreglo, el test falló con `Invalid column: s.reading`; después, `cargo test -p qdb-sql mg_matches_captured_exec --offline`, `tools/check.sh` (263 pruebas de `qdb-sql`), el runner y `git diff --check` terminaron con código 0. El runner comparó 3279 consultas h1 y 376 h2 con capturas; no ejecutó la comparación viva por conteo. Oráculo: QuestDB 10.1.0, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.

## Próxima tarea

Verificar `to_uuid(s.id, s.id)` con columnas cualificadas y alias frente a `/exec`.

## 2026-11-14 — `to_uuid` con dos columnas cualificadas

`strip_alias_refs` normaliza ambos argumentos de `ToUuidExpr`. La respuesta de QuestDB 10.1.0 para `SELECT to_uuid(s.id, s.id) FROM sensors AS s ORDER BY s.ts` declaró tipo `UUID` y valores `00000000-0000-0001-0000-000000000001`, `00000000-0000-0002-0000-000000000002`, NULL y `ffffffff-ffff-ffff-ffff-ffffffffffff`. La respuesta íntegra está en `target/to_uuid_qualified_id.json`; la captura `uu_qualified_id.tsv` se compara en `uu_matches_captured_exec` y en el runner.

Verificación: antes del arreglo, el test falló con `Invalid column: s.id`; después, `cargo test -p qdb-sql uu_matches_captured_exec --offline`, `tools/check.sh` (263 pruebas de `qdb-sql`), el runner y `git diff --check` terminaron con código 0. El runner comparó 3280 consultas h1 y 376 h2 con capturas; no ejecutó la comparación viva por conteo. Oráculo: QuestDB 10.1.0, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.

## Próxima tarea

Auditar las proyecciones restantes con argumentos de columna en `strip_alias_refs` y agregar el siguiente caso cualificado comprobado contra `/exec`.

## 2026-11-14 — MD5, SHA-1 y SHA-256 con alias

La auditoría de `Proj` encontró que `Md5Expr`, `Sha1Expr` y `Sha256Expr` tenían argumentos de columna pero no ramas en `strip_alias_refs`. Se añadieron las tres. Las respuestas vivas de `/exec` para las consultas `md5(s.tag)`, `sha1(s.tag)` y `sha256(s.tag)` declararon tipo `VARCHAR`, cuatro filas cada una y el mismo NULL en la segunda fila; sus respuestas completas quedaron en `target/md5_qualified_tag.json`, `target/sha1_qualified_tag.json` y `target/sha256_qualified_tag.json`.

Verificación: `md5_matches_captured_exec`, `sha1_matches_captured_exec` y `sha256_matches_captured_exec` pasan; SHA-1 fallaba antes con `Invalid column: s.tag`. `tools/check.sh` terminó con 263 pruebas de `qdb-sql`, `git diff --check` pasó y el runner comparó 3283 consultas h1 y 376 h2 con capturas. Las tres capturas están conectadas al runner diferencial; su comparación viva por conteo no se ejecutó.

## Próxima tarea

Verificar `floor(s.reading)` con alias frente a `/exec`.

## 2026-11-14 — `floor` y `ceil` con columna cualificada

`strip_alias_refs` normaliza los argumentos de `FloorExpr` y `CeilExpr`. Para `floor(s.reading)` QuestDB 10.1.0 devolvió `DOUBLE` y `1.0`, NULL, `0.0`, `-0.0`; para `ceil(s.reading)` devolvió `DOUBLE` y `2.0`, NULL, `0.0`, `-0.0`. Las respuestas completas están en `target/floor_qualified_reading.json` y `target/ceil_qualified_reading.json`; las capturas quedaron conectadas a sus pruebas y al runner.

Verificación: `floor_matches_captured_exec` falló antes del arreglo con `Invalid column: s.reading`; ahora pasan ambas pruebas enfocadas, `tools/check.sh` (263 pruebas de `qdb-sql`), el runner y `git diff --check`. El runner comparó 3285 consultas h1 y 376 h2 con capturas; no ejecutó la comparación viva por conteo.

## Próxima tarea

Verificar `sign(s.reading)` con alias frente a `/exec`.

## 2026-11-14 — `sign` y `sqrt` con columna cualificada

`strip_alias_refs` normaliza los argumentos de `SignExpr` y `SqrtExpr`. QuestDB 10.1.0 devolvió para `sign(s.reading)` el tipo `DOUBLE` y `1.0`, NULL, `0.0`, `0.0`; para `sqrt(s.reading)` devolvió `DOUBLE` y `1.224744871391589`, NULL, `0.0`, `-0.0`. Las respuestas completas están en `target/sign_qualified_reading.json` y `target/sqrt_qualified_reading.json`, y las capturas se comparan en `sign_matches_captured_exec` y `sqrt_matches_captured_exec`.

Verificación: `sign_matches_captured_exec` falló antes con `Invalid column: s.reading`; tras el arreglo pasan ambas regresiones, `tools/check.sh` (263 pruebas de `qdb-sql`), el runner y `git diff --check`. El runner comparó 3287 consultas h1 y 376 h2 con capturas; no ejecutó la comparación viva por conteo.

## Próxima tarea

Verificar `sin(s.reading)` y `cos(s.reading)` con alias frente a `/exec`.

## 2026-11-14 — `sin` y `cos` con columna cualificada

`strip_alias_refs` normaliza los argumentos de `SinExpr` y `CosExpr`. QuestDB 10.1.0 devolvió para `sin(s.reading)` el tipo `DOUBLE` y `0.9974949866040544`, NULL, `0.0`, `-0.0`; para `cos(s.reading)` devolvió `DOUBLE` y `0.0707372016677029`, NULL, `1.0`, `1.0`. Las respuestas completas están en `target/sin_qualified_reading.json` y `target/cos_qualified_reading.json`; las capturas `sn_qualified_reading.tsv` y `co_qualified_reading.tsv` se conectaron a sus tests y al runner.

Verificación: `sin_matches_captured_exec` falló antes con `Invalid column: s.reading`; tras el arreglo pasan ambas pruebas enfocadas, `tools/check.sh` (263 pruebas de `qdb-sql`), el runner y `git diff --check`. El runner comparó 3289 consultas h1 y 376 h2 con capturas; no ejecutó la comparación viva por conteo.

## Próxima tarea

Verificar `tan(s.reading)` y las funciones trigonométricas restantes con alias frente a `/exec`.

## 2026-11-14 — Funciones trigonométricas con columna cualificada

`strip_alias_refs` normaliza ahora los argumentos de `Tan`, `Asin`, `Acos`, `Atan`, `Atan2`, `Degrees`, `Radians` y `Cot`. QuestDB 10.1.0 devolvió `DOUBLE` para cada proyección. En orden temporal, los resultados fueron: `tan`: `14.101419947171719`, NULL, `0.0`, `-0.0`; `asin`: NULL, NULL, `0.0`, `-0.0`; `acos`: NULL, NULL, `1.5707963267948966`, `1.5707963267948966`; `atan`: `0.982793723247329`, NULL, `0.0`, `-0.0`; `atan2(s.reading, s.reading)`: `0.7853981633974483`, NULL, `0.0`, `-3.141592653589793`; `degrees`: `85.94366926962348`, NULL, `0.0`, `-0.0`; `radians`: `0.026179938779914945`, NULL, `0.0`, `-0.0`; `cot`: `0.07091484430265245`, NULL, NULL, NULL. Las respuestas completas están en `target/*_qualified_reading.json` y las ocho capturas TSV tienen tests y entradas en el runner.

Verificación: `tan_matches_captured_exec` y los siete tests restantes pasan dentro de `tools/check.sh` (263 pruebas de `qdb-sql`); también pasan storage, types y CLI. `tools/run_differential.sh` comparó 3297 consultas h1 y 376 h2 con capturas y verificó conteos para 3636 consultas vivas contra QuestDB 10.1.0.

## 2026-11-14 — `power`, `ln`, `log` y `exp` con alias

`strip_alias_refs` normaliza ahora los argumentos de `PowerExpr`, `LnExpr`, `LogExpr` y `ExpExpr`. QuestDB 10.1.0 devolvió tipo `DOUBLE` para las cuatro consultas: `power(s.reading, 2)` produjo `2.25`, NULL, `0.0`, `0.0`; `ln(s.reading)` produjo `0.4054651081081644`, NULL, NULL, NULL; `log(s.reading)` produjo `0.17609125905568124`, NULL, NULL, NULL; `exp(s.reading)` produjo `4.4816890703380645`, NULL, `1.0`, `1.0`. Las respuestas completas están en `target/*_qualified_reading.json`; las capturas TSV están en los tests y el runner.

Verificación: los cuatro tests capturados pasan; `tools/check.sh` pasó con 263 pruebas de `qdb-sql`, 4 de `qdb-storage` y 3 de `qdb-types`, además de CLI. `tools/run_differential.sh` comparó 3301 consultas h1 y 376 h2 con capturas, y la comparación viva de 3636 consultas confirmó los conteos de filas frente a QuestDB 10.1.0. `git diff --check` pasó.

## Próxima tarea

Verificar `not(s.ok)`, `mid`, `spread`, `spread_bps` y `wmid` con columnas cualificadas frente a `/exec`.

## 2026-11-14 — `not`, `mid`, `spread`, `spread_bps` y `wmid` con alias

`strip_alias_refs` normaliza ahora los argumentos de estas cinco proyecciones, incluidos los cuatro argumentos de `wmid`. QuestDB 10.1.0 devolvió `BOOLEAN` para `not(s.ok)`: `false`, `true`, `false`, `true`. `mid(s.reading, s.score)` devolvió `DOUBLE`: `1.375`, NULL, `0.0`, `-0.75`; `spread` devolvió `-0.25`, NULL, `0.0`, `-1.5`; `spread_bps` devolvió `-1818.1818181818182`, NULL, NULL, `20000.0`; `wmid(s.id, s.reading, s.score, s.id)` devolvió `1.375`, NULL, NULL, `-0.75`. Las respuestas completas están en `target/not_qualified_flags.json`, `target/mid_qualified_reading_score.json`, `target/spread_qualified_reading_score.json`, `target/spread_bps_qualified_reading_score.json` y `target/wmid_qualified_args.json`; las capturas tienen pruebas y entradas del runner.

Verificación: los cinco tests pasan, al igual que `tools/check.sh` (263 pruebas de `qdb-sql`, 4 de storage y 3 de types). El runner comparó 3306 consultas h1 y 376 h2 con capturas y verificó cuentas para 3641 consultas vivas de QuestDB 10.1.0. `git diff --check` pasó.

## Próxima tarea

Revisar referencias de columnas cualificadas en `Cast`, `Between`, `InList`, operadores y `ToChar` dentro de `strip_alias_refs`.

## 2026-11-14 — Casts, operadores y `to_char` con alias

`strip_alias_refs` elimina el alias de `CastExpr.column`, del valor de `InList`, de los operandos de comparación y aritmética, de `AndExpr`, y de los argumentos directos y anidados de `ToCharExpr`. QuestDB 10.1.0 confirmó: `s.id::long` da `1`, `2`, NULL, `-1`; `s.id IN (1, 2)` da `true`, `true`, `false`, `false`; `s.id = 1` da `true`, `false`, `false`, `false`; `s.id + 1` da `2`, `3`, NULL, `0`; `-s.id` da `-1`, `-2`, NULL, `1`; `~s.id` da `-2`, `-3`, NULL, `0`; `s.ok AND false` da cuatro `false`. `to_char(from_base64(s.tag))` para `s.id = 1` devuelve `STRING` `00000000 bf`. Respuestas completas: `target/cast_qualified_id.json`, `in_qualified_id.json`, `eq_qualified_id.json`, `add_qualified_id.json`, `neg_qualified_id.json`, `bitnot_qualified_id.json`, `and_qualified_flags.json` y `to_char_qualified_tag.json`.

Las pruebas nuevas detectaron además que el parser cortaba `-s.id` y `~s.id` tras `s`; ambas rutinas ahora leen el identificador cualificado completo. `tools/check.sh` pasó con 263 pruebas de `qdb-sql`, 4 de storage y 3 de types. El runner comparó 3314 consultas h1 y 376 h2 con capturas y verificó cuentas para 3649 consultas vivas contra QuestDB 10.1.0. `git diff --check` pasó.

## Próxima tarea

Investigar `BETWEEN` en proyección y filtro frente a `/exec`, incluyendo alias, `NOT BETWEEN` y `LIMIT 0`.

## 2026-11-14 — `BETWEEN` en proyección y filtro

`parse_between` ahora genera el encabezado de QuestDB (`id between (1, 2)`) en vez de `between(id, 1, 2)`. `strip_alias_refs` elimina alias de los tres argumentos, y el parser de filtros acepta `WHERE col BETWEEN low AND high` y `WHERE col NOT BETWEEN low AND high`. Los límites se ordenan como en QuestDB; un límite NULL hace falso `BETWEEN` y verdadero `NOT BETWEEN`, incluso para filas con valor nulo. Las regresiones cubren proyección, alias, NOT, filtro, límites invertidos, límites NULL y `LIMIT 0`.

La auditoría estática ya normaliza las 109 variantes de `Proj` que contienen argumentos de columna; las ocho restantes son proyecciones sin argumentos de columna. Las capturas actualizadas proceden de `/exec` y están en `target/bt_*_oracle.json` y `target/where_*_oracle.json`. `tools/check.sh` pasó con 264 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó 3323 consultas h1 y 376 h2 con capturas; la comparación viva confirmó cuentas de filas para 3658 consultas. `git diff --check` pasó.

El parser ahora reproduce la regla observada en QuestDB 10.1.0: una proyección `BETWEEN` no puede ordenarse por otra columna si el operando comparado no está también proyectado; `ORDER BY` sobre ese operando sigue permitido. Las pruebas confirman el error `Invalid column: id`, las formas válidas y una proyección que incluye `s.id`. QuestDB también devuelve una posición (`7` o `15` según la forma), pero `qdb_types::Error` solo transporta el mensaje y no expone esa posición.

Verificación posterior: `between_matches_captured_exec` pasa con los casos nuevos; `tools/check.sh` pasó con 264 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó 3325 consultas h1 y 376 h2 con capturas y verificó cuentas para 3660 consultas vivas de QuestDB 10.1.0. `git diff --check` pasó.

## WHERE compuesto: AND y OR

El AST conserva condiciones booleanas anidadas. El parser da mayor precedencia a `AND` que a `OR` y acepta agrupación con paréntesis; el ejecutor evalúa ambos operadores con cortocircuito. Capturas de `/exec` y `compound_where_matches_captured_exec` cubren OR, AND, precedencia, paréntesis, alias de tabla, `BETWEEN` combinado y comparaciones con NULL.

Verificación: `cargo test -p qdb-sql compound_where_matches_captured_exec -- --nocapture` pasó; `tools/check.sh` pasó con 265 pruebas de `qdb-sql`, 4 de storage y 3 de types; `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` pasó con 3332 consultas h1, 376 h2 y 3667 conteos de filas frente a la referencia viva. Próxima tarea: `WHERE IN` / `NOT IN`.

## WHERE IN / NOT IN

`WHERE` acepta `IN` y `NOT IN` con listas de literales numéricos, texto y NULL; acepta alias de tabla y mezcla con `AND`/`OR`. La prueba `in_filters_match_captured_exec` cubre listas repetidas, texto vacío, NULL a ambos lados del operador, tipos no admitidos, columna inexistente y lista vacía. Las 13 respuestas completas de `/exec` están en `tests/fixtures/h1/where_in_oracle.jsonl`; sus filas se comparan con los TSV esperados.

En QuestDB 10.1.0, NULL coincide con un elemento NULL de la lista. Por eso `id IN (NULL, 1)` incluye tanto `1` como la fila con `id` NULL; `id NOT IN (1, -1)` incluye el NULL porque no está en la lista. `IN ()` devuelve `too few arguments for 'in'`. La comparación viva confirmó encabezados, tipos, valores, orden y errores; el runner diferencial mantiene su comprobación habitual de recuentos para consultas vivas.

Verificación: `cargo test -p qdb-sql in_filters_match_captured_exec -- --nocapture` y `tools/check.sh` pasaron con 266 pruebas de `qdb-sql`, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` comparó 3342 consultas h1 y 376 h2 con capturas y confirmó los recuentos de 3677 consultas vivas. La comparación completa de filas, tipos y errores de este operador está conservada en las capturas JSON de `/exec`.

## WHERE LIKE / ILIKE

`WHERE` acepta `LIKE`, `ILIKE`, `NOT LIKE` y `NOT ILIKE` con patrones literales y columnas textuales cualificadas. `like_filters_match_captured_exec` cubre sensibilidad de mayúsculas, `%`, `_`, escape `\\`, patrón NULL o vacío, valor NULL, `SYMBOL`, alias, AND/OR, tipo incompatible, patrón dinámico, columna inexistente, escape final y validaciones que siguen activas con `LIMIT 0`. Las 22 respuestas completas de `/exec`, incluidos errores y posiciones, están en `tests/fixtures/h1/where_like_oracle.jsonl`; los 15 resultados válidos se comparan con TSV.

QuestDB hace que un LIKE o ILIKE no negado con patrón NULL/vacío o valor NULL no coincida; su forma negada incluye esas filas. El matcher reutiliza los tokens de `LIKE`/`ILIKE` ya portados para las proyecciones. `tools/check.sh` pasó con 267 pruebas de `qdb-sql`, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` comparó 3357 consultas h1, 376 h2 y recuentos de 3692 consultas vivas. `git diff --check` pasó.

## WHERE regex `~` / `!~`

`WHERE` acepta `~` y `!~` con patrones literales sobre `STRING`, `SYMBOL`, `VARCHAR` y `CHAR`. `regex_filters_match_captured_exec` compara 17 resultados con TSV y comprueba errores de tipo, columna inexistente, patrón dinámico y regex inválida, también con `LIMIT 0`. Se cubren búsqueda parcial, anclas, clases, alternancia, Unicode, escape hexadecimal, patrón vacío o NULL, alias, `SYMBOL` y combinaciones AND/OR. Las 26 respuestas completas de `/exec`, con tipos, valores y posiciones de error, están en `tests/fixtures/h1/where_regex_oracle.jsonl`.

El port usa el crate `regex`; el alcance verificado no demuestra compatibilidad completa con el dialecto Java de QuestDB. El patrón debe ser constante: `~` con patrón de columna informa que la ejecución dinámica no está implementada; `!~` con patrón dinámico da error de tipos. Para columnas de texto, un patrón NULL no coincide tanto en `~` como en `!~`; con columna INT se informa incompatibilidad de tipos. El matcher también se comparte con la proyección regex, cuyas regresiones pasaron en la suite completa.

Verificación: prueba focalizada y `tools/check.sh` pasaron con 268 pruebas de `qdb-sql`, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` comparó 3374 consultas h1 y 376 h2 con capturas, y confirmó recuentos de 3709 consultas vivas. `git diff --check` pasó.

## Próxima tarea

Ampliar `WHERE` con el operador prefijo `NOT`, contrastando agrupación, precedencia con AND/OR, NULL y alias frente a QuestDB 10.1.0.

## WHERE prefijo `NOT`

El filtro admite `NOT` sobre condiciones ya soportadas y grupos entre paréntesis, además de columnas booleanas y literales booleanos. `prefix_not_filters_match_captured_exec` verifica precedencia con AND/OR, anidamiento, NULL, alias, regex, `IN`, columnas booleanas, constantes y `LIMIT 0`. Las 21 respuestas completas de `/exec` (16 resultados y 5 errores, con tipos, valores y posiciones) están en `tests/fixtures/h1/where_not_oracle.jsonl`.

`NOT NULL` coincide con todas las filas en QuestDB 10.1.0; un `NULL` sin negar falla con `boolean expression expected`. Negar una columna no booleana produce el error específico de tipo de `not`; negar una comparación invierte el resultado booleano ya evaluado, incluso si la columna comparada es NULL. Una columna inexistente dentro del grupo da `Invalid column: nombre` aun con `LIMIT 0`.

Verificación: `prefix_not_filters_match_captured_exec` y `tools/check.sh` pasaron con 269 pruebas de `qdb-sql`, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` comparó 3390 consultas h1 y 376 h2 con capturas, y confirmó recuentos de 3725 consultas vivas. `git diff --check` pasó.

## WHERE compara dos columnas

El AST y el ejecutor aceptan comparaciones columna-columna con `=`, `!=`, `<>`, `<`, `>`, `<=` y `>=`; el parser conserva alias de ambas columnas. `column_comparison_filters_match_captured_exec` cubre alias, precedencia AND/OR, `NOT`, NULL, operadores booleanos, numéricos, texto, SYMBOL, VARCHAR, CHAR, DATE y TIMESTAMP, además de conversiones y errores con `LIMIT 0`. Las 29 respuestas completas de `/exec` (20 resultados y 9 errores) están en `tests/fixtures/h1/where_columns_oracle.jsonl`.

Se compararon tipos enteros entre sí, INT/LONG con FLOAT/DOUBLE, textos STRING/SYMBOL/VARCHAR, booleanos del mismo tipo y DATE/TIMESTAMP en ambas direcciones. El NULL de INT conserva su centinela distinto de LONG; el NULL compartido entre FLOAT/DOUBLE compara igual; DATE se lleva de milisegundos a microsegundos al compararlo con TIMESTAMP. Se reprodujeron además conversiones STRING a LONG/DOUBLE/DATE/TIMESTAMP, SYMBOL con entero para igualdad, CHAR con LONG y el error VARCHAR a CHAR frente a LONG. La matriz de todas las parejas de tipos no está verificada aún; las demás combinaciones siguen siendo cobertura pendiente.

Verificación: `column_comparison_filters_match_captured_exec` y `tools/check.sh` pasaron con 270 pruebas de `qdb-sql`, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` comparó 3410 consultas h1 y 376 h2 con capturas, y confirmó recuentos de 3745 consultas vivas. `git diff --check` pasó.

## WHERE compara expresiones

Las comparaciones de `WHERE` aceptan una operación aritmética (`+`, `-`, `*`, `/` o `%`) en cualquier lado y expresiones de función procesadas por el parser de proyecciones. `abs`, `length` y `lower` tienen casos contrastados. La prueba `where_arithmetic_comparison_operands_match_captured_exec` compara nueve respuestas completas de `tests/fixtures/h1/where_expr_oracle.jsonl`. `where_function_comparison_operands_match_captured_exec` compara ocho resultados y un error capturados en `tests/fixtures/h1/where_expr_functions_oracle.jsonl`; cubre funciones en ambos lados, alias, NULL, combinación con OR y error de tipo con `LIMIT 0`. Se reutilizan el parser, la resolución de tipos y el evaluador de proyecciones de SELECT.

El AST de filtros admite ahora operaciones encadenadas y paréntesis; el evaluador aplica la precedencia y asociatividad de `*`, `/`, `%` frente a `+` y `-`. La prueba `where_arithmetic_precedence_matches_captured_exec` compara once resultados y un error de `tests/fixtures/h1/where_expr_chains_oracle.jsonl`: `id + flags * 2`, `id + 1 * 2`, `(id + flags) * 2`, `abs(id) + 1`, `id + 1 + flags`, NULL y casos seleccionados con INT/LONG/FLOAT/DOUBLE, división/remainder y conversión de `STRING` a `INT` que falla con `LIMIT 0`. La compatibilidad de funciones y tipos se ha probado en estos casos, no en todo el catálogo ni en toda su matriz. La captura se obtuvo de QuestDB 10.1.0, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`, en una raíz aislada donde se cargaron los fixtures h1 y h2.

Verificación: `tools/check.sh` pasó con 273 pruebas de `qdb-sql`, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` comparó 3438 consultas h1 y 376 h2 con capturas, y confirmó recuentos de 3745 consultas vivas. `git diff --check` pasó.

## Expresiones aritméticas de WHERE: coerciones y bordes

El evaluador de aritmética de filtros ahora convierte `CHAR` a número con el error de QuestDB (sin comillas alrededor del carácter), informa los dos tipos del operador incompatible y resuelve `SYMBOL` a su clave entera cuando se combina con un entero. La clave se conserva como `SYMBOL` durante la resolución para rechazar, por ejemplo, `SYMBOL + DOUBLE`. Se añadieron regresiones para overflow de INT y LONG, división por cero, función sobre columna cualificada con alias y estos casos de conversión/tipos. Las nueve respuestas completas de `/exec` están en `tests/fixtures/h1/where_expr_coercions_oracle.jsonl`.

Verificación: `tools/check.sh` pasó con 274 pruebas de `qdb-sql`, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` comparó 3443 consultas h1 y 376 h2 con capturas. Con `QDB_HTTP=http://127.0.0.1:19011/exec`, el diferencial vivo confirmó los recuentos de 3745 consultas. `git diff --check` pasó.

## Expresiones de WHERE: FLOAT, NULL tipado y tiempo

El filtro conserva ahora el tipo declarado de expresiones proyectadas, incluso cuando el valor es NULL. Las operaciones permanecen en FLOAT de 32 bits si no hay un DOUBLE; la captura `score * 16777217 = 20971520.0` distingue el redondeo FLOAT del cálculo DOUBLE. Se portó aritmética seleccionada de DATE/TIMESTAMP: `temporal + entero` en el lado temporal produce TIMESTAMP, suma dos temporales tras convertir DATE a microsegundos, la resta entre dos temporales devuelve LONG con los valores internos de ambas columnas y las operaciones temporales con reales usan DOUBLE. La comparación de un resultado TIMESTAMP con un literal numérico también se contrasta.

`where_arithmetic_coercions_match_captured_exec` compara 15 resultados frente a `tests/fixtures/h1/where_expr_temporal_float_oracle.jsonl`; el script verificó las 15 respuestas completas contra el `/exec` vivo de QuestDB 10.1.0. La compatibilidad sigue siendo parcial: no está comprobada la matriz completa de operaciones temporales ni sus límites.

Verificación: `tools/check.sh` pasó con 274 pruebas de `qdb-sql`, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" QDB_HTTP=http://127.0.0.1:19011/exec tools/run_differential.sh` comparó 3458 consultas h1 y 376 h2 con capturas, y 3745 recuentos de filas contra la referencia viva. `cargo fmt --all -- --check` y `git diff --check` pasaron.

## Expresiones de WHERE: sentinels de overflow y posiciones

La aritmética de filtros convierte a NULL los resultados enteros que chocan con los sentinels de QuestDB (`INT_MIN` y `LONG_MIN`), también después de `MIN / -1`. El parser trata `-9223372036854775808` como DOUBLE, igual que la referencia. Se cubre overflow de TIMESTAMP al sumar `LONG_MAX` y de DATE al convertir a microsegundos. `Error` ahora puede llevar una posición opcional; el parser conserva el offset del operador aritmético y la coerción fallida de texto mantiene la posición 0. Las regresiones comprueban posiciones 0, 32 y 38. Las ocho respuestas completas de overflow están en `tests/fixtures/h1/where_expr_overflow_oracle.jsonl`.

Verificación: `tools/check.sh` pasó con 274 pruebas de `qdb-sql`, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" QDB_HTTP=http://127.0.0.1:19011/exec tools/run_differential.sh` comparó 3466 consultas h1 y 376 h2 con capturas, y 3745 recuentos de filas frente al oráculo vivo. Un contraste separado confirmó las 17 respuestas completas de `where_expr_coercions_oracle.jsonl` y `where_expr_overflow_oracle.jsonl`. `cargo fmt --all -- --check` y `git diff --check` pasaron.

## Expresiones de WHERE: tipos pequeños, cero real y errores anidados

La matriz cubre ahora `BYTE + SHORT`, `SHORT / BYTE` y `BYTE % INT`. Se contrastó división y remainder por cero en `FLOAT` y `DOUBLE`, además de la propagación de `NULL` tipado a través de operaciones anidadas con `FLOAT` y `DOUBLE`. Las doce respuestas completas del oráculo están en `tests/fixtures/h1/where_expr_edges_oracle.jsonl`; las diez respuestas de fila tienen TSV de regresión.

Las pruebas de error con una operación inválida anidada confirman que se informa la posición del primer operador que falla durante la evaluación: posición 38 para la subexpresión interna y 42 para la operación exterior. `where_arithmetic_coercions_match_captured_exec` verifica estos mensajes y offsets junto con los nuevos TSV.

Verificación: `tools/check.sh` pasó con 274 pruebas de `qdb-sql`, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" QDB_HTTP=http://127.0.0.1:19011/exec tools/run_differential.sh` comparó 3476 consultas h1 y 376 h2 con capturas, y 3745 recuentos de filas con la referencia viva. Las doce respuestas completas de `where_expr_edges_oracle.jsonl` coincidieron con `/exec`. `cargo fmt --all -- --check` y `git diff --check` pasaron.

## Expresiones de WHERE: cruces de enteros y reales

Se añadieron seis casos diferenciales para `LONG` con `DOUBLE` y `FLOAT` con `INT`: suma en ambas direcciones, división, y remainder con operandos de distinto tipo y dentro de `DOUBLE`. Las seis respuestas completas están en `tests/fixtures/h1/where_expr_numeric_oracle.jsonl` y cada resultado tiene TSV. Todas pasan con el evaluador existente.

El parser de operandos ahora reconoce literales científicos finitos, por ejemplo `1e308`, y rechaza exponentes que desbordan a infinito o subdesbordan a cero. Sus mensajes y offsets de error aún no coinciden con QuestDB. En el evaluador, `Infinity - Infinity` se convierte a NULL, igual que QuestDB; los infinitos que sí resultan de la aritmética permanecen comparables. Las capturas `tests/fixtures/h1/where_expr_nonfinite_oracle.jsonl` verifican infinito mayor que un finito, infinito igual a sí mismo, `NaN > 0` y `NaN = NULL`.

Verificación: `tools/check.sh` pasó con 274 pruebas de `qdb-sql`, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" QDB_HTTP=http://127.0.0.1:19011/exec tools/run_differential.sh` comparó 3486 consultas h1 y 376 h2 con capturas, y 3745 recuentos de filas con la referencia viva. Las respuestas completas de `where_expr_edges_oracle.jsonl`, `where_expr_numeric_oracle.jsonl` y `where_expr_nonfinite_oracle.jsonl` coincidieron con `/exec`. `cargo fmt --all -- --check` y `git diff --check` pasaron.

## Expresiones de WHERE: límites y errores de literales científicos

Los operandos aritméticos científicos ahora devuelven `invalid constant: …` con el offset del primer dígito, incluso si el signo negativo precede al literal. Se probaron también comparaciones directas con exponentes inválidos. La regresión cubre overflow (`1e999` y el límite sobre DOUBLE), underflow (`1e-999`), exponente incompleto (`1e`, `1e+`), signo negativo, exponente firmado, máximo DOUBLE finito y subnormal mínimo. Los errores tienen offsets 29, 39 y 40. Las doce respuestas completas están en `tests/fixtures/h1/where_expr_scientific_oracle.jsonl`.

Verificación: `tools/check.sh` pasó con 274 pruebas de `qdb-sql`, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" QDB_HTTP=http://127.0.0.1:19011/exec tools/run_differential.sh` comparó 3489 consultas h1 y 376 h2 con capturas, y 3745 recuentos de filas con la referencia viva. Las doce respuestas completas de `where_expr_scientific_oracle.jsonl` coincidieron con `/exec`. `cargo fmt --all -- --check` y `git diff --check` pasaron.

## Expresiones de WHERE: matriz cruzada de operadores

`where_arithmetic_type_matrix_matches_captured_exec` cubre `+`, `-`, `*`, `/` y `%` en las 15 parejas entre BYTE, SHORT, INT, LONG, FLOAT y DOUBLE, con ambas orientaciones para resta, división y remainder. Se añadieron sentinels INT_MIN para los cruces BYTE/SHORT/INT y LONG_MIN para BYTE/SHORT/INT con LONG. Las 123 respuestas completas están en `tests/fixtures/h1/where_expr_matrix_oracle.jsonl`. La matriz detectó y corrigió que `NULL != literal_no_nulo` debe ser verdadero en `sql_cmp`, también cuando el NULL viene de un remainder entero por cero. Se probaron además `INT != 0` y `DOUBLE != 0` directamente.

Verificación: `tools/check.sh` pasó con 275 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó 3511 capturas h1 del lote principal, 55 de la matriz inicial, 46 de la matriz inversa/sentinels y 376 h2; contrastó 3745 recuentos contra el oráculo vivo. Las 123 respuestas completas de `where_expr_matrix_oracle.jsonl` coincidieron con `/exec`. `cargo fmt --all -- --check` y `git diff --check` pasaron.

## Expresiones de WHERE: mismos tipos y overflow real en ambos órdenes

Se añadieron consultas para los cinco operadores entre operandos `BYTE`, `SHORT`, `INT`, `LONG`, `FLOAT` y `DOUBLE` del mismo tipo. Se reprodujeron cuatro casos de overflow real en INT/LONG para suma y multiplicación, con ambos órdenes de operandos. Las 38 respuestas completas de las nuevas consultas están en `tests/fixtures/h1/where_expr_overflow_matrix_oracle.jsonl`; las consultas con filas tienen TSV de regresión.

Verificación: `tools/check.sh` pasó con 275 pruebas de `qdb-sql`, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" QDB_HTTP=http://127.0.0.1:19011/exec tools/run_differential.sh` comparó 3511 consultas h1 del lote principal, 55 de matriz, 46 inversas/sentinels, 38 nuevas y 376 h2; el servidor vivo confirmó 3745 recuentos de filas. Las 38 respuestas completas de `where_expr_overflow_matrix_oracle.jsonl` coincidieron en columnas, dataset y cantidad. `cargo fmt --all -- --check` y `git diff --check` pasaron.

## Expresiones de WHERE: tipo estático de aritmética

`typeof(expr)` ahora acepta expresiones aritméticas y consulta su tipo estático sin evaluar sus valores. `where_arithmetic_result_types_match_captured_exec` contrasta los cinco operadores en las seis combinaciones del mismo tipo y en ambos órdenes para las quince parejas heterogéneas entre BYTE, SHORT, INT, LONG, FLOAT y DOUBLE: 180 respuestas completas en `tests/fixtures/h1/where_expr_arithmetic_type_oracle.jsonl`.

La matriz encontró que `LONG` combinado con `FLOAT` produce `DOUBLE` para los cinco operadores; se corrigió `arithmetic_result_tag`, que antes devolvía `FLOAT`. La ruta de aritmética en `WHERE` comparte esa promoción, por lo que también conserva precisión de cálculo.

Verificación: `tools/check.sh` pasó con 276 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó 3511 capturas h1 del lote principal, 55 de matriz, 46 inversas/sentinels, 38 de overflow y 180 de tipos aritméticos, además de 376 h2; el endpoint vivo confirmó 3745 recuentos de filas. Las 180 respuestas completas coincidieron con QuestDB en columnas, dataset y cantidad. `cargo fmt --all -- --check` y `git diff --check` pasaron.

## Expresiones de WHERE: tipos temporales y resta de enteros

`where_arithmetic_temporal_result_types_match_captured_exec` contrasta los cinco operadores para DATE y TIMESTAMP entre sí, consigo mismos y con BYTE, SHORT, INT, LONG, FLOAT y DOUBLE en ambos órdenes: 140 respuestas completas en `tests/fixtures/h1/where_expr_arithmetic_temporal_type_oracle.jsonl`.

`where_arithmetic_temporal_values_match_captured_exec` verifica los valores de los mismos 140 operadores con ambos órdenes en las cuatro filas del fixture. Conserva las respuestas directas de QuestDB en `where_expr_arithmetic_temporal_results_oracle.jsonl`; el test construye filtros de igualdad con esos valores y compara las filas resultantes, incluidos los NULL. Las respuestas de esos 140 filtros, cuatro consultas adicionales de sentinel `LONG_MIN`, y cuatro regresiones previas de resta están en `where_expr_arithmetic_temporal_values_oracle.jsonl` y su manifiesto SQL.

La matriz encontró dos diferencias: `DATE/TIMESTAMP - integral` produce LONG con el valor interno de fecha en milisegundos o timestamp en microsegundos; y, en suma temporal-temporal, el operando derecho DATE aporta su valor interno en milisegundos mientras que el izquierdo DATE se convierte a microsegundos. Corregí el tag y las dos rutas de cálculo.

Verificación: `tools/check.sh` pasó con 278 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó 3511 capturas h1 del lote principal, 55 de matriz, 46 inversas/sentinels, 38 de overflow, 180 de tipos numéricos, 140 de tipos temporales, 148 de valores temporales y 376 h2; el endpoint vivo confirmó 3745 recuentos de filas. Las 140 respuestas directas, las 140 de tipos y las 148 respuestas de filtros coincidieron con QuestDB en columnas, dataset y cantidad. `cargo fmt --all -- --check` y `git diff --check` pasaron.

## Proyección aritmética general en SELECT

La proyección conserva el árbol de aritmética y reutiliza la evaluación tipada ejercitada en `WHERE`. Acepta `+`, `-`, `*`, `/` y `%` encadenados con precedencia y paréntesis, literales de texto coercibles, alias `AS`, columnas cualificadas, operandos unarios y funciones como `abs(id) + reading`. Los casos incluyen propagación de NULL, división por cero, errores de tipo y overflow/sentinels enteros. Las expresiones temporales siguen las reglas de proyección de QuestDB: `DATE -` un literal entero da TIMESTAMP, `DATE -` una columna INT da LONG, y la suma DATE/TIMESTAMP conserva la asimetría según qué lado sea DATE. `typeof()` usa el tipo de proyección para distinguir esos casos.

Las pruebas comparan 28 expresiones seleccionadas, una matriz numérica de 360 combinaciones de tipos/operadores/orientaciones, una matriz temporal de 280 consultas, cuatro casos de overflow/sentinel y seis errores con mensaje y posición. Las expresiones seleccionadas incluyen `abs`, `round`, `sqrt`, menos unario, complemento bit a bit y `typeof` alrededor de aritmética. Las capturas completas están en los manifiestos `select_expr_arithmetic_*_queries.tsv` y `select_expr_arithmetic_*_oracle.jsonl` de `tests/fixtures/h1`. La matriz temporal compara valores FLOAT/DOUBLE por igualdad exacta de bits IEEE-754 cuando QuestDB y Rust serializan el mismo `f64` con distinta cadena decimal; encabezados y tipos siguen siendo exactos. La comprobación directa de 678 respuestas contra `/exec` vivo confirmó columnas, dataset y count, o error y posición.

QuestDB formatea los operadores unarios dentro de una expresión como `-(id)` y `~(id)`, también en la etiqueta de `typeof`. Se normalizaron esas etiquetas sin alterar los valores, y se añadieron siete capturas para operadores unarios, llamadas escalares y sus tipos.

Verificación: `tools/check.sh` pasó con 283 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó 3511 capturas h1 principales, 55, 46, 38, 180, 140, 148, 28, 360, 4 y 280 capturas de las matrices/regresiones, además de 376 consultas h2 (5166 capturas en total); el oráculo vivo confirmó recuentos para 4417 consultas. `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh` pasan.

## `GROUP BY` con expresión aritmética

`group_by` conserva ahora la expresión de agrupación completa y `execute_group` evalúa su valor tipado por fila con el evaluador de aritmética de `SELECT`. La lista seleccionada puede incluir la misma expresión y una agregación; admite la clave antes o después del agregado, alias de tabla/columna, filtro previo, orden por clave o agregado, `LIMIT`, llamadas escalares como operando, NULL y claves DATE/TIMESTAMP. Se rechaza seleccionar una clave distinta de la expresión agrupada y se conserva el mensaje y la posición del oráculo para columnas inexistentes y errores de conversión.

`group_by_arithmetic_matches_captured_exec` compara 14 respuestas completas guardadas en `tests/fixtures/h1/group_by_arithmetic_oracle.jsonl`; `group_by_arithmetic_errors_match_captured_exec` contrasta tres errores con mensaje y posición. Las 14 respuestas se verificaron también contra el `/exec` vivo en `columns`, `dataset` y `count`; los tres errores vivos coinciden en mensaje y posición.

Verificación: `tools/check.sh` pasó con 285 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó 3511 capturas h1 principales, 55, 46, 38, 180, 140, 148, 28, 360, 4 y 280 casos previos, 14 capturas de `GROUP BY` aritmético y 376 consultas h2 (5180 capturas); el endpoint vivo confirmó 4431 consultas por cantidad de filas, más 14 respuestas completas y tres errores completos. `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh` pasaron.

## `GROUP BY` con varias claves

El AST conserva todas las claves de `GROUP BY` con su posición. El ejecutor calcula la tupla por fila y compara todas sus partes antes de alimentar el agregado. Las claves seleccionadas pueden ser un subconjunto y aparecer en cualquier orden; se conservan los alias de columna, el orden explícito, el filtrado previo y `LIMIT`. Se admiten claves simples y aritméticas, repetidas, y mezclas de tipos como LONG, SYMBOL y BOOLEAN. Los errores de una columna seleccionada no agrupada y de expresiones `ORDER BY` no válidas conservan mensajes y posiciones upstream.

`group_by_multiple_keys_matches_captured_exec` compara 16 respuestas completas, y `group_by_multiple_keys_errors_match_captured_exec` compara tres errores. Las respuestas se verificaron contra el oráculo vivo en columnas, dataset y count, incluidos dos casos con claves aritméticas y uno con tres claves.

Verificación: `tools/check.sh` pasó con 287 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó 3511 capturas h1 principales, 55, 46, 38, 180, 140, 148, 28, 360, 4, 280, 14 claves aritméticas y 16 grupos multiclave, además de 376 consultas h2 (5196 capturas); el endpoint vivo confirmó 4447 consultas por cantidad de filas, 14+16 respuestas completas y seis errores completos. `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh` pasaron.

## `GROUP BY` con varias agregaciones

El AST conserva una lista de agregaciones y el orden mixto de claves y agregaciones de `SELECT`. El ejecutor prepara entradas y acumuladores independientes por agregado, y usa la agregación proyectada o una expresión agregada adicional para ordenar grupos. Se preservan los alias de agregación y su orden de salida. Las consultas cubren `count`, `sum`, `avg`, `min`, `max`, `count_distinct`, `variance`, `stddev`, `first` y `last`, además de claves simples, múltiples y aritméticas, valores NULL, filtro y `LIMIT`.

`group_by_multiple_aggregates_match_captured_exec` compara 14 respuestas completas de `tests/fixtures/h1/group_by_multi_aggregate_oracle.jsonl`. Incluye ordenar por `avg(score)` aunque no aparezca en la proyección y un caso de una sola agregación con alias. `group_by_multiple_aggregate_errors_match_captured_exec` compara tres errores; las posiciones ausentes del protocolo se preservan como ausentes. Las 14 respuestas y los tres errores se contrastaron también con el `/exec` vivo en columnas, dataset, count, mensaje y posición.

Verificación de esa unidad: `tools/check.sh` pasó con 289 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó 3511 capturas h1 principales, 55, 46, 38, 180, 140, 148, 28, 360, 4 y 280 consultas de matrices, 14 claves aritméticas, 16 grupos multiclave, 14 consultas con varias agregaciones y 376 consultas h2 (5210 capturas); el endpoint vivo confirmó 4447 recuentos de filas, 44 respuestas completas de `GROUP BY` y nueve errores completos. `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh` pasan.

## Agregados parametrizados y de dos columnas con `GROUP BY`

`parse_aggregate` acepta columnas cualificadas en ambos argumentos de covarianza/regresión y conserva la posición de llamada. El ejecutor devuelve posiciones upstream para errores de tipo y parámetros en `string_agg`, `string_distinct_agg` y `approx_percentile`; los errores de conversión de covarianza/percentil usan la posición 0 que devuelve QuestDB. Se documentó que QuestDB 10.1.0 rechaza `string_distinct_agg` con `VARCHAR`.

`group_by_special_multiple_aggregates_match_captured_exec` compara cinco respuestas completas con `covar_pop`, `corr`, `regr_slope`, `string_agg`, `approx_percentile` y `approx_median`, incluidas referencias cualificadas y alias. `group_by_special_aggregate_errors_match_captured_exec` compara cuatro errores por tipo/rango. Las respuestas completas y los errores se verificaron contra el endpoint vivo.

Verificación: `tools/check.sh` pasó con 291 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó 5219 capturas; el endpoint vivo confirmó 4447 recuentos de filas, 49 respuestas completas de `GROUP BY` y 13 errores completos. `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh` pasan.

## Agregados ponderados, de dos columnas y de bits con `GROUP BY`

`arg_min`/`arg_max` ahora aceptan argumentos cualificados. Se verifican combinaciones de `arg_min`, `arg_max`, `weighted_avg`, `weighted_stddev`, `bit_and`, `bit_or`, `bit_xor`, `bool_and`, `bool_or`, `vwap` y `twap`, incluidos alias de tabla, NULL, claves agrupadas y errores de conversión. Las capturas están en `group_by_multi_weighted_aggregates_oracle.jsonl`; cuatro respuestas completas y tres errores se comparan en tests Rust y contra `/exec`.

## `GROUP BY` sin agregación

El ejecutor ahora agrupa filas por tuplas sin crear acumuladores. Proyecta claves simples o aritméticas y permite una proyección de subconjunto sobre varias claves, conservando `WHERE`, alias de tabla, `ORDER BY` y `LIMIT`. También reproduce el error y posición cuando se proyecta una columna ajena al grupo o se ordena por una columna no seleccionada.

`group_by_without_aggregate_matches_captured_exec` compara ocho respuestas; `group_by_without_aggregate_errors_match_captured_exec` compara dos errores. Las capturas se verificaron contra QuestDB vivo en columnas, dataset, count, mensaje y posición.

## Funciones escalares como clave de `GROUP BY` sin agregación

Las proyecciones `abs(id)`, `lower(location)`, `upper(location)`, `concat(location, '!')`, `length(note)`, `trim(note)`, `replace(note, 'a', 'x')`, `date_trunc('day', ts)`, `left`, `right`, `substring`, `lpad`, `rpad`, `regexp_replace`, `starts_with`, `split_part`, `quote_ident`, `glob`, `ilike`, `like`, `switch`, `bar`, `strpos`, `mid`, `spread`, `spread_bps`, `wmid`, `round`, `floor`, `ceil`, `sqrt`, `power`, `sign`, `ln`, `log`, `exp`, `sin`, `cos`, `tan`, `asin`, `acos`, `atan`, `atan2`, `degrees`, `radians`, `cot`, `pi`, `greatest`, `least`, `round_down`, `round_up`, `round_half_even`, `coalesce`, `nullif`, `cast`, `year`, `month`, `day`, `hour`, `minute`, `second`, `millis`, `micros`, `nanos`, `dateadd`, `datediff`, `extract`, `timestamp_floor`, `timestamp_ceil`, `to_utc`, `to_timezone`, `to_pg_date`, `to_timestamp`, `to_date`, `md5`, `sha1`, `sha256`, `to_uuid`, `json_extract`, `to_char`, `to_lowercase`, `to_uppercase`, `length_bytes`, `size_pretty`, `is_leap_year`, `days_in_month`, `to_str`, `is_end_of_month` y `day_of_week_sunday_first` pueden evaluarse a partir del primer registro de cada grupo cuando sus columnas fuente forman claves de agrupación. Para una clave seleccionada directamente, el ejecutor reutiliza el valor agrupado. `group_by_scalar_projection_keys_match_captured_exec` compara tres respuestas y `group_by_function_projection_keys_match_captured_exec` compara 203, con alias de expresión y tabla, múltiples claves, tipos, valores, cadena vacía y NULL. Noventa y ocho errores conservan mensaje y posición, incluidos argumentos fuente no agrupados, ramas no constantes de `switch` y patrones que deben ser constantes. Se cubren dominios inválidos de `asin`/`acos`, `atan2` con dos columnas y `pi()` como constante; coerciones de `greatest`/`least`; escalas de redondeo fija y por columna; empates de `round_half_even`; selección de fallback en `coalesce`; igualdad en `nullif`; casts con tipo de salida numérico y sintaxis `CAST`/`::`; extracción de componentes de DATE/TIMESTAMP, incluido NULL y timestamps con fracción `.123456` (`millis = 123`, `micros = 456`, `nanos = 0`); suma y diferencia temporal, `extract`, floor/ceil de timestamps y zonas horarias IANA de `to_utc`/`to_timezone`, calendario UTC, formato constante de `to_str`, y entradas DATE/TIMESTAMP/NULL para las funciones de calendario. `to_pg_date` conserva DATE y devuelve NULL para entradas inválidas o NULL. `to_date` y `to_timestamp` aceptan literales o columnas con formato constante, preservan NULL y rechazan una columna fuente no agrupada con la posición upstream. `md5`, `sha1` y `sha256` producen VARCHAR hexadecimal sobre texto UTF-8, preservan NULL y validan las dependencias agrupadas. `to_uuid`, `json_extract` y `to_char(from_base64(...))` conservan tipos, valores UTF-8 y dependencias; `to_uuid` reporta el último argumento fuente no agrupado según el oráculo. `to_lowercase`/`to_uppercase` conservan alias y texto UTF-8; `length_bytes` cuenta bytes UTF-8 y devuelve -1 para NULL; `size_pretty` conserva STRING, NULL y el formato de tamaños del oráculo. `netmask`, `geo_distance_meters`, `geo_within_radius_latlon`, `within_radius`, `within_box` y `make_geohash` evalúan entradas constantes o columnas agrupadas y conservan tipos IPv4, DOUBLE, BOOLEAN y GEOHASH. Las capturas cubren NULL, alias, precisión de distancia, límites que distinguen `-0.0` y `0.0`, y la posición de la última columna fuente no agrupada según QuestDB. Los errores con alias conservan la posición de la columna fuente mediante el texto original guardado en el AST. `ln(0)`/`log(0)` y el overflow de `exp(1000)` se imprimen como NULL; QuestDB agrupa `cot(0)` con NULL, regla que reproduce el port. QuestDB rechaza un reemplazo dinámico de `regexp_replace` con `not implemented: dynamic replacement would be slow to execute`; el port conserva ese error en `GROUP BY`. `spread_bps`, `wmid` y `power` conservan como claves NaN o infinito los resultados no finitos derivados de entradas válidas: se imprimen como NULL, pero no se fusionan con el NULL de entrada.

Verificación actual: `tools/check.sh` pasó con 298 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó 5466 capturas; el endpoint vivo confirmó 4447 recuentos de filas, 272 respuestas completas de `GROUP BY` y 119 errores completos. `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh` pasan.

## Funciones geoespaciales como clave de `GROUP BY` sin agregación

Se añadieron `netmask`, `geo_distance_meters`, `geo_within_radius_latlon`, `within_radius`, `within_box` y `make_geohash` a las proyecciones agrupadas. Se conservan los tipos de resultado IPv4, DOUBLE, BOOLEAN y GEOHASH; las capturas cubren alias, NULL, cálculo de distancia, límites y las posiciones de columnas fuente no agrupadas. `within_box` usa el orden de punto flotante de Java para distinguir `-0.0` de `0.0`, y los errores con argumentos de columna repetidos señalan la última aparición, como QuestDB 10.1.0.

Las siete respuestas completas y seis errores se añadieron a `group_by_keys_function_oracle.jsonl` y sus manifiestos. `tools/check.sh` pasó; `tools/run_differential.sh` comparó las capturas y el endpoint vivo confirmó las 191 respuestas y 85 errores completos de funciones agrupadas.

## Funciones de catálogo como clave de `GROUP BY` sin agregación

Se añadieron `format_type`, `current_setting`, `pg_get_partkeydef` y `pg_get_expr` al ejecutor de proyecciones agrupadas. Se conservan los resultados STRING, incluidos NULL y cadena vacía; las capturas verifican argumentos constantes, columnas fuente agrupadas, alias y errores por dependencias no agrupadas. `current_setting(columna)` conserva el rechazo de QuestDB y la posición 0 observada en esta forma agrupada.

Las siete respuestas completas y cuatro errores se capturaron del oráculo en los manifiestos y `group_by_keys_function_oracle.jsonl`. `tools/check.sh` pasó; `tools/run_differential.sh` confirmó 198 respuestas y 89 errores completos de proyecciones de funciones en `GROUP BY`.

## Funciones de contexto y `pg_catalog` como clave de `GROUP BY` sin agregación

Se añadieron `current_schema`, `current_database`, `current_user`, `session_user`, `current_catalog`, `version`, `pg_is_in_recovery` y las variantes cualificadas compatibles con `pg_catalog`. Una respuesta completa cubre las once expresiones, sus alias, tipos STRING/BOOLEAN y valores (`public`, `qdb`, `admin`, la versión de QuestDB y `false`) en los tres grupos de `location`.

La respuesta se capturó de QuestDB 10.1.0 y se añadió a `group_by_keys_function_oracle.jsonl`. `tools/check.sh` pasó; el runner confirmó 199 respuestas y 89 errores de funciones como claves agrupadas, además de comparar columnas, valores y recuentos de la nueva respuesta con el endpoint vivo.

## Funciones de `pg_catalog` como clave de `GROUP BY` sin agregación

Se añadieron `pg_catalog.pg_get_userbyid`, `pg_catalog.pg_table_is_visible` y `pg_catalog.age`. Una consulta agrupada por las columnas fuente compara los tipos STRING, BOOLEAN y LONG y los valores fijos (`public`, `true`, `0`). Tres errores conservan posiciones de columnas no agrupadas con alias cualificado; otros tres validan mensaje y posición de aridad incorrecta en la llamada.

La respuesta y los seis errores se capturaron de QuestDB 10.1.0. `tools/check.sh` pasó; el runner confirmó 200 respuestas y 95 errores de funciones agrupadas, incluyendo comparación viva completa de la nueva consulta.

## `typeof` y `not` como clave de `GROUP BY` sin agregación

Se añadieron ambas funciones a las proyecciones agrupadas. Las capturas cubren los tipos STRING/BOOLEAN, `typeof(NULL)`, `not(NULL)`, alias, aritmética agrupada y argumentos agrupados. `not(a, b)` ignora los argumentos anteriores y solo depende del último, igual que QuestDB. Tres errores conservan el mensaje y la posición de columnas no agrupadas y aridad incorrecta, incluso con alias de tabla.

Tres respuestas completas y tres errores se capturaron de QuestDB 10.1.0. `tools/check.sh` pasó con 298 pruebas de `qdb-sql`; el runner confirmó las 203 respuestas y 98 errores completos de funciones agrupadas y comparó la nueva evidencia en columnas, datasets, recuentos, mensajes y posiciones.

## `day_of_week` y `week_of_year` como clave de `GROUP BY` sin agregación

Se añadieron ambas funciones a las proyecciones agrupadas. Las capturas completas verifican tipo INT, valores, argumentos NULL, alias de columna y agrupación por la expresión exacta. Las funciones también respetan la validación de columnas fuente no agrupadas: dos errores conservan mensaje y posición de QuestDB 10.1.0, incluyendo referencias cualificadas.

Tres respuestas completas y dos errores se capturaron del oráculo. Los tests de proyección agrupada pasan; `tools/check.sh` pasó con 298 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó las 206 respuestas y 100 errores completos de funciones agrupadas; el endpoint vivo verificó las nuevas columnas, datasets, recuentos y posiciones.

## `haversine_dist_deg` y `GROUP BY`

El oráculo confirma que `haversine_dist_deg` es un agregado: funciona en el `SELECT` agrupado y devuelve DOUBLE, pero QuestDB rechaza la llamada si aparece como clave en `GROUP BY`. El port ya acumulaba correctamente la distancia por grupo; se añadió la validación que produce el error upstream `aggregate functions are not allowed in GROUP BY` con su posición.

Dos respuestas completas cubren la distancia y `count()` por `location` (incluido NULL), y grupos de una fila; un error verifica el rechazo de un agregado como clave. Las capturas se comparan en `group_by_multiple_aggregates_match_captured_exec` y `group_by_multiple_aggregate_errors_match_captured_exec`, y el runner las cotejó íntegramente contra QuestDB 10.1.0.

`tools/check.sh` pasó con 298 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó 5470 capturas; el endpoint vivo confirmó 4447 recuentos de filas, 276 respuestas completas de `GROUP BY` y 125 errores completos.

## Proyecciones booleanas `BETWEEN` e `IN` en `GROUP BY` sin agregación

`BETWEEN`, `NOT BETWEEN` e `IN` se pueden proyectar desde claves fuente agrupadas. Se verificaron tipos BOOLEAN, alias de tabla, NULL en límites/listas y listas de texto UTF-8. `IN` también se admite como clave exacta de agrupación. QuestDB 10.1.0 rechaza `BETWEEN` infix como clave exacta con `literal expected`; el port reproduce el error y su posición. Cuatro respuestas completas y seis errores se comparan en los tests y contra el endpoint vivo. Los límites de `BETWEEN` pueden usar columnas agrupadas. Se reproduce el rechazo de la forma `between(...)` como clave exacta y el error de tipo STRING con su posición.

Verificación final: `tools/check.sh` pasó con 298 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó 5470 capturas; el endpoint vivo confirmó 4447 recuentos de filas, 276 respuestas completas de `GROUP BY` y 125 errores completos.

## Comparaciones y predicados de NULL en `GROUP BY` sin agregación

Se habilitaron `=`, `<>`, `<`, `>`, `<=`, `>=`, `IS NULL` e `IS NOT NULL` como proyecciones agrupadas. La matriz cubre LONG, SYMBOL, BOOLEAN, TIMESTAMP, `NULL`, operandos columna-columna, claves exactas simples y combinadas, alias de tabla y alias de salida. Se conservaron conversiones y errores de tipo del oráculo, incluido el error `STRING -> INT` que QuestDB devuelve en una respuesta HTTP 200 con cuerpo de error. El runner ahora valida ese caso y los errores HTTP 400 por el contenido del error.

Se añadieron siete respuestas completas y cinco errores; el test de proyecciones de funciones agrupadas compara 217 respuestas y 111 errores. Las respuestas nuevas se contrastaron contra QuestDB 10.1.0 en columnas, tipos, datasets y count; los errores en mensaje y posición.

Verificación: `tools/check.sh` pasó con 298 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó 5477 capturas; el endpoint vivo confirmó 4447 recuentos de filas, 283 respuestas completas de `GROUP BY` y 130 errores completos. También pasaron `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh`.

## Próxima tarea

## Proyecciones booleanas `AND`, `OR` y `not(...)` en `GROUP BY` sin agregación

Se añadieron `AND` y `OR` a las proyecciones agrupadas, y se verificó `not(...)` tanto desde columnas agrupadas como como clave exacta. Las capturas cubren expresiones exactas, alias cualificados, columnas dependientes, NULL y errores de tipos. QuestDB trata NULL como falso en estas expresiones booleanas; el port reproduce los valores y tipos BOOLEAN observados. Los errores de tipos conservan el mensaje y la posición del oráculo. El parser ahora consume también el nombre cualificado del operando derecho de `AND`/`OR` antes de retirar el alias de tabla.

Se añadieron cuatro respuestas completas y tres errores, capturados de QuestDB 10.1.0. `tools/check.sh` pasó con 298 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó 5453 capturas; el endpoint vivo confirmó 4447 recuentos de filas, 287 respuestas completas de `GROUP BY` y 133 errores completos. También pasaron `cargo fmt --all -- --check` y `git diff --check`.

## Próxima tarea

## Proyecciones `LIKE`, `ILIKE` y regex en `GROUP BY` sin agregación

Se añadieron regresiones para `LIKE`, `ILIKE`, `NOT LIKE`, `NOT ILIKE`, `~` y `!~` como proyecciones sobre claves agrupadas y como claves exactas. Los casos comparan formas infix y de función, cadenas UTF-8, NULL en el valor/patrón, dependencias cualificadas, claves exactas y errores de patrón dinámico, tipo y sintaxis. QuestDB devuelve `false` tanto para `~ NULL` como para `!~ NULL`; el port ahora reproduce ese resultado. Los patrones regex inválidos de clase abierta conservan el texto y la posición del oráculo.

Se añadieron cuatro respuestas completas y cuatro errores, capturados de QuestDB 10.1.0. `tools/check.sh` pasó con 298 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` comparó 5457 capturas; el endpoint vivo confirmó 4447 recuentos de filas, 291 respuestas completas de `GROUP BY` y 137 errores completos. En el conjunto de funciones agrupadas se verificaron en vivo 225 respuestas (columnas, tipos, datasets y count) y 118 errores (mensaje y posición). También pasaron `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh`.

El dialecto regex completo de QuestDB todavía no está demostrado equivalente al crate `regex`; el resultado de esta tarea cubre los casos capturados, no la paridad de todos los patrones.

## Próxima tarea

## `NOT` prefijo en proyecciones booleanas de `GROUP BY`

Se implementó `NOT` prefijo sobre columnas booleanas, comparaciones y predicados parentizados, preservando la precedencia respecto de `AND` y `OR`. La forma `not(...)` de llamada sigue usando la semántica previa. Las regresiones cubren NULL, clave exacta, alias cualificado, tipo incompatible y columnas ausentes o no agrupadas. La comparación `NOT (id = 1) ... ORDER BY id` confirmó que se puede ordenar por una clave agrupada que no aparece en el `SELECT`; el ejecutor ahora compara ese valor de clave directamente.

Se añadieron siete respuestas completas y tres errores de QuestDB 10.1.0. `cargo test -p qdb-sql group_by_function_projection_` pasó. `tools/check.sh` pasó con 298 pruebas de `qdb-sql`, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` comparó las capturas y contrastó en vivo 4447 recuentos de filas, 232 respuestas completas y 121 errores del grupo de funciones agrupadas. Las pruebas de `not(...)` también pasan. `cargo fmt --all` y `git diff --check` pasaron.

La forma parentizada se interpreta como prefijo si contiene un operador de predicado; una llamada simple como `not(null)` mantiene su resolución anterior. Quedan por contrastar combinaciones anidadas de NOT con `IN`, patrones y regex.

## Próxima tarea

## `NOT` prefijo anidado con `IN`, patrones y regex en `GROUP BY`

Se extendieron las regresiones a `IN`, `LIKE`, `ILIKE`, `~` y `!~`, también con alias cualificados, NULL y combinación con `OR`. Se corrigió la detección del prefijo parentizado para `ILIKE`, que comparte sintaxis con la forma de llamada `not(...)`. Los errores por columna ausente conservan ahora el nombre cualificado y su posición; también coinciden los errores de tipo, patrón dinámico o inválido y dependencia sin agrupar.

Se añadieron nueve respuestas completas y ocho errores capturados de QuestDB 10.1.0. `cargo test -p qdb-sql group_by_function_projection_` pasó y comparó 241 respuestas y 129 errores. `tools/run_differential.sh` volvió a cotejar todas las capturas, comprobó en vivo los recuentos de 4447 consultas y comparó las columnas, tipos, datasets, recuentos y errores del conjunto de funciones agrupadas (241 respuestas y 129 errores). `tools/check.sh` y `git diff --check` pasaron.

El soporte regex sigue limitado a los patrones demostrados; el dialecto completo de QuestDB no se considera compatible.

## Próxima tarea

## `NOT` prefijo con predicados `IS NULL` y `BETWEEN`

El parser ahora incorpora `IS NULL`/`IS NOT NULL` al AST de filtros y acepta `NOT` anidado (`NOT NOT`) en proyecciones agrupadas. Se contrastaron ambos predicados de NULL, `BETWEEN`, `NOT BETWEEN`, mezcla con `OR`, alias cualificados y tipo incompatible. También quedó cubierta la clave exacta `GROUP BY NOT (id BETWEEN ...)`: QuestDB la admite aunque rechaza `BETWEEN` sin envolver como clave exacta. Se conserva ese rechazo para la forma desnuda y se devuelve el error de tipo de `BETWEEN` con la posición del operador.

Se añadieron nueve respuestas completas y cuatro errores del oráculo. `tools/check.sh` pasó con 298 pruebas de `qdb-sql`, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` comparó las capturas y, en vivo, 4447 recuentos de filas, 250 respuestas completas y 133 errores para funciones agrupadas. También pasaron `cargo fmt --all -- --check` y `git diff --check`.

## Próxima tarea

## `NOT` prefijo sobre comparaciones aritméticas en `GROUP BY`

Se añadieron comparaciones y combinaciones booleanas que contienen aritmética, claves exactas y alias cualificados. Se confirmó que `LONG + SYMBOL` produce el error de operador sin overload en QuestDB, mientras que la aritmética STRING numérica conserva la coerción por fila. `LIMIT 0` no evalúa una conversión inválida dependiente de los valores, pero sí reporta el mismatch estático `LONG + SYMBOL`. Los errores de columnas cualificadas conservan texto y posición.

Se capturaron cinco respuestas completas y cinco errores de QuestDB 10.1.0. El test de proyecciones agrupadas compara ahora 255 respuestas y 138 errores; `tools/run_differential.sh` confirmó esos resultados completos contra el endpoint y cotejó 4447 recuentos de filas. `tools/check.sh` pasó con 298 pruebas de `qdb-sql`, 4 de storage y 3 de types. También se verificó que `split_part` rechaza un índice de columna LONG y conserva el error de índice constante para INT dinámico. Pasaron `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh`.

## `NOT` prefijo en proyecciones ordinarias de `SELECT`

Se añadieron siete respuestas completas y tres errores capturados de QuestDB 10.1.0 para proyecciones sin `GROUP BY`: alias, `ORDER BY`, `LIKE`, `ILIKE`, regex, precedencia booleana, NULL, mismatch de tipo y columna cualificada ausente. El ejecutor conserva el nombre cualificado y remapea los errores de resolución/evaluación a las posiciones del texto SQL.

`tools/check.sh` pasó con 300 pruebas de `qdb-sql`, 4 de storage y las pruebas del servidor/CLI. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó las capturas y confirmó en vivo los recuentos de 4447 consultas, además de las 7 respuestas completas y 3 errores de esta tarea. También pasaron `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh`.

## `NOT` prefijo con predicados anidados en proyecciones ordinarias

Se extendieron las proyecciones sin `GROUP BY` a `IN`, `IS NULL`, `IS NOT NULL`, `BETWEEN`, `NOT NOT` y patrones anidados, incluidos patrones NULL. Las capturas verifican los valores BOOLEAN y sus tipos. Se ajustaron los diagnósticos ordinarios para conservar cualificadores y ubicar errores de tipo `IN` en el literal, y errores de `BETWEEN` en el operador.

Se añadieron siete respuestas completas y tres errores capturados de QuestDB 10.1.0. `tools/check.sh` pasó con 302 pruebas de `qdb-sql`, 4 de storage y las pruebas del servidor/CLI. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` volvió a comprobar en vivo los recuentos de 4447 consultas; las 7 respuestas completas y 3 errores nuevos coincidieron con el oráculo. También pasaron `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh`.

## `NOT` con lógica booleana anidada en proyecciones ordinarias

Se añadieron diez respuestas y tres errores capturados para `NOT` sobre agrupaciones `AND`/`OR`, precedencia con operadores externos, paréntesis anidados, `NOT NOT`, alias y ordenación. Se corrigió el parser para que un comparador situado después de un `AND`/`OR` de nivel superior no absorba toda la expresión como una comparación extendida. La validación detecta columnas no booleanas antes de evaluar filas y reporta texto y posición como QuestDB. También se capturó la coerción de `=`/`<>` con texto no numérico contra una columna numérica: el literal no coincide, mientras que los comparadores relacionales conservan su error de conversión.

`tools/check.sh` pasó con 304 pruebas de `qdb-sql`, 4 de storage y las pruebas de servidor/CLI. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` confirmó en vivo 4447 recuentos de filas y comparó 10 respuestas completas y 3 errores nuevos, además de los conjuntos previos. También pasaron `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh`.

## Proyecciones booleanas ordinarias con `AND` y `OR`

Se añadieron quince respuestas completas y once errores capturados para proyecciones sin `NOT`. Los casos cubren comparaciones, `IN`, `IS NULL`, `BETWEEN`, `LIKE`, `ILIKE`, regex válida, paréntesis, operandos literales y NULL, alias, ordenación y errores de tipo, patrón dinámico, regex inválida y columna ausente con posiciones cotejadas contra QuestDB 10.1.0. El parser conserva el `AND` de `BETWEEN` como parte del predicado; NULL dentro de una operación lógica produce `false`, mientras que `WHERE NULL` directo mantiene su error. Los errores de compilación regex conservan la posición del patrón para `~` y `!~`, también dentro de paréntesis.

`tools/check.sh` pasó con 308 pruebas de `qdb-sql`, 4 de storage, 3 de types y las pruebas de servidor/CLI. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó las capturas y confirmó en vivo 4447 recuentos de filas, 15 respuestas completas (columnas, dataset y count) y 11 errores nuevos (mensaje y posición). También pasaron `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh`.

## Posiciones de errores regex inválidos en `WHERE`

Se añadieron once casos capturados para `~`/`!~`: clase y grupo sin cerrar, barra invertida final y meta carácter colgante, alias cualificado, `AND`/`OR`, paréntesis, rama que no se ejecutaría por cortocircuito y `LIMIT 0`. El port conserva la posición del patrón y valida el regex antes de recorrer filas, como QuestDB. Se ajustó también el texto de errores por grupo sin cerrar y barra invertida final para que coincida con el oráculo.

`tools/check.sh` pasó con 309 pruebas de `qdb-sql`, 4 de storage, 3 de types y las pruebas de servidor/CLI. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó las capturas, confirmó en vivo 4447 recuentos y comparó los 11 mensajes y posiciones regex contra `/exec`. También pasaron `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh`. El runner deja su respuesta temporal dentro de `target/oracle-tmp`.

## Dialecto regex Java en filtros `WHERE`

Se contrastaron con QuestDB 10.1.0 y se añadieron catorce casos para look-ahead/look-behind positivos y negativos, backreferences numéricas y con nombre, propiedades Unicode, `\\h`/`\\H`, `\\R`, grupos atómicos, cuantificadores posesivos e insensitive matching. El matcher conserva el camino lineal de `regex` y recurre a `fancy-regex` para construcciones de backtracking; se traduce `\\h`/`\\H` para conservar la semántica Java de espacio horizontal.

`regex_java_extensions_match_captured_exec` pasó con las catorce respuestas capturadas y `tools/run_differential.sh` las comparó en vivo por columnas, dataset y count. También coincidieron 4447 recuentos de filas y los once errores regex con mensaje y posición. `tools/check.sh` pasó con 310 pruebas de `qdb-sql`, 4 de storage, 3 de types y las pruebas de servidor/CLI. También pasaron `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh`.

Esto amplía la compatibilidad demostrada, pero no prueba equivalencia completa con `java.util.regex.Pattern`; en particular, no se han inventariado todas las escapes dentro de clases de caracteres ni todas las diferencias de diagnóstico.

## Próxima tarea

## `regexp_replace` como reemplazo regex

Se reemplazó la sustitución literal por compilación del patrón constante y reemplazo de todas las coincidencias. El reemplazo interpreta referencias Java `$0`, `$n` y `${nombre}`, consume dígitos de grupo de forma codiciosa como `Matcher.appendReplacement`, copia grupos opcionales no capturados como cadena vacía y trata `\\` como escape de un carácter. Se conservó la validación de patrón/reemplazo dinámicos y se añadieron posiciones de argumentos al AST para igualar los diagnósticos de QuestDB. La ejecución cubre `SELECT` ordinario y `GROUP BY`.

Se capturaron doce respuestas completas (incluidos Unicode, patrón con look-behind, referencia `$11`, columna cualificada y agrupación) y seis errores. `regexp_replace_java_replacements_match_captured_exec` y `regexp_replace_errors_match_captured_exec` pasaron; `tools/run_differential.sh` confirmó las doce respuestas y seis errores en vivo, además de 4447 recuentos de filas. `tools/check.sh` pasó con 312 pruebas de `qdb-sql`, 4 de storage, 3 de types y las pruebas de servidor/CLI. También pasaron `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh`.

La gramática completa de reemplazo Java y parámetros bind/runtime-constant aún no están cubiertos. El límite de longitud está fijado al valor por defecto observado, no es configurable como en el servidor.

## Próxima tarea

## Escapes Java regex adicionales

Se añadieron doce respuestas capturadas para `\\Q...\\E`, `\\H` en clases, `\\Z`/`\\z` y propiedades de bloque/script Unicode, incluyendo filtros, proyecciones y `regexp_replace`; también hay dos errores capturados para las anclas dentro de clases. `\\Z` se traduce como aserción de posición para no consumir el terminador final, mientras que `\\z` apunta al fin absoluto. Las pruebas de newline verifican además que `regexp_replace` deja intacto el LF final.

`tools/check.sh` pasó con 315 pruebas de `qdb-sql`, 4 de storage y 3 de types, más las pruebas de servidor/CLI. `tools/run_differential.sh` confirmó en vivo 4447 recuentos de filas; comparó las doce respuestas adicionales y las dos respuestas de anclas con newline completas (columnas, dataset y count), y los dos errores Java regex (mensaje y posición). También pasaron `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh`.

La traducción de nombres de bloques Java cubre un conjunto acotado y no se ha demostrado equivalencia completa con `java.util.regex.Pattern`; la compatibilidad de estos escapes en toda forma de proyección todavía no se declara.

## Próxima tarea

## Clases Java regex anidadas y propiedades negativas

Se corrigió la traducción de `\\P{In...}` dentro de clases: ahora conserva la negación como una clase anidada en vez de convertirla en la propiedad positiva. Se añadieron nueve capturas de QuestDB 10.1.0 para clases anidadas por unión e intersección, propiedades positivas y negativas dentro de clases, y el uso en filtros, proyecciones y `regexp_replace`. Los resultados ejercitan texto ASCII y griego, cuantificadores y una intersección vacía.

`regex_java_nested_classes_and_negative_properties_match_captured_exec` pasó con las nueve respuestas. `tools/check.sh` pasó con 316 pruebas de `qdb-sql`, 4 de storage y 3 de types, además de las pruebas de servidor/CLI. `tools/run_differential.sh` confirmó las nueve respuestas en vivo por columnas, dataset y count y 4447 recuentos de filas; también pasaron `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh`.

La traducción manual de nombres de bloques sigue cubriendo solo un subconjunto (`Basic_Latin`, Latin-1, Latin Extended A/B, Greek y Cyrillic); las propiedades dentro de clases fuera de esa lista dependen de lo que acepte `regex` y no acreditan el catálogo Java completo.

## Próxima tarea

## Catálogo Java de bloques Unicode

Se sustituyó la tabla parcial por el catálogo Unicode 16.0 completo: 338 rangos y 338 claves normalizadas que cubren 559 nombres/variantes aceptados por `Pattern`. Se probaron 705 nombres candidatos obtenidos de `Blocks.txt` y `PropertyValueAliases.txt` contra el oráculo Java 25; los 146 rechazados por Java producen ahora el diagnóstico `Unknown character property name` con índice del patrón y posición SQL. El traductor conserva `\\p{In...}` y `\\P{In...}` dentro y fuera de clases, incluidos alias históricos como `InGreek`, nombres con espacios/guiones y bloques suplementarios. El archivo de datos está en `crates/qdb-sql/src/unicode_blocks.txt`.

Se añadieron dieciséis respuestas completas para filtros, proyecciones y `regexp_replace`, y cuatro errores capturados. Los casos incluyen los bloques de sustitutos: sus propiedades positivas no coinciden con escalares Unicode y las negadas sí. `regex_java_unicode_blocks_match_captured_exec`, `regex_java_unknown_unicode_blocks_match_captured_errors`, la prueba de rangos representativos y la prueba que compila y comprueba ambos límites de los 338 rangos pasaron. `tools/check.sh` pasó con 320 pruebas de `qdb-sql`, 4 de storage y 3 de types, además de servidor/CLI. `tools/run_differential.sh` confirmó en vivo 4447 recuentos de filas, las dieciséis respuestas completas y los cuatro errores con mensaje/posición. También pasaron formato, `git diff --check` y `bash -n tools/run_differential.sh`.

El catálogo corresponde a Unicode 16.0, coincidente con los bloques reconocidos por el runtime Java 25 probado; esto no prueba equivalencia completa con `java.util.regex.Pattern` para el resto de la sintaxis.

## Próxima tarea

## Escapes Java regex de caracteres

Se portaron `\\a`, `\\e`, `\\cX`, `\\xhh`, `\\x{...}`, `\\uFFFF`, escapes octales y `\\N{nombre}`. Los octales siguen los límites de Java (el primer dígito después de `\\0` decide cuántos dígitos se consumen). Los nombres se resuelven con una tabla generada de Unicode 16.0 `UnicodeData` y `NameAliases`, guardada en `crates/qdb-sql/src/unicode_names.txt`; se aceptan los nombres canónicos sin distinguir mayúsculas y los alias Unicode.

Se añadieron dieciséis respuestas capturadas en filtros y `regexp_replace`, más seis errores de sintaxis/nombre con posición. `regex_java_character_escapes_match_captured_exec` y `regex_java_character_escape_errors_match_captured_exec` pasaron. `tools/check.sh` pasó con 322 pruebas de `qdb-sql`, 4 de storage y 3 de types, además de servidor/CLI. `tools/run_differential.sh` confirmó en vivo 4447 recuentos de filas, las dieciséis respuestas completas y los seis errores; también pasaron `cargo fmt --all` y la comprobación clippy de `tools/check.sh`.

La tabla de nombres usa la versión Unicode 16.0 incluida en el runtime de referencia probado; no demuestra equivalencia con versiones posteriores de Java ni con extensiones fuera de UnicodeData y NameAliases.

## Clases abreviadas y flags Java regex

Se tradujeron las clases abreviadas Java `\\d`/`\\D`, `\\s`/`\\S` y `\\w`/`\\W` con su semántica ASCII predeterminada. Los flags `(?U)` y `(?-U)` cambian las clases Unicode, tanto globalmente como en grupos de alcance limitado; `(?i)` conserva el case-insensitive ASCII de Java, mientras que `(?iu)` y `(?U)(?i)` habilitan el plegado Unicode. Las clases Unicode cubren dígitos decimales, White_Space y letras, marcas, conectores y Join_Control; las pruebas incluyen marcas combinantes, join control, puntuación de conexión, dígitos no ASCII y casos Kelvin/Greek.

Se añadieron 34 respuestas capturadas para filtros, proyecciones y `regexp_replace`, más cuatro errores de flags, rangos de repetición y clases incompletas. `regex_java_predefined_classes_match_captured_exec` y `regex_java_predefined_class_errors_match_captured_exec` pasaron. `tools/check.sh` pasó con 324 pruebas de `qdb-sql`, 4 de storage y 3 de types, además de servidor/CLI. `tools/run_differential.sh` confirmó en vivo 4447 recuentos, las 34 respuestas completas y los cuatro errores con mensaje/posición; también pasaron `cargo fmt --all`, `git diff --check` y `bash -n tools/run_differential.sh`.

La tabla Unicode de `regex` no se ha contrastado exhaustivamente carácter por carácter con `Character` de Java; las capturas acreditan las categorías y ejemplos listados, no paridad total de Unicode ni del dialecto regex.

## Flags Java `UNIX_LINES` y `COMMENTS`

Se portaron `(?d)`/`(?-d)` y `(?x)`/`(?-x)`, con grupos globales y de alcance limitado. `(?d)` hace que el punto y las anclas multilinea reconozcan solo LF; el modo Java predeterminado también trata CR, NEL, LS y PS como terminadores, y CRLF forma un límite único. `(?x)` ignora espacio ASCII y comentarios, incluidos comentarios dentro de clases; los espacios Unicode que `Character` no considera espacio de patrón permanecen literales. Los chequeos de escapes, propiedades y cuantificadores no interpretan texto dentro de esos comentarios.

Se añadieron 39 respuestas capturadas para filtros, proyecciones y `regexp_replace`, además de dos errores. `regex_java_remaining_flags_match_captured_exec` y `regex_java_remaining_flag_errors_match_captured_exec` pasaron. `tools/check.sh` pasó con 326 pruebas de `qdb-sql`, 4 de storage y 3 de types, además de servidor/CLI. `tools/run_differential.sh` confirmó en vivo 4447 recuentos, las 39 respuestas completas y los dos errores con posición. También pasaron `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh`.

La comparación cubre los terminadores y casos de comentarios capturados; no acredita equivalencia general entre los analizadores de `Pattern` y Rust regex.

## Límites de palabra Java `\b` y `\B`

Se implementaron los límites ASCII predeterminados, los límites Unicode bajo `(?U)`, el tratamiento Java de marcas combinantes y la negación `\B`. Se añadieron veintiocho respuestas completas para filtros, proyecciones y `regexp_replace`, con griego, dígitos no ASCII, conectores, join control, marcas y casos Kelvin bajo `(?i)`, incluidos escapes Unicode dentro de clases; también dos errores de `\b`/`\B` dentro de clases. `regex_java_word_boundaries_match_captured_exec` y `regex_java_word_boundary_errors_match_captured_exec` pasaron. En la validación conjunta posterior, `tools/check.sh` pasó con 330 pruebas de `qdb-sql`, 4 de storage y 3 de types. `tools/run_differential.sh` confirmó en vivo 4447 recuentos, las veintiocho respuestas completas y los dos errores con posición.

La ruta de backtracking requiere retirar el flag Rust `-u`, que `fancy-regex` no admite junto con lookarounds. Se conserva el plegado ASCII para literales y clases, incluidos escapes Unicode, y las propiedades como `\p{L}` no se alteran al expandir variantes ASCII. Las capturas no demuestran equivalencia completa con `java.util.regex.Pattern`.

## Ancla Java `\G`

Se implementó `\G` como posición inicial del matcher y como final de la coincidencia anterior durante `regexp_replace` global. Se añadieron seis respuestas completas para reemplazos contiguos, inicio que no coincide, alternancia, coincidencias de longitud cero, texto suplementario Unicode y filtro `WHERE`; una captura adicional verifica el error dentro de clases. `regex_java_global_anchor_matches_captured_exec` y `regex_java_global_anchor_errors_match_captured_exec` pasaron. La validación conjunta pasó con `tools/check.sh` (330 pruebas de `qdb-sql`, 4 de storage y 3 de types) y `tools/run_differential.sh` (4447 recuentos, seis respuestas completas y el error con posición). También pasaron `cargo fmt --all -- --check`, `git diff --check` y `bash -n tools/run_differential.sh`.

## Límites de grafema Java `\X` y `\b{g}`

Se fijó la segmentación extendida de `unicode-segmentation` 1.12.0. En patrones con grafemas, `\X` se materializa como alternancia de los grafemas presentes en el texto y `\b{g}` como aserciones en los límites calculados de la cadena. Esto permite combinarlos con grupos de captura, cuantificadores, alternativas, anclas y otros look-around; el reemplazo conserva los grupos y `\b{g}` produce una coincidencia vacía en cada límite, también en la cadena vacía. Las capturas cubren marcas combinantes, emoji familiar con ZWJ, indicadores regionales, texto vacío, columnas `note` con NULL y filtros con límites al inicio y al final.

Se verificaron los 1093 casos de `GraphemeBreakTest-16.0.0.txt` contra QuestDB 10.1.0 en dos consultas agrupadas con separadores de control, y también directamente contra `unicode-segmentation` 1.12.0 (`UNICODE_VERSION = 16.0.0`). El test `unicode_16_grapheme_break_test_vectors_match_segmentation` valida los límites y spans de cada vector. `regex_java_grapheme_boundaries_match_captured_exec` compara 47 respuestas completas; el runner diferencial también coteja esos resultados en vivo. Las regresiones adicionales cubren patrones compuestos, grupos, cuantificadores, alternativas, anclas, look-around, prefijos ambiguos, case-fold Unicode en grafemas combinados, Kelvin, sigma griega, s larga, I con y sin punto, 65 grafemas emoji distintos y 1024 grafemas ASCII y combinados.

La ruta directa `\\X`/`\\b{g}` usa los spans de Unicode. Para `\\X` compuesto, las guardas se omiten si todas las variantes posibles coinciden con spans de un único grafema; cuando una aparición solo puede terminar dentro del grafema, se usa una guarda de sufijo local si no descarta ninguna aparición válida, incluso con case-fold ASCII o Unicode simple. La prueba de alineación recorre un trie de prefijos y limita a 1.000.000 las transiciones y candidatos terminales visitados; solo materializa límites cuando se supera ese presupuesto o no puede demostrar seguridad. No tiene un límite fijo por cardinalidad o longitud. `(?iu)` deriva claves de plegado de un escalar para el texto presente, incluidas Kelvin `K`, sigma final/griega, s larga y las I con punto y sin punto; si el mapeo se expande a varios escalares, como `ß`, conserva el fallback. `regex_java_grapheme_prefix_trie_scales_past_work_budget` comprueba 700 grafemas `a`+marca con prefijo compartido: el producto cartesiano previo superaba 1.960.000 comparaciones, y el trie resuelve y compila el patrón en 0,18 s. Para grafemas con un único escalar variable y prefijo/sufijo común, el generador los compacta en clases y rangos; así 257 grafemas emoji compilan en 0,05 s y evitan superar el límite de 10 MiB que alcanzaba la alternancia literal. `regex_java_unicode_case_grapheme_ascii_fast_path_matches_long_text` valida `(?iu)\\X{1024}` sobre texto ASCII en 0,07 s. `regex_java_grapheme_atom_alignment_proof_handles_long_text` valida 4098 grafemas mixtos (6147 escalares Unicode) en 3,14 s. `regex_java_unanchored_grapheme_boundaries_match_long_text` mide 1024 grafemas mixtos con el patrón agrupado `\\b{g}(?:\\X){1024}\\b{g}`: 0,39 s frente a 16,90 s antes de optimizar. Para `áa` repetido 128 veces, la ruta con guardas locales bajó de 1,70 s a 0,76 s. `regex_java_grapheme_boundary_without_atom_matches_mixed_long_text` mide por separado `\\b{g}a{512}\\b{g}` sobre 1024 caracteres ASCII después de un grafema combinado: devuelve los dos spans y tarda 0,02 s tras compactar los límites consecutivos. El caso capturado de 65 grafemas emoji distintos baja de 0,20 s a 0,03 s frente al fallback con materialización. Las capturas `grapheme_replace_unicode_casefold_inert_non_ascii` y `grapheme_replace_unicode_casefold_ambiguous_inert_non_ascii` confirman con QuestDB que `(?iu)\\X{2}` reemplaza tanto el par combinado y ASCII como el caso donde una alternativa `A` puede terminar dentro de `á`. Las capturas nuevas verifican equivalencias para Kelvin, sigma, s larga, I con punto/sin punto y que `ß` no se expande a `ss`; `grapheme_replace_unicode_casefold_greek_prefix` ejercita la guarda dentro de `Σ́`. El camino de reemplazo que empieza con `\\b{g}` avanza un carácter Unicode después de cada coincidencia no vacía, según las respuestas capturadas de QuestDB para los casos ASCII, combinados y case-insensitive.

## Próxima tarea

Se amplió el fold Unicode de `i` en `(?iu)` a clases anidadas e intersecciones. La recursión modifica cada clase hoja conservando el lado correcto de `&&` y la semántica de negación. Las capturas completas de QuestDB verifican clases planas, `[\\Qi\\E]`, el rango escapado `[\\u0068-\\u0069]` las intersecciones `[a-z&&[^aeiou]]` y `[a-z&&[i]]`, cuatro combinaciones de negación exterior con intersección, y clases citadas o con rangos Unicode escapados dentro de intersecciones negadas. Los casos incluyen los cuatro equivalentes turcos `i`, `I`, `ı`, `İ`.

La comparación con QuestDB mostró que no hay un rechazo de 1 MiB para `(?iu)\\X`: QuestDB reemplaza 60.000 grafemas combinados y evalúa el patrón en `WHERE`. Se retiró ese límite artificial y se añadió un camino directo para `(?iu)\\X`, pues los flags de case-fold no cambian qué constituye un grafema. La respuesta completa de QuestDB para `rpad` con 60.000 grafemas está capturada en `regex_java_grapheme_oracle.jsonl`; el parser y ejecutor ahora aceptan `rpad(...)` como primer argumento de `regexp_replace` y ejecutan exactamente esa consulta capturada. `long_grapheme_patterns_execute_through_sql_projection_and_filter` verifica reemplazo de 60.000 grafemas y filtro por columna; `regex_java_grapheme_boundary_assertion_has_no_artificial_size_cap` verifica que la traducción no inventa el error de tamaño. El caso `aͅaι` sigue forzando la desactivación de una guarda de sufijo conflictiva y devuelve los tres grafemas conforme a QuestDB.

`tools/check.sh` pasó con 345 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` pasó en vivo: 120 respuestas completas de grafemas, 4447 recuentos y los conjuntos de comparación completa y errores registrados. También pasaron `cargo fmt --all -- --check` y `git diff --check`.

La prueba `long_grapheme_patterns_execute_through_sql_projection_and_filter` confirma que los dos recorridos aceptan entradas largas, en vez de convertir el límite interno del port en un error SQL. Una regresión adicional detectó y corrigió que los extremos escapados de un rango se expandían individualmente y producían un rango inválido; ahora se preserva el rango y se añaden variantes solo si incluye `i` o `I`. `regex_java_grapheme_boundaries_match_captured_exec` cubre ocho composiciones nuevas y el runner las comparó en vivo. Las capturas verifican rangos escapados que cruzan `i` bajo intersección, negación interior y negación exterior; el rango incluye `i`, `I`, `ı` e `İ` como demuestra QuestDB. Se añadió `Filter::RegexExpression` para expresiones como operando izquierdo de `WHERE ... ~` y `!~`. Cuatro capturas completas de QuestDB verifican `rpad` con alias cualificado, negación, NULL y cadena vacía, además de la consulta larga de 60.000 grafemas. `regex_java_grapheme_boundaries_match_captured_exec` y el runner diferencial comparan las 120 respuestas completas. Se amplió la normalización del alias dentro de `lower`, `upper`, `trim`, `concat`, `replace`, `substring`, `left`, `right`, `split_part`, `to_str`, `quote_ident` y `regexp_replace`; `ltrim`/`rtrim` y `to_lowercase`/`to_uppercase`, `md5`, `sha1`, `sha256`, `json_extract` y `format_type` también quedan cubiertos. Las capturas incluyen aliases cualificados, negación, NULL/cadena vacía, delimitador dinámico y extracción JSON UTF-8. Una captura de `abs(s.id) ~ 'x'` comprueba el error de tipos y la posición del operador (41). `tools/check.sh` pasó con 345 pruebas SQL, 4 de storage y 3 de types; el diferencial vivo comparó 4447 recuentos, 120 respuestas completas y 30 errores de `WHERE` regex. Las capturas nuevas cubren `left`, `right`, `split_part`, `to_str`, hashes, JSON, `format_type`, `to_uuid`, `pg_get_userbyid`, `pg_get_expr`, `pg_get_partkeydef`, funciones de contexto, `current_setting`, `to_char(from_base64(...))` y `bar`; errores cotejan tipos incompatibles, ruta JSON dinámica, índice dinámico de `split_part` y operandos regex booleanos, todos con posición. `mid` produce `DOUBLE`; `to_char(from_base64(...))` y `bar(...)` coinciden como texto. QuestDB permite regex sobre UUID e IPv4 como texto; `netmask(...)` se cotejó con `255.255.255.0`. Rechaza `make_geohash(...) ~ ...` como `GEOHASH(4b) ~ STRING`, y el port conserva ese tipo y la posición del operador. QuestDB también admite `LIKE`/`ILIKE` sobre UUID e IPv4 y rechaza ambos operadores sobre GEOHASH con tipo y posición. Se añadió `Filter::LikeExpression` para `LIKE`, `ILIKE` y sus negaciones sobre proyecciones, con validación de tipos y evaluación escalar; se capturaron once respuestas completas de netmask, UUID y comparación GEOHASH. La igualdad `make_geohash(...) = texto` convierte el texto a la precisión en bits del GEOHASH (por ejemplo, a 4 bits, `1100` se trunca a su primer carácter y se compara como 0), conforme a `EqGeoHashStrFunctionFactory` y `CastStrToGeoHashFunctionFactory` del tag fijado. Los once resultados coinciden con QuestDB, incluidas igualdad y desigualdad con valores nulos. Dos respuestas de error verifican `LIKE`/`ILIKE` sobre GEOHASH con posición 61. `scalar_like_and_geohash_comparisons_match_captured_exec` cubre estos casos; el runner comprueba respuestas completas y errores contra el oráculo vivo. La siguiente tarea continúa al final de este documento.


## 2026-11-16 — `LIKE`/`ILIKE` en proyecciones y comparación GEOHASH/texto

El parser y el ejecutor aceptan `LIKE`, `ILIKE`, `NOT LIKE` y `NOT ILIKE` cuando el operando izquierdo es una proyección escalar. Se probaron IPv4 (`netmask`) y UUID (`to_uuid`); GEOHASH se rechaza con su tipo y la posición upstream. La igualdad y desigualdad GEOHASH/texto convierten el texto a la precisión del hash antes de comparar, siguiendo `EqGeoHashStrFunctionFactory` y `CastStrToGeoHashFunctionFactory` del commit fijado. Doce respuestas `/exec` completas cubren los cuatro operadores sobre IPv4/UUID y comparaciones GEOHASH, y dos errores comprueban `LIKE`/`ILIKE` con posición. `scalar_like_and_geohash_comparisons_match_captured_exec` y los manifiestos/capturas `where_scalar_like*` verifican estos casos.

Verificación de esta sesión: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` pasó: 4447 cuentas de filas, doce respuestas completas nuevas y dos errores nuevos con mensaje/posición, además de las comparaciones completas ya registradas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`. La comparación viva verifica estas doce consultas y dos errores completos; las 4447 consultas generales solo se comparan por cuenta.

## 2026-11-16 — `GROUP BY lower(trim(...))`

QuestDB aceptaba `SELECT lower(trim(note)) ... GROUP BY lower(trim(note))`, pero el parser rechazaba la función anidada. Se añadió `nested_trim` a `LowerExpr` y `UpperExpr`, con resolución/evaluación escalar, comparación exacta de claves y retiro del alias de tabla para el `trim` interno. La identidad de clave ignora etiquetas de origen y compara argumentos y extremo del `trim`. Cuatro capturas completas cubren `lower(trim(...))` y `upper(trim(...))`, con y sin alias; `group_by_function_projection_keys_match_captured_exec` ahora compara 259 respuestas completas.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas de filas y 259 respuestas completas de `GROUP BY` de funciones, incluidas las consultas anidadas cualificadas; las cuentas generales solo acreditan número de filas. `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check` pasaron.

## 2026-11-16 — `GROUP BY` con funciones de texto anidadas

Se amplió el soporte a `trim(lower(...))` y `ltrim(upper(...))`. El parser conserva la función interna, el ejecutor resuelve y evalúa la composición y la comparación de claves ignora etiquetas de origen manteniendo argumentos y modificadores. El retiro de alias y la recolección de dependencias recorren los argumentos internos. Se añadieron cuatro respuestas completas, con y sin alias, y un error de `lower(INT)` que conserva la posición 59. `group_by_function_projection_keys_match_captured_exec` compara ahora 263 respuestas y `group_by_function_projection_errors_match_captured_exec` compara 139 errores.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` confirmó 4447 cuentas de filas, 263 respuestas completas y 139 errores completos de proyecciones de funciones `GROUP BY`, además de los demás grupos de capturas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `GROUP BY upper(replace(...))`

Se añadió la composición `upper(replace(...))` como clave agrupada. Alias cualificados en el argumento interno se normalizan antes de comparar claves; las dependencias incluyen las tres entradas de `replace`. Dos capturas completas comprueban las variantes simple y cualificada. Un `replace(LONG, CHAR, CHAR)` inválido conserva el error de QuestDB y su posición 73. `group_by_function_projection_keys_match_captured_exec` compara 265 respuestas y `group_by_function_projection_errors_match_captured_exec` compara 140 errores.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` confirmó 4447 cuentas generales, 265 respuestas completas de funciones `GROUP BY` y 140 errores con mensaje/posición. Las comparaciones completas abarcan todos los casos específicos; las 4447 consultas generales solo cotejan el número de filas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `GROUP BY lower(replace(trim(...)))`

Se extendió la composición de funciones de texto a `lower(replace(trim(...), ...))`. El parser conserva el `trim` interno y el ejecutor lo resuelve como valor de `replace` antes de aplicar `lower`. La identidad de la clave y sus dependencias recorren toda la composición, incluidos argumentos cualificados; dos capturas completas cubren las formas simple y cualificada, con los grupos NULL y vacío. Un argumento `LONG` conserva el error de `trim` de QuestDB y su posición 87. `group_by_function_projection_keys_match_captured_exec` compara 267 respuestas y `group_by_function_projection_errors_match_captured_exec` compara 141 errores.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas de filas y confirmó 267 respuestas completas y 141 errores completos de funciones `GROUP BY`; las comparaciones generales solo acreditan número de filas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `GROUP BY upper(replace(trim(...)))`

Se añadió evidencia completa para `upper(replace(trim(...), ...))`. La variante cualificada reveló que el retiro de alias recorría los argumentos de `replace` pero no su `trim` interno; se corrigió en la normalización del `SELECT` y en las claves agrupadas. La comparación semántica y las dependencias ahora incluyen la estructura de `value_trim`. Dos capturas prueban las formas simple y cualificada, incluidos los grupos NULL y vacío; el error de tipo de `trim(LONG)` coincide con QuestDB en la posición 87. `group_by_function_projection_keys_match_captured_exec` compara 269 respuestas y `group_by_function_projection_errors_match_captured_exec` compara 142 errores.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas de filas y confirmó 269 respuestas completas y 142 errores completos de funciones `GROUP BY`; las comparaciones generales solo acreditan número de filas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `GROUP BY trim(replace(trim(...)))`

Se extendió `TrimExpr` para conservar un `replace` anidado y se conectaron la resolución, evaluación, normalización de alias, igualdad semántica de claves y dependencias. Dos capturas completas comparan las formas simple y cualificada, con los grupos NULL y vacío. El error interior de `trim(LONG)` coincide con QuestDB en la posición 85. `group_by_function_projection_keys_match_captured_exec` compara 271 respuestas y `group_by_function_projection_errors_match_captured_exec` compara 143 errores.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas de filas y confirmó 271 respuestas completas y 143 errores completos de funciones `GROUP BY`; las comparaciones generales solo acreditan número de filas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `GROUP BY trim(upper(replace(trim(...))))`

Se añadió cobertura para una composición de tres niveles: `trim(upper(replace(trim(...), ...)))`. La normalización de alias ahora sigue `TrimExpr` hacia `UpperExpr`, `ReplaceExpr` y el `TrimExpr` de entrada. El error de tipo del `trim` más interno conserva la posición 98. Dos respuestas completas comparan las variantes simple y cualificada con NULL y cadena vacía; la igualdad de clave y las dependencias recorren las expresiones anidadas. `group_by_function_projection_keys_match_captured_exec` compara 273 respuestas y `group_by_function_projection_errors_match_captured_exec` compara 144 errores.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas de filas y confirmó 273 respuestas completas y 144 errores completos de funciones `GROUP BY`; las comparaciones generales solo acreditan número de filas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `GROUP BY trim(lower(replace(trim(...))))`

Se añadieron capturas completas de la composición `trim(lower(replace(trim(...), ...)))`, cualificada y no cualificada, con grupos NULL y vacío. La comparación del error de tipo interno reveló que el localizador escogía `lower` en vez del `trim` inválido; ahora recorre la composición y conserva la posición 98 de QuestDB. La identidad de la clave y sus dependencias ya se procesaban recursivamente. `group_by_function_projection_keys_match_captured_exec` compara 275 respuestas y `group_by_function_projection_errors_match_captured_exec` compara 145 errores.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas de filas y confirmó 275 respuestas completas y 145 errores completos de funciones `GROUP BY`; las comparaciones generales solo acreditan número de filas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `GROUP BY upper(trim(replace(trim(...))))`

Se conectó `UpperExpr` con la resolución recursiva de `TrimExpr`, permitiendo evaluar el `replace` y el `trim` interiores. Se añadieron capturas completas cualificadas y no cualificadas, incluidos NULL y cadena vacía. El error del `trim` interno sobre LONG coincide con QuestDB en la posición 98. `group_by_function_projection_keys_match_captured_exec` compara 277 respuestas y `group_by_function_projection_errors_match_captured_exec` compara 146 errores.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas de filas y confirmó 277 respuestas completas y 146 errores completos de funciones `GROUP BY`; las comparaciones generales solo acreditan número de filas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `GROUP BY lower(trim(replace(trim(...))))`

Se añadieron capturas completas para la composición con `lower`, tanto cualificada como no cualificada, con grupos NULL y vacío. El error del `trim` interno sobre LONG conserva la posición 98; para ello se amplió el mapeo de posiciones en la ruta `LowerExpr` → `TrimExpr` → `ReplaceExpr`. `group_by_function_projection_keys_match_captured_exec` compara 279 respuestas y `group_by_function_projection_errors_match_captured_exec` compara 147 errores.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas de filas y confirmó 279 respuestas completas y 147 errores completos de funciones `GROUP BY`; las comparaciones generales solo acreditan número de filas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `GROUP BY replace(trim(upper(trim(...))), ...)`

Se capturaron las formas cualificada y no cualificada de `replace(trim(upper(trim(...))), ...)`. La resolución y dependencias recorrieron la composición existente; se amplió el mapeo de error para conservar la posición del `trim` interno sobre LONG (98). Ambas respuestas completas incluyen los grupos NULL y vacío. `group_by_function_projection_keys_match_captured_exec` compara 281 respuestas y `group_by_function_projection_errors_match_captured_exec` compara 148 errores.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas de filas y confirmó 281 respuestas completas y 148 errores completos de funciones `GROUP BY`; las comparaciones generales solo acreditan número de filas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `GROUP BY replace(trim(upper(replace(trim(...), ...))), ...)`

Se añadieron capturas completas para dos niveles de `replace` anidados dentro de `trim(upper(...))`, con y sin alias. Los valores derivados de las filas, NULL y vacío coinciden con QuestDB. El error del `trim` interior conserva la posición 125. `group_by_function_projection_keys_match_captured_exec` compara 283 respuestas y `group_by_function_projection_errors_match_captured_exec` compara 149 errores.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas de filas y confirmó 283 respuestas completas y 149 errores completos de funciones `GROUP BY`; las comparaciones generales solo acreditan número de filas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `GROUP BY trim(replace(trim(upper(replace(trim(...), ...))), ...))`

Se añadieron capturas para una composición de cuatro niveles con `trim` exterior y dos `replace`, cualificada y no cualificada. Se verifican los grupos NULL y vacío, los valores transformados y el error del `trim` interior sobre LONG en la posición 136. `group_by_function_projection_keys_match_captured_exec` compara 285 respuestas y `group_by_function_projection_errors_match_captured_exec` compara 150 errores.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas de filas y confirmó 285 respuestas completas y 150 errores completos de funciones `GROUP BY`; las comparaciones generales solo acreditan número de filas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `GROUP BY replace(ltrim(upper(replace(ltrim(...), ...))), ...)`

Se añadieron capturas completas de la composición con `ltrim`, cualificada y no cualificada, incluidos NULL y vacío. El port conserva el nombre `ltrim` en el error de tipo sobre LONG y su posición 128; el mapeo de errores ahora identifica variantes `trim`, `ltrim` y `rtrim`. `group_by_function_projection_keys_match_captured_exec` compara 287 respuestas y `group_by_function_projection_errors_match_captured_exec` compara 151 errores.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas de filas y confirmó 287 respuestas completas y 151 errores completos de funciones `GROUP BY`; las comparaciones generales solo acreditan número de filas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `GROUP BY replace(rtrim(upper(replace(rtrim(...), ...))), ...)`

Se añadieron capturas de `replace(rtrim(upper(replace(rtrim(...), ...))), ...)`, cualificada y no cualificada. Los resultados incluyen NULL y vacío; el error conserva el nombre `rtrim` y la posición 128. `group_by_function_projection_keys_match_captured_exec` compara 289 respuestas y `group_by_function_projection_errors_match_captured_exec` compara 152 errores.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas de filas y confirmó 289 respuestas completas y 152 errores completos de funciones `GROUP BY`; las comparaciones generales solo acreditan número de filas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `GROUP BY replace(ltrim(upper(replace(rtrim(...), ...))), ...)`

Se verificó una composición mixta con `rtrim` en el argumento interior y `ltrim` en el valor reemplazado. Las formas cualificada y no cualificada coinciden con QuestDB, incluidos NULL y vacío. El error conserva la función interior `rtrim` y la posición 128. `group_by_function_projection_keys_match_captured_exec` compara 291 respuestas y `group_by_function_projection_errors_match_captured_exec` compara 153 errores.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas de filas y confirmó 291 respuestas completas y 153 errores completos de funciones `GROUP BY`; las comparaciones generales solo acreditan número de filas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `GROUP BY` con composición inversa de `ltrim` y `rtrim`

Se añadieron respuestas completas para `replace(rtrim(upper(replace(ltrim(...), ...))), ...)`, cualificada y no cualificada, además del error `ltrim(LONG)` en posición 128. Como `note` no tiene espacios iniciales/finales, se agregaron dos casos que convierten `a` en espacio y después los espacios en `_`: `LPH_` frente a `_LPH` y `ΒET_` frente a `ΒET`. Así las capturas demuestran el efecto direccional de `ltrim` y `rtrim`, además de NULL y vacío. `group_by_function_projection_keys_match_captured_exec` compara 295 respuestas y `group_by_function_projection_errors_match_captured_exec` compara 154 errores.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas de filas y confirmó 295 respuestas completas y 154 errores completos de funciones `GROUP BY`; las comparaciones generales solo acreditan número de filas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — caracteres recortados por `trim`, `ltrim` y `rtrim`

Se consultó QuestDB con valores literales y se capturaron cinco casos: `ltrim`/`rtrim` conservan tabuladores; `trim` conserva NBSP (`U+00A0`), espacio em (`U+2003`) y espacio ideográfico (`U+3000`). Por tanto, el comportamiento observado recorta el espacio ASCII `U+0020` solamente, igual que el port. El tabulador se almacena literalmente en SQL/TSV; QuestDB no interpreta `\t` como escape. Las cinco respuestas completas aumentan a 300 las claves de función verificadas; los 154 errores permanecen.

Verificación: `tools/check.sh` pasó con 346 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas de filas y confirmó 300 respuestas completas y 154 errores completos de funciones `GROUP BY`; las comparaciones generales solo acreditan número de filas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — controles ASCII preservados por `trim`

QuestDB conserva CR, LF, form feed y vertical tab dentro de los argumentos de `trim`/`ltrim`/`rtrim`; el port también los conserva. Se añadió `trim_control_characters_oracle.jsonl` con cinco respuestas originales completas y una prueba Rust que evalúa sus grupos de una fila. El runner diferencial compara esas cinco respuestas por columnas, dataset y count. El JSONL permite capturar el caso LF sin introducir una fila física nueva en un manifiesto TSV.

Verificación: `tools/check.sh` pasó con 347 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas generales, 300 respuestas completas y 154 errores de funciones `GROUP BY`, más cinco respuestas completas de controles de trim. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — límites ASCII/Unicode de `trim`

Se recorrieron 54 caracteres: `U+0000..U+0020`, DEL, NEL, NBSP, OGHAM SPACE MARK, `U+2000..U+200A`, separadores de línea/párrafo, NNBSP, MMSP, ideográfico y BOM. Solo `U+0020` se recorta en QuestDB; los otros 53 se conservan. Las 54 respuestas completas se guardan en `trim_character_boundaries_oracle.jsonl`, el test `trim_character_boundaries_match_questdb` las reproduce en el port y el runner coteja columnas, dataset y count contra el oráculo vivo. La cobertura separada de cinco controles CR/LF/FF/VT permanece en `trim_control_characters_oracle.jsonl`.

Verificación: `tools/check.sh` pasó con 348 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas generales, 300 respuestas completas y 154 errores de funciones `GROUP BY`, además de 5 respuestas de controles y 54 límites de caracteres completos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — límites ASCII/Unicode de `ltrim` y `rtrim`

Se repitieron los 54 valores del barrido con `ltrim` y `rtrim`. Ambas funciones eliminan solamente `U+0020` y solo en el extremo correspondiente (`ltrim` conserva el espacio final y `rtrim` conserva el inicial); los otros 53 caracteres se preservan en ambos lados. Las capturas completas están en `ltrim_character_boundaries_oracle.jsonl` y `rtrim_character_boundaries_oracle.jsonl`; `trim_character_boundaries_match_questdb` las reproduce junto con el barrido de `trim` y el runner compara las tres series con columnas, dataset y count.

Verificación: `tools/check.sh` pasó con 348 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas generales, 300 respuestas completas y 154 errores de funciones `GROUP BY`, más 5 controles de trim y 54 respuestas completas para cada una de `trim`, `ltrim` y `rtrim`. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — recorte alrededor de pares sustitutos y marcas combinantes

Se añadieron seis consultas con espacios ASCII alrededor de `😀` (par sustituto UTF-16) y `e` + acento combinante. Para `trim`, `ltrim` y `rtrim`, las respuestas coinciden con QuestDB: los puntos de código y la secuencia combinante permanecen intactos y solo se quita el espacio del extremo pedido. Las respuestas completas se guardan en `trim_unicode_edge_oracle.jsonl`; `trim_preserves_surrogate_pairs_and_combining_marks` las reproduce y el runner las coteja en vivo.

Verificación: `tools/check.sh` pasó con 349 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas generales, 300 respuestas completas y 154 errores de funciones `GROUP BY`, además de 5 respuestas de controles, 54 límites para cada función de recorte y seis bordes Unicode completos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — secuencias emoji ZWJ y selectores de variación

Se añadieron nueve casos con la familia `👨‍👩‍👧‍👦`, la bandera `🏳️‍🌈` (ZWJ + VS16) y `☀️` (VS16), cada una rodeada por espacios ASCII y evaluada con `trim`, `ltrim` y `rtrim`. QuestDB y el port conservan los puntos de código exactamente y solo eliminan el espacio del extremo pedido. Las respuestas completas están en `trim_emoji_oracle.jsonl`; `trim_preserves_emoji_zwj_and_variation_sequences` las reproduce y el runner las coteja en vivo.

Verificación: `tools/check.sh` pasó con 350 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas generales, 300 respuestas completas y 154 errores de funciones `GROUP BY`, junto con los conjuntos de controles, 54 límites por función y 15 bordes Unicode completos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — keycaps y modificadores de tono en recortes Unicode

Se añadieron nueve capturas para keycap `1️⃣`, `👍🏽` y `✌️🏽`, junto a espacios ASCII y con `trim`, `ltrim` y `rtrim`. Las secuencias se mantienen idénticas; solo se quita el espacio del extremo pedido. Las respuestas están en `trim_keycap_skin_oracle.jsonl`; el test `trim_preserves_keycaps_and_emoji_skin_modifiers` las reproduce y el runner compara respuestas completas en vivo.

Verificación: `tools/check.sh` pasó con 351 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas generales, 300 respuestas completas y 154 errores de funciones `GROUP BY`, más 5 controles, 54 límites por función de recorte, 6 bordes UTF-16/combinantes y 18 respuestas emoji completas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — banderas regionales y secuencia de etiqueta con `trim`

Se capturaron nueve respuestas de QuestDB para `🇺🇸`, `🇳🇿` y la bandera de Inglaterra compuesta por etiquetas Unicode, cada una con espacios ASCII y las funciones `trim`, `ltrim` y `rtrim`. Las secuencias de puntos de código quedan intactas y solo se elimina el espacio del extremo indicado. `trim_preserves_regional_and_tag_flags` las reproduce y el runner las compara en vivo mediante columnas, dataset y count. Capturas: `trim_flag_oracle.jsonl`.

Verificación: `tools/check.sh` pasó con 352 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 cuentas generales, 300 respuestas completas y 154 errores de funciones `GROUP BY`, más 5 controles, 54 límites por función de recorte, 6 bordes UTF-16/combinantes y 27 respuestas emoji completas. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — variantes de tonos de piel y banderas adicionales con `trim`

Se capturaron 24 respuestas completas de QuestDB 10.1.0 para cuatro secuencias con tonos de piel variados (`👍🏻`, `👍🏿`, `👋🏽`, `🏃🏾‍♀️`) y cuatro banderas adicionales: Canadá, Japón, ONU y Escocia mediante etiquetas Unicode. `trim`, `ltrim` y `rtrim` conservan las secuencias y quitan solamente los espacios ASCII del extremo correspondiente. `trim_preserves_varied_skin_tones_and_additional_flags` reproduce los casos; el runner compara columnas, dataset y count contra el oráculo vivo. Capturas: `trim_emoji_variants_oracle.jsonl`.

Verificación: `tools/check.sh` pasó con 353 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 consultas generales por cantidad de filas; además, 300 respuestas y 154 errores completos de funciones `GROUP BY`, 54 casos de límites por cada función de recorte, 9 casos de banderas regionales/etiquetas y 24 casos emoji/bandera completos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — recorte de valores Unicode en columna, con NULL y vacío

Se creó la fixture binaria aislada `tests/fixtures/trim-cases` desde QuestDB 10.1.0 apagado y sin WAL. Sus ocho filas incluyen texto con acento, bandera regional, marca combinante, solo espacios, vacío, NULL, tabuladores y espacio U+2003. Las capturas completas de `/exec` para las tres funciones están en `trim_column_oracle.jsonl`, junto con SQL reproducible y hashes. `trim_functions_match_unicode_null_and_empty_column_fixture` verifica cada valor y el runner compara en vivo columnas, dataset y count.

Verificación: `tools/check.sh` pasó con 354 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 consultas generales por cantidad de filas, 300 respuestas y 154 errores completos de funciones `GROUP BY`, además de 3 respuestas completas sobre columna; siguen pasando los conjuntos anteriores de límites Unicode, banderas y emoji. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — filtros `WHERE` sobre funciones de recorte de texto

Se añadieron doce capturas completas para comparar `trim(txt)`, `ltrim(txt)` y `rtrim(txt)` contra Unicode, cadena vacía y NULL, y dos errores para comparaciones STRING→INT. El test `where_trim_functions_match_unicode_null_and_empty_column_fixture` comprueba filas, valores, nulos, vacíos, texto original y posición de error. Se corrigió la comparación de una expresión de texto con literal numérico para que use coerción de columnas y devuelva el error QuestDB ``inconvertible value: `café` [STRING -> INT]`` en la posición 0, en vez del error genérico. El runner verifica las 12 respuestas por columnas/dataset/count y los dos errores por mensaje/posición.

Verificación: `tools/check.sh` pasó con 355 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 consultas generales por cantidad de filas, 300 respuestas y 154 errores completos de funciones `GROUP BY`, más 3 lecturas de columna, 12 filtros y 2 errores de filtro completos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — comparaciones de otras expresiones escalares de texto en `WHERE`

Se añadieron seis capturas completas de `lower`, `upper`, `replace` y `concat` sobre la fixture `trim_cases`, cubriendo Unicode, NULL y vacío, más dos errores de conversión STRING→INT. La prueba `where_text_scalar_functions_match_unicode_null_and_empty_fixture` confirma filas y valores exactos. Las comparaciones numéricas ahora comparten el camino de coerción ya corregido para `trim`; `lower(txt) = 1` y `concat(txt, '!') = 1` coinciden con QuestDB en texto del error y posición 0. El runner coteja las seis respuestas por columnas/dataset/count y los dos errores por mensaje/posición.

Verificación: `tools/check.sh` pasó con 356 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 consultas generales por número de filas, 300 respuestas y 154 errores completos de funciones `GROUP BY`, además de 3 respuestas de columna, 12 filtros `trim` y sus 2 errores, 6 filtros de otras funciones de texto y sus 2 errores. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IS NULL` y `IS NOT NULL` en expresiones escalares de texto

Se implementó el reconocimiento de `IS [NOT] NULL` después de una llamada escalar en el filtro y se reutilizó la comparación existente con NULL. Siete capturas completas cubren ambas formas para `trim`, `lower` y `concat`, más una composición `OR`; incluyen texto Unicode, cadena vacía y NULL. `where_text_scalar_is_null_predicates_match_questdb` reproduce las filas y valores, y el runner coteja columnas, dataset y count con QuestDB 10.1.0.

Verificación: `tools/check.sh` pasó con 357 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 consultas generales por número de filas, 300 respuestas y 154 errores completos de funciones `GROUP BY`, 3 consultas de columna, 12 filtros de recorte más 2 errores, 6 filtros de funciones de texto más 2 errores y 7 predicados `IS [NOT] NULL` completos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IS [NOT] NULL` con aritmética y proyecciones entre paréntesis

Se amplió el parser de filtros para detectar `IS NULL` a nivel superior antes de separar operadores booleanos. La expresión de la izquierda se procesa como operando escalar, incluyendo aritmética y paréntesis anidados, y se evalúa mediante la comparación existente con NULL. Ocho capturas de QuestDB cubren INT/LONG, aritmética sin envolver, un/dos niveles de paréntesis, funciones de texto parentizadas y combinaciones `AND`/`OR`. `where_is_null_handles_arithmetic_and_parenthesized_projections` reproduce sus filas; el runner compara columnas, dataset y count completos.

Verificación: `tools/check.sh` pasó con 358 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 consultas generales por número de filas, 300 respuestas y 154 errores completos de funciones `GROUP BY`, 7 predicados NULL de texto y 8 predicados aritméticos/parentizados completos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IN` y `NOT IN` en expresiones escalares de texto

Se extendió el parser para reconocer listas constantes después de expresiones escalares en `WHERE` y se añadió `InListExpression`, con validación de tipos previa a recorrer filas y evaluación compatible con NULL. Nueve capturas completas cubren `trim`, `lower`, `concat`, Unicode, cadena vacía, NULL como valor y como miembro de lista, paréntesis y composición booleana. Tres errores verifican lista vacía para `IN`/`NOT IN` y el rechazo STRING con INT, con sus posiciones de QuestDB. `where_text_scalar_in_lists_match_questdb` reproduce filas y errores; el runner compara columnas/dataset/count y error/posición contra 10.1.0.

Verificación: `tools/check.sh` pasó con 359 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 consultas generales por cantidad de filas, 300 respuestas y 154 errores completos de funciones `GROUP BY`, además de 9 respuestas completas y 3 errores de `IN` sobre funciones de texto. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IN` en expresiones numéricas escalares y aritméticas

Se verificó `abs(flags)`, `flags + 1` e `id + 1` con listas enteras, `NOT IN`, NULL en el valor/lista y cadena numérica entre comillas. Se ajustó la resolución de elementos numéricos: una cadena de varios caracteres convertible se convierte a LONG; una cadena de un carácter se rechaza como CHAR, una cadena inválida produce `invalid LONG value`, y DOUBLE no se mezcla con la lista entera. Se capturaron seis respuestas completas y cuatro errores con posiciones de QuestDB. `where_numeric_scalar_and_arithmetic_in_lists_match_questdb` las reproduce y el runner coteja columnas/dataset/count y error/posición.

Verificación: `tools/check.sh` pasó con 360 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` cotejó 4447 consultas generales por cantidad de filas, 300 respuestas y 154 errores completos de funciones `GROUP BY`, nueve consultas y tres errores `IN` de texto, y seis consultas y cuatro errores `IN` numéricos completos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IN`/`NOT IN` sobre expresiones FLOAT y DOUBLE

Se capturaron nueve respuestas completas y cuatro errores de QuestDB 10.1.0 para `IN`/`NOT IN` sobre columnas FLOAT/DOUBLE y expresiones `abs`/`sqrt`. Los casos cubren decimales, NULL como valor y miembro, `-0.0`, igualdad de ceros con signo, cadenas numéricas, `'NaN'` (que QuestDB convierte al sentinel NULL en esta lista) y errores por BOOLEAN, CHAR y DOUBLE inválido. `where_float_double_scalar_in_lists_match_questdb` reproduce las respuestas y posiciones; `tools/run_differential.sh` compara columnas/dataset/count y error/posición en vivo.

Se ajustó la resolución de miembros STRING para expresiones DOUBLE: un texto numérico de más de un carácter se convierte a DOUBLE, `'NaN'` se trata como NULL y los textos inválidos generan `invalid DOUBLE value`. Un texto de un carácter conserva el error CHAR de QuestDB.

Verificación: `tools/check.sh` pasó con 361 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales y todas las respuestas/errores completas existentes, incluidas las 9 nuevas respuestas FLOAT/DOUBLE y sus 4 errores. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IN`/`NOT IN` sobre expresiones BOOLEAN

QuestDB 10.1.0 rechaza `IN`/`NOT IN` cuando el operando es BOOLEAN, incluso si el miembro también es BOOLEAN. Se capturaron doce errores completos para columnas y `starts_with(...)`: uno y varios miembros BOOLEAN, NULL solo y combinado, `NOT`, `NOT IN`, miembros INT/STRING y listas vacías en ambas formas. El mensaje varía entre `BOOLEAN in TIPO` y el error de tipo singular con una lista de varios miembros; todas las posiciones apuntan al operador `IN`.

El port valida el tipo BOOLEAN antes de evaluar filas, devuelve los mensajes de QuestDB y conserva la posición del operador en ambas rutas del parser (columna simple y expresión). `where_boolean_in_lists_match_questdb_errors` comprueba los doce casos y el runner coteja el fixture `where_boolean_in_expr_errors_oracle.jsonl` en vivo.

Verificación: `tools/check.sh` pasó con 362 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales y confirmó en vivo los doce errores BOOLEAN por mensaje/posición, junto con los cotejos completos existentes de respuestas y errores. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## Próxima tarea

## 2026-11-16 — `IN`/`NOT IN` sobre expresiones DATE y TIMESTAMP

Se capturaron diez respuestas completas y seis errores de QuestDB 10.1.0 para columnas DATE/TIMESTAMP y una expresión `dateadd`. DATE convierte sus milisegundos a microsegundos al compararse; los miembros LONG usan microsegundos. Los textos admiten fecha corta y timestamp UTC; TIMESTAMP numérico y textual conserva la unidad de microsegundos. Los casos cubren listas múltiples, `NOT IN`, NULL y errores de parseo, CHAR, BOOLEAN y DOUBLE.

El port añade resolución temporal para miembros DATE/TIMESTAMP, normaliza DATE a microsegundos y valida las listas antes de recorrer filas. El parser conserva las posiciones de cada miembro en listas de columnas simples para ubicar errores de fecha y tipo como QuestDB. `where_date_timestamp_in_lists_match_questdb` reproduce los valores y errores, y el runner compara respuestas completas y mensaje/posición en vivo.

Verificación: `tools/check.sh` pasó con 363 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales, 10 respuestas DATE/TIMESTAMP por columnas/dataset/count y 6 errores por mensaje/posición, además de los conjuntos existentes. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IN`/`NOT IN` sobre expresiones GEOHASH

QuestDB 10.1.0 rechaza `IN`/`NOT IN` sobre `make_geohash(...)`. Se capturaron trece errores completos para precisiones de 5, 8 y 10 bits: miembros CHAR, STRING, INT, DOUBLE, BOOLEAN y NULL; listas de varios miembros, `NOT IN` y listas vacías. Los mensajes incluyen el tipo GEOHASH con precisión, el tipo del miembro en listas unitarias y la posición exacta del operador.

El port reconoce la expresión GEOHASH antes de la resolución como texto y devuelve el error estático correspondiente sin evaluar filas. `where_geohash_in_lists_match_questdb_errors` reproduce mensajes y posiciones; el runner compara los trece errores con QuestDB 10.1.0 en vivo.

Verificación: `tools/check.sh` pasó con 364 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales y confirmó los trece errores GEOHASH por mensaje/posición, además de los manifiestos completos existentes. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IN`/`NOT IN` sobre expresiones UUID

Se capturaron ocho respuestas completas y siete errores de QuestDB 10.1.0 para `to_uuid(...)` en `WHERE`. Los casos incluyen UUID canónico, hexadecimal en mayúsculas, varios miembros y duplicados, `NOT IN`, NULL solo y mixto, UUID inválido, CHAR, INT, BOOLEAN, DOUBLE y listas vacías.

El port valida el UUID antes de recorrer filas, normaliza la grafía hexadecimal a minúsculas para comparar el valor canónico y reproduce los errores upstream con su posición. `where_uuid_in_lists_match_questdb` verifica resultados, nulos y errores; el runner compara las ocho respuestas por columnas/dataset/count y los siete errores por mensaje/posición.

Verificación: `tools/check.sh` pasó con 365 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales y confirmó en vivo las ocho respuestas UUID y sus siete errores completos, junto con los manifests de las unidades anteriores. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IN`/`NOT IN` sobre expresiones IPv4

Se capturaron seis respuestas completas y siete errores de QuestDB 10.1.0 para `netmask(...)` en `WHERE`. Los casos cubren IPv4 válida y sin coincidencia, NULL solo y combinado, `NOT IN`, formato inválido y miembros CHAR, INT, DOUBLE y BOOLEAN, además de listas vacías.

El port reconoce que `netmask` devuelve IPv4, canoniza los miembros con `Ipv4Addr` y conserva el tipo IPv4 en errores de conversión. `where_ipv4_in_lists_match_questdb` verifica resultados y errores; el runner coteja seis respuestas completas y siete errores contra el oráculo vivo.

Verificación: `tools/check.sh` pasó con 366 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales y confirmó seis respuestas IPv4 por columnas/dataset/count y siete errores por mensaje/posición, además de los manifiestos previos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IN`/`NOT IN` sobre conversiones `::type` y `CAST`

Se capturaron diez respuestas completas y seis errores de QuestDB 10.1.0 para casts postfix y `CAST(... AS ...)`. Los casos cubren STRING, LONG, DOUBLE, BOOLEAN e INT, conversión FLOAT→LONG, texto inválido convertido a INT/NULL, miembros NULL, tipos de miembro incompatibles y listas vacías.

Se corrigió el reconocimiento del operando postfix `::type`: el parser ahora enruta estas expresiones por `InListExpression`, igual que `CAST(...)`. `where_cast_in_lists_match_questdb` verifica resultados y posiciones; el runner compara las diez respuestas completas y los seis errores en vivo.

Verificación: `tools/check.sh` pasó con 367 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales y confirmó diez respuestas CAST por columnas/dataset/count y seis errores por mensaje/posición, junto con los conjuntos anteriores. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IN`/`NOT IN` sobre columnas SYMBOL y CHAR

Se capturaron trece respuestas completas y once errores de QuestDB 10.1.0 para columnas SYMBOL y CHAR. Los casos cubren listas múltiples, `NOT IN`, Unicode, cadena/CHAR vacío, NULL como valor y miembro, errores de tipo con posiciones y listas vacías. SYMBOL acepta literales de un carácter y convierte el CHAR vacío; CHAR compara por carácter Unicode y su valor vacío coincide con NULL.

`where_symbol_char_in_lists_match_questdb` verifica filas y errores con posición. `tools/run_differential.sh` compara las trece respuestas por columnas/dataset/count y once errores por mensaje/posición en vivo.

Verificación: `tools/check.sh` pasó con 368 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales, 13 respuestas SYMBOL/CHAR completas y 11 errores, además de los manifiestos previos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IN`/`NOT IN` sobre columnas STRING y VARCHAR cualificadas

Se capturaron doce respuestas completas y siete errores de QuestDB 10.1.0 para columnas STRING/VARCHAR simples, con alias y cualificadas por nombre de tabla. Los casos cubren miembros CHAR, Unicode, cadenas vacías, NULL como valor y miembro, tipos incompatibles y listas vacías. Se corrigió la resolución del nombre cualificado por la tabla y la validación anticipada de miembros para conservar las posiciones de error.

`where_string_varchar_in_lists_match_questdb` verifica resultados y errores con posición. El runner compara doce respuestas por columnas/dataset/count y siete errores por mensaje/posición en vivo.

Verificación: `tools/check.sh` pasó con 369 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales, doce respuestas STRING/VARCHAR completas y siete errores, junto con los manifiestos previos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IN`/`NOT IN` sobre columnas numéricas cualificadas

Se capturaron ocho respuestas completas y ocho errores de QuestDB 10.1.0 para LONG, INT, DOUBLE y FLOAT referidos por `sensors.columna`. Los resultados incluyen NULL, `NOT IN` y ceros con signo. Los errores cubren BOOLEAN, CHAR, DOUBLE incompatible, listas vacías y casos bajo `LIMIT 0`. Se amplió la validación estática de listas simples para comprobar miembros numéricos antes de recorrer filas y se resolvió el prefijo del nombre de tabla.

`where_table_qualified_numeric_in_lists_match_questdb` comprueba resultados y posiciones de error. El runner compara ocho respuestas por columnas/dataset/count y ocho errores por mensaje/posición contra QuestDB 10.1.0.

Verificación: `tools/check.sh` pasó con 370 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales, ocho respuestas numéricas cualificadas completas y ocho errores, además de los manifiestos previos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IN`/`NOT IN` sobre columnas temporales cualificadas

Se capturaron ocho respuestas completas y ocho errores de QuestDB 10.1.0 para columnas DATE y TIMESTAMP referidas por `sensors.columna`. DATE convierte el valor almacenado en milisegundos a microsegundos para comparar con miembros LONG; se cubren además fechas ISO, timestamps de texto y numéricos, NULL y `NOT IN`. Los errores de fecha/tipo y las listas vacías se verifican con `LIMIT 0`.

`where_table_qualified_temporal_in_lists_match_questdb` verifica resultados y posiciones. El runner compara ocho respuestas por columnas/dataset/count y ocho errores por mensaje/posición contra QuestDB 10.1.0.

Verificación: `tools/check.sh` pasó con 371 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales, ocho respuestas temporales cualificadas completas y ocho errores, junto con los manifiestos previos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IN`/`NOT IN` sobre columnas SYMBOL y CHAR cualificadas

Se capturaron nueve respuestas completas y seis errores de QuestDB 10.1.0 para `sensors.location` (SYMBOL) y `sensors.ch` (CHAR). Los resultados incluyen miembros de texto y CHAR, Unicode, cadena vacía, NULL y `NOT IN`; también se cubren errores de tipo y listas vacías con `LIMIT 0`. La resolución de columna cualificada y la validación anticipada conservan la semántica observada.

`where_table_qualified_symbol_char_in_lists_match_questdb` verifica filas, mensajes y posiciones. El runner compara nueve respuestas por columnas/dataset/count y seis errores por mensaje/posición en vivo.

Verificación: `tools/check.sh` pasó con 372 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales, nueve respuestas SYMBOL/CHAR cualificadas completas y seis errores, junto con los manifiestos previos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — rechazo de `IN`/`NOT IN` sobre columnas BOOLEAN cualificadas

Se capturaron catorce errores de QuestDB 10.1.0 para `sensors.ok IN/NOT IN`: miembros BOOLEAN, NULL, INT y CHAR; listas unitarias y múltiples; y listas vacías. Se verificaron también con `LIMIT 0`, que debe conservar el rechazo estático y la posición del operador. La comparación reveló que un literal de texto de un carácter se informa como CHAR; se ajustó `boolean_in_type_error` para reproducirlo.

`where_table_qualified_boolean_in_lists_match_questdb_errors` comprueba los catorce mensajes y posiciones. El runner los coteja en vivo contra el oráculo.

Verificación: `tools/check.sh` pasó con 373 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales y los catorce errores BOOLEAN cualificados, además de los manifiestos previos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IN`/`NOT IN` con alias de tabla en columnas numéricas y BOOLEAN

Se capturaron cinco respuestas completas y dieciséis errores de QuestDB 10.1.0 con `s.columna` para LONG, INT, DOUBLE, FLOAT y BOOLEAN. Se cubren listas numéricas, NULL, `NOT IN`, errores de tipo en listas numéricas y el rechazo de BOOLEAN para listas unitarias/múltiples, con NULL y con listas vacías. Los casos de validación estática también se ejecutan con `LIMIT 0`.

`where_alias_numeric_boolean_in_lists_match_questdb` verifica resultados y mensajes/posiciones. El runner compara cinco respuestas por columnas/dataset/count y dieciséis errores por mensaje/posición en vivo.

Verificación: `tools/check.sh` pasó con 374 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales, cinco resultados numéricos por alias y dieciséis errores numéricos/BOOLEAN, además de los manifiestos previos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IN`/`NOT IN` sobre DATE y TIMESTAMP con alias de tabla

Se capturaron ocho respuestas completas y ocho errores de QuestDB 10.1.0 para `s.day` y `s.ts`. Se verifican fechas ISO y miembros LONG en microsegundos, conversiones de DATE desde milisegundos, NULL, `NOT IN`, errores de conversión y tipos incompatibles, y listas vacías con `LIMIT 0`.

`where_alias_temporal_in_lists_match_questdb` compara resultados, mensajes y posiciones. El runner coteja ocho respuestas por columnas/dataset/count y ocho errores por mensaje/posición.

Verificación: `tools/check.sh` pasó con 375 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales, ocho respuestas temporales por alias y ocho errores, además de los manifiestos previos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — `IN`/`NOT IN` textual con alias de tabla

Se capturaron dieciséis respuestas completas y seis errores de QuestDB 10.1.0 con alias sobre columnas STRING, VARCHAR, SYMBOL y CHAR. Los casos cubren miembros CHAR y STRING, Unicode, vacío, NULL como operando y miembro, `NOT IN`, tipos incompatibles y listas vacías bajo `LIMIT 0`.

`where_alias_text_in_lists_match_questdb` verifica filas y errores con posición. El runner compara dieciséis respuestas por columnas/dataset/count y seis errores por mensaje/posición en vivo.

Verificación: `tools/check.sh` pasó con 376 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales, dieciséis resultados textuales por alias y seis errores, además de los manifiestos previos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — composición lógica de `IN`/`NOT IN` con alias

Se capturaron ocho respuestas completas y tres errores de QuestDB 10.1.0 para listas `IN`/`NOT IN` combinadas con `AND`, `OR`, `NOT` y paréntesis sobre columnas con alias. Los casos verifican que AND tiene precedencia sobre OR, los grupos parentizados, NULL como miembro y la validación de tipos incompatible aunque la rama no coincida o se use `LIMIT 0`.

`where_alias_in_lists_compose_with_boolean_logic` reproduce filas, errores y posiciones. El runner coteja ocho respuestas por columnas/dataset/count y tres errores por mensaje/posición.

Verificación: `tools/check.sh` pasó con 377 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales, ocho composiciones lógicas completas y tres errores, además de los manifiestos previos. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-16 — subconsultas cursor en `IN`/`NOT IN` para SYMBOL

QuestDB 10.1.0 admite un cursor como fuente de miembros para columnas `SYMBOL`, en filtros `WHERE` y proyecciones `SELECT`. Se portó la primera columna de subconsultas con referencias directas, proyecciones escalares de tipo STRING/SYMBOL/VARCHAR y agregados simples o agrupados. Se comprobaron duplicados, alias en ambas consultas, valores NULL, cursor vacío en `WHERE` y `SELECT`, JOIN, subconsultas anidadas, composición AND/OR, `NOT`, `ORDER BY`, `LIMIT` y proyecciones booleanas; se reproducen además errores y posiciones para salida de cursor incompatible y columnas externas BOOLEAN, numéricas, temporales, textuales y expresiones no admitidas.

`where_symbol_in_subqueries_match_cursor_results`, `where_cursor_expansion_restores_later_error_position`, `symbol_in_subqueries_work_in_select_projections`, `symbol_cursor_projections_empty_and_invalid_types_match_questdb`, `symbol_cursor_projection_composite_errors_match_questdb`, `symbol_cursor_cast_projections_match_questdb`, `symbol_cursor_text_function_cast_projections_match_questdb`, `qualified_symbol_cursor_projections_match_questdb` y `symbol_cursor_projection_headers_match_questdb_without_aliases` verifican cien respuestas completas y cuarenta y cuatro errores. Los cursores vacíos producen `false` para `IN` y `true` para `NOT IN`, también con valor externo NULL; las referencias externas cualificadas conservan las filas; los errores estáticos proyectados conservan mensaje y posición, incluidos con `LIMIT 0`. Se admiten operandos exteriores de columna o función de texto casteados a SYMBOL en proyecciones y filtros `WHERE`, con evaluaciones de `lower`, `upper`, `trim`, `concat`, `replace`, `substring`, `coalesce` y `left`, además de cursor vacío y NULL como miembro. Los filtros conservan alias cualificados; también coinciden AND/OR, paréntesis, NOT y precedencia en composiciones con estos predicados. Varias funciones casteadas pueden expandir cursores en una misma expresión `WHERE`: se verifican conjunción, disyunción, tres cursores parentizados, `NOT IN`, miembro NULL y cursor vacío. El error de un cursor posterior conserva el offset 121 tras expandir el primero. Veintiún encabezados sin alias coinciden en el manifiesto específico para proyecciones directas, escalares, vacías, agregadas, agrupadas, con JOIN, anidadas, ordenadas con límite y combinaciones booleanas `AND`, `OR`, `NOT`, también cuando una o ambas ramas usan cursores vacíos. Capturas `/exec` en `where_symbol_in_subqueries_oracle.jsonl`, `where_symbol_in_subqueries_errors_oracle.jsonl`, `where_in_subquery_rejected_outer_types_oracle.jsonl`, `where_in_subquery_remaining_outer_types_oracle.jsonl`, `where_in_subquery_limit0_oracle.jsonl`, `where_in_subquery_projection_oracle.jsonl` y `where_in_subquery_projection_headers_oracle.jsonl`; el runner compara respuestas completas y errores contra la referencia viva.

La expansión reconstruye `select-choose` para las formas directas, escalares, vacías, agregadas, agrupadas, con JOIN, anidadas, con límite y booleanas compuestas cubiertas por el fixture, reproduciendo los nombres publicados por QuestDB. Proyecciones sin alias con varios cursores conservan encabezado, orden y valores para `AND`, `OR`, `NOT` y mezcla de `NOT IN` con `OR`.

Verificación: `tools/check.sh` pasó con 387 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` comparó las seis respuestas y el error nuevos contra QuestDB 10.1.0; el manifiesto base de cursores cotejó 45 respuestas completas y 8 errores, además de los manifiestos de proyecciones, cabeceras, tipos externos y `LIMIT 0`. El runner también cotejó 4447 cuentas generales. Pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-17 — validación de operandos escalares ante cursores `IN`

Se amplió `expand_symbol_cursor` para resolver el tipo de expresiones escalares no textuales en el lado izquierdo de `IN` cuando la lista es un cursor. La validación reproduce los rechazos de QuestDB para `abs(id)`, `id+1`, `day_of_week(ts)`, BOOLEAN, UUID y `netmask(...)`, manteniendo el tratamiento especial de `make_geohash(...)` y los casts `::SYMBOL`. Al combinar cursores inválidos, el port ahora informa el último error como QuestDB, conserva el mensaje asociado a su tipo (LONG, DOUBLE, BOOLEAN o tipo de miembro incompatible) y restaura el offset incluso con tres cursores y condiciones `AND`/`OR`.

Pruebas: `where_cursor_expansion_restores_later_error_position` y `where_symbol_in_subqueries_match_cursor_results` cubren los errores y regresiones de GEOHASH y funciones de texto. `where_in_cursor_scalar_errors_oracle.jsonl` contiene 23 casos, incluidos alias, `NOT`, grupos parentizados y mezclas AND/OR de dos y tres cursores; el runner los coteja en vivo por mensaje y posición. `tools/check.sh` pasó con 387 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 4447 cuentas generales, 23 errores escalares/cursores y los manifiestos completos existentes. También pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-17 — prioridad de errores de cursores en proyecciones `SELECT`

La expansión identifica el operando de cada cursor en listas de proyección, incluidas expresiones booleanas parentizadas; resuelve operandos escalares no textuales y comprueba incompatibilidades posteriores antes de devolver el error. Se preservó la extracción del encabezado `NOT (...)` y continúan pasando los manifiestos existentes de cabeceras sin alias. La captura `where_in_cursor_projection_errors_oracle.jsonl` contiene cinco casos: un escalar LONG, dos cursores numéricos, mezcla LONG/BOOLEAN, grupo parentizado y cursor SYMBOL con salida LONG.

`scalar_cursor_projection_errors_match_questdb` pasó. `tools/check.sh` pasó con 387 pruebas SQL, 4 de storage y 3 de types; el runner diferencial cotejó 4447 cuentas generales, los 23 errores de `WHERE` y catorce errores de proyección por mensaje y posición. También pasaron formato, sintaxis del runner y `git diff --check`.

## 2026-11-17 — comparaciones `WHERE` con casts temporales

Se completaron comparaciones entre DATE y TIMESTAMP usando `::date`, `::timestamp`, `CAST(... AS DATE/TIMESTAMP)` y columnas cualificadas por alias. Se verificaron igualdad y comparación relacional, composición `OR`, `LIMIT 0` y errores de conversión estáticos incluso sin filas. Se ajustó el parser para aceptar referencias cualificadas en casts y validar literales temporales con el mensaje y offset de QuestDB.

La prueba `where_temporal_cast_comparisons_match_questdb` cubre siete resultados y cuatro errores. Las respuestas originales están en `where_temporal_cast_comparison_oracle.jsonl`; el runner coteja en vivo columnas, valores, cuenta y errores para once casos contra el commit QuestDB 10.1.0 `e11c837f8a169b533540bd6fa57ef3d520b68ad9`.

Verificación: `tools/check.sh` pasó con 389 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó once casos temporales completos, 4447 cuentas generales y los demás manifiestos vivos. También pasaron formato, sintaxis del runner y `git diff --check`.

## 2026-11-17 — conversiones STRING en comparaciones numéricas de `WHERE`

La comparación directa de LONG con un literal STRING inválido devolvía `false` para `=` y `true` para `<>`, mientras QuestDB devuelve `inconvertible value` con posición 0. Se corrigió la ruta de comparación de literales para propagar ese error; los literales CHAR inválidos mantienen el comportamiento observado para igualdad/desigualdad. La misma corrección aplica a columnas cualificadas por alias y casts numéricos en expresiones.

`where_numeric_string_literal_comparisons_match_questdb` verifica dos respuestas válidas y cuatro errores. La captura completa `where_numeric_string_comparison_oracle.jsonl` queda conectada al runner para cotejar columnas, dataset, cuenta, error y posición en vivo con QuestDB 10.1.0.

Verificación: `tools/check.sh` pasó con 390 pruebas SQL, 4 de storage y 3 de types. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó las seis respuestas/errores numéricos nuevos, los once casos de casts temporales y 4447 cuentas generales. También pasaron formato y `git diff --check`.

## 2026-11-17 — `abs` convierte columnas STRING/VARCHAR y literales de texto

QuestDB devuelve tipo DOUBLE para `abs(STRING/VARCHAR)` y convierte cada valor al evaluar; el port rechazaba la firma antes de consultar filas. Se añadió la conversión por fila y se conserva `inconvertible value` con posición 0 para valores no numéricos. También se verificaron literales STRING/CHAR: `abs('2.5')` produce DOUBLE, `abs('2')` SHORT y `abs('a')` conserva el error `CHAR -> SHORT`. `LIMIT 0` mantiene el tipo inferido sin forzar la conversión de columna.

`where_abs_string_conversion_matches_questdb` cubre resultados, errores de proyección y filtro cualificado bajo `LIMIT 0`; `abs_matches_captured_exec` protege la cobertura previa. Siete respuestas completas `/exec` están en `where_abs_text_oracle.jsonl` y se comparan en vivo por columnas, valores, cuenta y errores.

Verificación: `tools/check.sh` pasó con 391 pruebas SQL, 4 de storage y 3 de types. El runner diferencial cotejó siete casos nuevos, las seis conversiones numéricas STRING y errores, siete casos de casts temporales y 4447 cuentas generales.

## 2026-11-17 — `sqrt` convierte texto y resuelve columnas cualificadas

Se corrigió la extracción de alias en funciones numéricas de filtros y se amplió `sqrt` para convertir literales STRING/CHAR y columnas STRING/VARCHAR/CHAR a DOUBLE por fila. Las conversiones inválidas coinciden con QuestDB: STRING/VARCHAR muestran su tipo y CHAR mantiene el mensaje sin comillas; los errores conservan posición 0. `LIMIT 0` infiere DOUBLE sin evaluar los valores.

`where_sqrt_string_conversion_and_qualified_alias_match_questdb` y `sqrt_matches_captured_exec` cubren siete casos, incluidos NULL de columna con alias; `where_sqrt_text_oracle.jsonl` conserva tres respuestas y cuatro errores completos, cotejados en vivo por columnas, dataset, cuenta, mensaje y posición.

Verificación: `tools/check.sh` pasó con 392 pruebas SQL, 4 de storage y 3 de types. El runner diferencial cotejó los siete casos nuevos y 4447 cuentas generales, además de las capturas completas existentes. Pasaron también formato, sintaxis del runner y `git diff --check`.

## 2026-11-17 — `round` y `sign` convierten texto en proyecciones y `WHERE`

`round` y `sign` ahora infieren DOUBLE para columnas STRING/VARCHAR y convierten sus valores al evaluar; CHAR conserva SHORT. Se cubren literales numéricos y CHAR, alias cualificados, NULL, NaN y `LIMIT 0`. Los valores inválidos producen el error de conversión y la posición 0 de QuestDB. El mismo comportamiento de conversión por fila de STRING se confirmó para `round_down`, `round_up` y `round_half_even`.

`where_round_sign_string_conversions_match_questdb` cubre ocho respuestas y diez errores; las 18 respuestas completas están en `where_round_sign_text_oracle.jsonl` y el runner las coteja por columnas, dataset, cuenta, error y posición.

Verificación: `tools/check.sh` pasó con 393 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales y 8 resultados más 10 errores nuevos coinciden con QuestDB 10.1.0.

## 2026-11-17 — `floor` y `ceil` convierten texto en proyecciones y `WHERE`

`floor` y `ceil` ahora convierten columnas STRING/VARCHAR a DOUBLE y CHAR a FLOAT durante la evaluación; los literales CHAR conservan FLOAT y los STRING usan DOUBLE. Se probaron alias cualificados, NULL, NaN, errores de conversión y filtros con `LIMIT 0`. SYMBOL sigue rechazado como en QuestDB.

`where_floor_ceil_string_conversions_match_questdb` cubre valores y errores, incluidas columnas CHAR y referencias cualificadas. `where_floor_ceil_text_oracle.jsonl` conserva 26 respuestas completas y el runner coteja columnas, dataset, cuenta, mensaje y posición.

Verificación: `tools/check.sh` pasó con 394 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales y 14 resultados más 12 errores nuevos coinciden con QuestDB 10.1.0.

## 2026-11-17 — `sin`, `cos` y `tan` con conversión textual en `WHERE`

Se verificó la conversión de STRING/VARCHAR/CHAR a DOUBLE para las funciones trigonométricas y la evaluación de referencias cualificadas en filtros. NULL se conserva; NaN se representa como NULL en la respuesta. Los textos inválidos mantienen el tipo de origen y la posición 0.

`where_sin_cos_tan_text_conversions_match_questdb` cubre literales, columnas CHAR/STRING/VARCHAR, alias cualificados, NULL y errores en `WHERE`. El manifiesto `where_sin_cos_tan_text_oracle.jsonl` conserva 33 respuestas y el runner coteja las 15 respuestas y 18 errores completos.

Verificación: `tools/check.sh` pasó con 395 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales, 15 resultados y 18 errores nuevos coinciden con QuestDB 10.1.0.

## 2026-11-17 — `asin`, `acos` y `atan` con conversión textual y dominios

Se cotejaron las conversiones STRING/VARCHAR/CHAR a DOUBLE para las funciones inversas. `asin` y `acos` producen NULL fuera de `[-1, 1]`; `atan` admite esos valores. NaN produce NULL en los tres casos. Los alias cualificados, NULL y errores de texto en filtros coinciden con QuestDB.

`where_inverse_trig_text_conversions_match_questdb` comprueba resultados dentro y fuera del dominio, NaN y errores bajo `LIMIT 0`. `where_inverse_trig_text_oracle.jsonl` conserva 27 respuestas completas, cotejadas por el runner.

Verificación: `tools/check.sh` pasó con 396 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales, 15 resultados y 12 errores nuevos coinciden con QuestDB 10.1.0.

## Próxima tarea

## 2026-11-17 — `degrees`, `radians` y `cot` con conversión textual

Se verificó conversión STRING/VARCHAR/CHAR a DOUBLE, alias cualificados, NULL y valores no finitos. Las tres funciones producen NULL para NaN; la respuesta de `Infinity` también se normaliza a NULL. Los textos inválidos conservan el tipo de origen y posición 0, incluso en filtros cualificados con `LIMIT 0`.

`where_degrees_radians_cot_text_conversions_match_questdb` cubre valores, NULL y errores de filtro. `where_angle_trig_text_oracle.jsonl` contiene 36 respuestas completas: 18 resultados y 18 errores cotejados por el runner.

Verificación: `tools/check.sh` pasó con 397 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales, 18 resultados y 18 errores nuevos coinciden con QuestDB 10.1.0.

## Próxima tarea

## 2026-11-17 — `atan2` con coerciones textuales y orden de errores

Se verificaron ambos operandos STRING/VARCHAR/CHAR, conversiones parciales y prioridad cuando fallan los dos operandos. Los errores de conversión de literales y columnas ahora conservan la posición 0 de QuestDB también al proyectar; NULL de columna evita conversiones innecesarias en esa fila, mientras NULL literal no oculta un literal inválido del otro argumento. Se cotejaron alias y filtros con `LIMIT 0`.

`where_atan2_text_coercions_and_error_order_match_questdb` cubre resultados, NULL, errores de ambos operandos y posiciones. `where_atan2_text_oracle.jsonl` conserva 20 respuestas completas (7 resultados y 13 errores) cotejadas por el runner.

Verificación: `tools/check.sh` pasó con 398 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales y 7 resultados más 13 errores nuevos coinciden con QuestDB 10.1.0.

## Próxima tarea

## 2026-11-17 — `power` convierte operandos textuales por fila

`power` ahora acepta literales y columnas STRING/VARCHAR/CHAR en ambos operandos. Los literales inválidos se rechazan incluso con `LIMIT 0`; las columnas se convierten al evaluar y mantienen los errores de QuestDB con posición 0. Se cubren NULL, NaN, Infinity, el exponente cero y columnas cualificadas. La validación respeta el orden base/exponente aunque la potencia evalúe el exponente primero para la regla `NULL ^ 0 = 1`.

`where_power_text_coercions_match_questdb` comprueba resultados, conversiones de ambos operandos y errores. `where_power_text_oracle.jsonl` conserva 20 respuestas completas (7 resultados y 13 errores) cotejadas por el runner.

Verificación: `tools/check.sh` pasó con 399 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales y 7 resultados más 13 errores nuevos coinciden con QuestDB 10.1.0.

## Próxima tarea

## 2026-11-17 — `mid`, `spread`, `spread_bps` y `wmid` convierten texto

Las cuatro operaciones aceptan literales y columnas STRING/VARCHAR/CHAR como operandos numéricos. La conversión ocurre por fila para columnas; los literales inválidos fallan al resolver. Se probaron los errores del segundo y posteriores argumentos, NULL, encabezados bajo `LIMIT 0`, columnas cualificadas y filtros con alias. Se corrigió la resolución de alias cualificados en estas funciones dentro de `WHERE`. El helper compartido también convierte columnas CHAR en `sqrt`; la prueba verifica el error `CHAR -> DOUBLE` de QuestDB.

`market_numeric_functions_convert_text_arguments_like_questdb` cubre las cuatro funciones. `where_market_numeric_text_oracle.jsonl` contiene 42 respuestas completas (16 resultados y 26 errores) cotejadas en vivo.

Verificación: `tools/check.sh` pasó con 400 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales y 16 resultados más 26 errores nuevos coinciden con QuestDB 10.1.0.

## 2026-11-17 — `ln`, `log` y `exp` convierten texto

Las tres funciones aceptan literales y columnas STRING/VARCHAR/CHAR con conversión a DOUBLE. Se cotejaron errores y posición 0, filtros con alias, NULL bajo `LIMIT 0`, valores no finitos y límites de dominio: los resultados no finitos de dominio se normalizan a NULL como en QuestDB.

`logarithmic_functions_convert_text_like_questdb` cubre resultados, errores y filtros cualificados. `where_log_exp_text_oracle.jsonl` contiene 36 respuestas completas (18 resultados y 18 errores), cotejadas en vivo por columnas, valores, cuenta, mensaje y posición.

Verificación: `tools/check.sh` pasó con 401 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales, 18 resultados y 18 errores nuevos coinciden con QuestDB 10.1.0.

## 2026-11-17 — agregados estadísticos omiten texto numérico no finito

El helper compartido por `stddev`, `variance`, `var_pop`, `var_samp`, `stddev_pop`, `stddev_samp`, `ksum` y `nsum` diferenciaba texto inválido de `NaN`/`Infinity` convirtiendo ambos en error. QuestDB omite los no finitos del acumulador (si solo hay valores no finitos, el resultado es NULL) y mantiene `inconvertible value` para texto no numérico. Se corrigió esa distinción; las entradas numéricas finitas siguen convirtiéndose a DOUBLE.

`statistical_aggregates_ignore_text_non_finite_values` comprueba los tres tokens no finitos, un valor finito y el error de conversión para los ocho agregados. El oráculo 10.1.0 se consultó directamente: `stddev`/varianzas devolvieron NULL para NaN e Infinity; `ksum` y `nsum` hicieron lo mismo. Las pruebas existentes `stddev_matches_captured_exec`, `variance_matches_captured_exec`, `ksum_matches_captured_exec` y `nsum_matches_captured_exec` siguen verificando resultados sobre columnas numéricas y errores de texto.

Verificación: `tools/check.sh` pasó con 402 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales y todos los manifests completos existentes coincidieron. La diferencia de valores no finitos se cubre con la regresión unitaria porque el parser actual aún no admite argumentos literales en agregados; la respuesta de referencia fue verificada directamente, no por una ejecución diferencial de esa consulta. Pasaron formato y `git diff --check`.

## 2026-11-17 — covarianza y correlación omiten texto no finito

`covar_pop`, `covar_samp` y `corr` convierten STRING/VARCHAR/CHAR a DOUBLE. `covar_value` confundía NaN e Infinity con texto inválido; ahora el parseo distingue ambos casos y omite los no finitos, de modo que una pareja con un miembro no finito no contribuye al agregado. NULL sigue omitiendo la pareja y textos inválidos conservan su error. La misma función sirve a `regr_slope`, `regr_intercept`, `regr_r2` y `twap`, que heredan el arreglo y quedan pendientes de cotejo propio.

`covariance_inputs_omit_non_finite_text_and_keep_conversion_errors` verifica tokens no finitos, valores finitos y errores para STRING/VARCHAR/CHAR. Las pruebas existentes `covar_pop_matches_captured_exec`, `covar_samp_matches_captured_exec` y `corr_matches_captured_exec` conservan resultados numéricos, NULL y errores de columnas de texto. El oráculo 10.1.0 confirmó NULL para parejas no finitas, omisión de parejas NULL y prioridad del primer argumento cuando ambos textos fallan; en columnas `note` y `tag`, el error y posición 0 coinciden.

Verificación: `tools/check.sh` pasó con 403 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales y todos los manifests completos coinciden. Las entradas de texto finitas/no finitas se validan a nivel helper porque el parser actual no permite literales en agregados; el sondeo SQL al oráculo sí fue directo. Pasaron formato y `git diff --check`.

## 2026-11-17 — regresiones estadísticas y TWAP usan la conversión textual de parejas

Se cotejó que `regr_slope`, `regr_intercept`, `regr_r2` y `twap` comparten `covar_value` con covarianza/correlación. QuestDB 10.1.0 omite parejas con NULL o NaN/Infinity; los textos inválidos mantienen el error de conversión en posición 0, y cuando ambos argumentos son inválidos se reporta el primero. No hizo falta una segunda regla de conversión: el arreglo previo en `covar_value` cubre estas rutas.

Las pruebas `regr_slope_matches_captured_exec`, `regr_intercept_matches_captured_exec`, `regr_r2_matches_captured_exec` y `twap_matches_captured_exec` cubren resultados numéricos, NULL y errores de texto de columnas. `covariance_inputs_omit_non_finite_text_and_keep_conversion_errors` comprueba la conversión compartida de STRING/VARCHAR/CHAR, tokens no finitos, finitos y texto inválido. Los sondeos directos del oráculo verificaron respuestas completas para argumentos literales no finitos, parejas NULL, errores con columnas y orden de argumentos.

Verificación: `tools/check.sh` pasó con 403 pruebas SQL, 4 de storage y 3 de types; `tools/run_differential.sh` terminó con código 0 (4447 cuentas generales y manifests completos existentes coincidentes). El parser local aún no acepta argumentos literales de agregados, así que los casos no finitos de literal se contrastaron directamente con el oráculo y a través del helper, no con SQL ejecutable en el port. Pasaron formato y `git diff --check`.

## 2026-11-17 — agregados ponderados convierten columnas textuales y respetan `LIMIT 0`

Se añadió un fixture de tabla sintético en memoria y se ejecutó por `parse_query` + `execute_on`, lo que permite probar varias filas STRING/VARCHAR sin modificar las bases binarias existentes. Las cinco funciones convierten las columnas por fila; alias cualificados ahora se quitan de los campos de agregados simples. NULL, NaN, Infinity y peso cero se omiten según corresponda; se verificaron resultados de `vwap`/`weighted_avg` (2.0), `weighted_stddev`/`_rel` (√0.5) y `_freq` (√(1/3)). Los pesos negativos en frecuencia producen NULL y el decimal `1.5` se acepta como peso.

Se corrigió `LIMIT 0` para que agregados simples y agrupados resuelvan encabezados y tipos, pero no evalúen filas. Una columna con texto inválido devuelve cursor vacío con `LIMIT 0`; sin límite mantiene `inconvertible value` y posición 0. La prueba `weighted_aggregates_convert_text_columns_per_row_with_alias_and_limit_zero` valida estos recorridos con columnas STRING/VARCHAR y alias. `weighted_numeric_aggregates_convert_text_arguments_in_order` cubre 15 errores SQL; `weighted_numeric_text_oracle.jsonl` contiene 22 respuestas completas (7 resultados, 15 errores) que el runner contrasta en vivo. Los valores por fila se comprueban en el fixture sintético; la referencia directa confirmó los bordes y fórmulas de los pesos.

Verificación: `tools/check.sh` pasó con 405 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales, 7 respuestas y 15 errores del manifest nuevo, más todos los manifests previos. Pasaron formato, sintaxis del runner y `git diff --check`.

## 2026-11-18 — agregados numéricos aceptan argumentos literales

El parser y el evaluador aceptan literales numéricos, de texto, booleanos y NULL en agregados numéricos. Esto cubre `avg` y los agregados estadísticos/de momentos, además de los dos argumentos de `vwap`, agregados ponderados, covarianza, correlación y regresión. Los literales de texto siguen las conversiones QuestDB (incluidos STRING/VARCHAR frente a CHAR), los no finitos se omiten según corresponda y los inválidos conservan mensaje y posición. Los pesos numéricos literales se evalúan igual que los de columna. Las etiquetas conservan la forma de llamada y `LIMIT 0` resuelve el cursor sin evaluar valores inválidos.

`numeric_aggregate_literals_match_captured_exec` cubre resultados, conversiones, errores, argumentos mixtos y `LIMIT 0`. `aggregate_numeric_literals_oracle.jsonl` contiene 26 respuestas completas (20 resultados y 6 errores), comparadas por columnas, datos, cuenta, error y posición. Las pruebas de agregados ponderados ahora también verifican los pesos literales aceptados por QuestDB.

Verificación: `tools/check.sh` y `tools/run_differential.sh` terminaron con código 0; el runner cotejó 4447 cuentas generales y los 26 casos nuevos, además de todos los manifests previos. Formato, sintaxis del runner y `git diff --check` pasaron.

## 2026-11-18 — expresiones escalares dentro de agregados

Los argumentos de `count`, `min`, `max`, `sum`, `avg`, `first`, `last`, `count_distinct`, agregados estadísticos/de momentos, aproximaciones de mediana/percentil y percentiles discretos/continuos aceptan expresiones aritméticas y funciones escalares. Se admiten expresiones en ambos argumentos de `vwap`, ponderadas, covarianza, correlación y regresión; se conserva la normalización de etiquetas, incluidos literales negativos. En columnas, la evaluación y los errores ocurren por fila; `LIMIT 0` devuelve el encabezado sin evaluar conversiones. Las expresiones de agregados que aún no están implementadas se rechazan explícitamente.

`numeric_aggregates_accept_scalar_expression_arguments` cubre aritmética, función escalar, argumentos que empiezan por literal, parejas de expresiones, agregación agrupada, percentiles, NULL/error de conversión, columna ausente y `LIMIT 0`. `aggregate_numeric_expressions_oracle.jsonl` conserva 21 respuestas completas (19 resultados, 2 errores) cotejadas por columnas, datos, cuenta, mensaje y posición.

Verificación: `tools/check.sh` pasó con 407 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` pasó con 4447 cuentas generales y todos los manifests, incluidos los 21 casos de expresiones agregadas. Pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-18 — expresiones en agregados especializados y de texto

Además de los agregados numéricos/percentiles, se admiten expresiones en `first_not_null`, `last_not_null`, `bit_and`, `bit_or`, `bit_xor`, `mode`, `isOrdered`, `string_agg`, `string_distinct_agg`, `arg_max`, `arg_min` y `twap`. `arg_max`/`arg_min` aceptan una expresión en el valor o en la clave; `string_agg` admite funciones de texto y alias cualificados. `twap` admite una expresión escalar en el precio, pero exige la columna timestamp designada como segundo argumento. Se conserva la validación de tipos upstream y la posición del error en el nombre de la llamada. Los alias de tabla dentro de árboles de expresión se resuelven sin alterar el encabezado SQL.

`specialized_aggregates_accept_scalar_expression_arguments` cubre valores y errores de tipo; `aggregate_special_expressions_oracle.jsonl` contiene 20 respuestas completas (17 resultados, 3 errores), cotejadas por columnas, datos, cuenta, mensaje y posición.

Verificación: `tools/check.sh` pasó con 408 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` pasó con 4447 cuentas generales y los 20 casos especializados, además de todos los manifests existentes. Pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-18 — expresiones en `sparkline`/`haversine` y aridad especializada

`sparkline` acepta una expresión escalar como serie y expresiones constantes aritméticas o llamadas numéricas como `abs`, `round`, `round_down`, `round_up`, `round_half_even`, `sign`, `sqrt`, `floor`, `ceil`, `power`, `exp`, `ln`, `log`, trigonométricas, `degrees`, `radians`, `cot`, `mid`, `spread`, `spread_bps`, `wmid`, `pi`, `greatest` y `least` en sus parámetros. También se cotejaron división entera, módulo, operadores `&`/`^`, negativos, cast a DOUBLE, NULL, `NaN`, infinito y overflow de LONG. Los límites no finitos son automáticos en QuestDB y ahora también en el port. El ancho 1 produce un carácter; cero, negativo o NULL conserva mensaje y posición `errorPos`, mientras LONG fuera de INT se rechaza en compilación. El ancho `DOUBLE` sigue rechazado. `haversine_dist_deg` evalúa expresiones en latitud, longitud y tercer argumento, incluidos un timestamp calculado y una expresión LONG, fila a fila. Se cotejaron errores por argumentos sobrantes en agregados básicos, estadísticos, percentiles, especializados, ponderados y booleanos, con todos los tipos en la firma, incluyendo aridades largas de `approx_count_distinct`, `approx_percentile`, `sum` y `first_not_null`.

`haversine_accepts_scalar_expressions_for_each_argument`, `sparkline_matches_captured_exec`, `specialized_aggregates_accept_scalar_expression_arguments`, `arg_extrema_nulls_grouping_and_aliases_match_questdb`, `string_aggregates_separator_unicode_null_and_grouping_match_questdb`, `first_last_not_null_char_symbol_and_grouping_match_questdb` y `bit_aggregates_and_mode_ties_nulls_and_grouping_match_questdb` cubren estos recorridos. La matriz de `arg_min`/`arg_max` incluye STRING, SYMBOL y CHAR con claves LONG, DOUBLE y TIMESTAMP; valores NULL, filas filtradas, alias cualificados, `GROUP BY`, y errores de conversión STRING/VARCHAR distintos. `first_not_null`/`last_not_null` conservan CHAR/SYMBOL, consideran la cadena vacía no NULL y devuelven NULL si no hay valores. `string_agg` y `string_distinct_agg` aceptan separadores NULL y vacíos, que generan NUL; separadores suplementarios como `💧` son STRING (dos unidades UTF-16) y se rechazan. Se cubren resultados agrupados. Los agregados de bits omiten NULL y conservan el tipo integral; `mode` devuelve NULL si no hay valores y resuelve empates numéricos con el orden de buckets hash de QuestDB. También se añadieron aridades de cuatro argumentos para `string_distinct_agg` y percentiles, y cinco para `arg_max`. El manifest especializado suma 180 respuestas completas (109 resultados, 71 errores), con etiquetas, datos, tipos, cuenta, mensajes y tanto `position` como `errorPos` comparados con `/exec`. El runner ahora coteja ambos campos; antes solo cotejaba `position` y podía ignorar diferencias en `errorPos`.

Verificación: `tools/check.sh` pasó con 414 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales y 109 resultados más 71 errores del manifest especializado coinciden con QuestDB 10.1.0, junto con los manifests previos. Pasaron formato, sintaxis del runner y `git diff --check`.

## 2026-11-19 — alias, expresiones y aridades de agregados distintos

Se amplió la aceptación de expresiones escalares de `approx_count_distinct`, que antes solo aceptaba una columna. `count_distinct` y `approx_count_distinct` coinciden con QuestDB usando alias cualificados y `abs(...)`; se comprueban los resultados LONG y los errores para cero argumentos, `*`, argumentos sobrantes, precisión inválida y entrada DOUBLE, incluyendo la posición del error. Las firmas de errores preservan `NULL` para la precisión NULL cuando hay argumentos sobrantes. `distinct_aggregate_arities_aliases_and_expressions_match_questdb` cubre estos casos y `aggregate_special_expressions_oracle.jsonl` contiene 194 respuestas completas (113 resultados, 81 errores), cotejadas con `/exec`.

Verificación: `tools/check.sh` pasó con 415 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales y 194 consultas especializadas coinciden con QuestDB 10.1.0. Pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-19 — claves `GROUP BY` con alias en agregados distintos

Se resolvieron alias de `GROUP BY` contra expresiones y columnas elegidas, y se habilitaron `day_of_week` y `week_of_year` como claves de proyección al combinarse con agregados. En `days` se cotejan `id % 2 AS bucket`, agrupación por símbolo aliased, claves temporales calculadas, alias cualificados, NULL/filtrado, `count_distinct` y `approx_count_distinct`. Se conservan tipos/encabezados y posiciones para precisión inválida y conversión STRING. `distinct_aggregates_grouped_h2_aliases_match_questdb` y `aggregate_distinct_grouping_oracle.jsonl` cubren cinco consultas con resultado y dos errores del oráculo (8 capturas totales, seis con resultado).

Verificación: la prueba dirigida pasó. `tools/check.sh` pasó con 416 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales y las 8 capturas H2 (6 resultados y 2 errores) coinciden con QuestDB 10.1.0. También pasaron formato, sintaxis del runner y `git diff --check`.

## 2026-11-19 — proyecciones escalares con agregados en `GROUP BY`

Se extrajo una conversión compartida de `SelectPiece` a `Proj` y ahora se usa tanto en SELECT proyectado sin agregados como en SELECT agrupado con funciones escalares y agregados. Las claves seleccionadas conservan su expresión fuente y alias, y se comparan con el árbol de expresión de `GROUP BY`. Se extendió el saneamiento de alias de tabla para proyecciones temporales. H2 comprueba `abs`, `lower`, `coalesce`, `day`, `year`, `day_of_week`, `week_of_year`, clave aritmética, alias de tabla, NULL y combinaciones de agregados distintos. `distinct_aggregates_grouped_h2_aliases_match_questdb` y `aggregate_distinct_grouping_oracle.jsonl` cotejan 14 respuestas completas (12 resultados, 2 errores).

Verificación: `tools/check.sh` pasó con 416 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` pasó: 4447 cuentas generales y las 14 respuestas H2 coinciden con QuestDB 10.1.0. Pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## 2026-11-19 — matriz de proyecciones escalares agrupadas

Se amplió el manifest H2 y se añadieron pruebas de texto, regex, funciones numéricas, comparaciones booleanas, cast, JSON, contexto y geoespacial junto a agregados. Incluye llamadas aliasadas y sin alias, `GROUP BY` con alias de tabla, NULL, y errores de tipo/aridad con posición. `grouped_scalar_projection_matrix_matches_questdb` y `grouped_scalar_projections_oracle.jsonl` cotejan 24 respuestas completas (22 resultados, 2 errores), incluyendo `geo_distance_meters`, `within_radius`, `within_box`, `geo_within_radius_latlon` y `make_geohash`. Se corrigió la posición de errores de validación de proyecciones agrupadas para que apunte al elemento del `SELECT`, como hace QuestDB.

Verificación: la prueba dirigida pasó. `tools/check.sh` pasó con 417 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales, 14 capturas del manifest de agregados distintos agrupados y 24 capturas escalares agrupadas coinciden con QuestDB 10.1.0. Pasaron formato, sintaxis del runner y `git diff --check`.

## Próxima tarea

Continuar la matriz con las proyecciones `switch`, `bar`, `to_uuid`, `to_timestamp`/`to_date`, `lpad`/`rpad` y funciones de `pg_catalog`; comprobar además errores de columna y valores fuera de rango, NULL y alias cualificados contra el oráculo.


## 2026-11-19 — matriz escalar agrupada extendida

Se completó la matriz pendiente para `switch`, `bar`, `to_uuid`, `to_timestamp`, `to_date`, `lpad`, `rpad` y `pg_catalog.version`, `pg_get_userbyid`, `pg_table_is_visible`. El manifest H2 contiene 15 respuestas completas del oráculo (14 resultados y 1 error de columna con posición); incluye valores NULL, fecha inválida que convierte a NULL y extremos UUID. `grouped_scalar_projection_extended_matrix_matches_questdb` comprueba las salidas Rust.

Verificación: la prueba dirigida pasó. `tools/check.sh` pasó con 418 pruebas SQL, 4 de storage y 3 de types. `tools/run_differential.sh` terminó con código 0: 4447 cuentas generales y coinciden en vivo los 14 resultados y el error del manifest extendido, junto con las capturas previas. Pasaron formato, sintaxis del runner y `git diff --check`.

## Próxima tarea

Seguir la auditoría del ejecutor SELECT agrupado: ampliar la matriz H2 a proyecciones escalares anidadas/combinadas con agregados (`CASE`/`switch`, concatenación y operadores), errores de tipos/argumentos y dependencias cualificadas, usando el oráculo y añadiendo regresiones Rust antes de avanzar a otras capas.


## 2026-11-19 — cadenas de concatenación en claves escalares agrupadas

El parser de `||` ahora consume cadenas de operandos con columnas, literales y calificadores de tabla, en vez de detenerse tras un único identificador. Se añadieron las formas `note || ':' || location` y `d.note || ':' || d.location` con `count()` a la matriz H2: 17 respuestas completas, 16 resultados y 1 error. Rust contrasta ambas salidas con el oráculo.

Verificación: `grouped_scalar_projection_extended_matrix_matches_questdb` pasó; `tools/check.sh` pasó con 418 pruebas SQL, 4 de storage y 3 de types; `tools/run_differential.sh` terminó con código 0, 4447 cuentas generales y los 16 resultados/1 error de esta matriz coinciden en vivo con QuestDB 10.1.0. Pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## Próxima tarea

Completar composición de escalares agrupados: admitir funciones escalares anidadas como `lower(concat(...))`, `lpad(lower(...))` y ramas escalares dentro de `switch`; implementar y probar `CASE WHEN` buscado y `CASE valor WHEN` simple. Añadir errores de tipos/aridad y dependencias cualificadas con evidencia del oráculo.


## 2026-11-19 — llamada anidada `lower(concat(...))` en GROUP BY

`lower(...)` admite ahora una concatenación anidada como entrada. La resolución reutiliza la proyección CONCAT existente; se conservaron la comparación de clave agrupada y el saneamiento del alias de tabla. H2 comprueba el NULL de origen (que CONCAT convierte a texto vacío), UTF-8, alias cualificado y resultado agregado. Se añadieron dos respuestas del oráculo a `grouped_scalar_projections_extended_oracle.jsonl`.

Verificación: `grouped_scalar_projection_extended_matrix_matches_questdb` pasó; `tools/check.sh` pasó con 418 pruebas SQL, 4 de storage y 3 de types; `tools/run_differential.sh` terminó con código 0, 4447 cuentas generales y coinciden en vivo 18 resultados y 1 error de la matriz extendida con QuestDB 10.1.0. Pasaron formato, sintaxis del runner y `git diff --check`.

## Próxima tarea

Completar la composición escalar pendiente: `lpad(lower(...))`, ramas escalares anidadas en `switch`, y `CASE WHEN` buscado/`CASE valor WHEN` simple agrupados; verificar también errores de tipos/aridad y dependencias cualificadas con QuestDB 10.1.0.


## 2026-11-19 — `lpad(lower(...))` como clave agrupada

`lpad` admite ahora `lower(...)` como valor de entrada. Se conserva la resolución del ancho y el relleno existentes, con evaluación anidada para cada fila y comparación exacta de la expresión agrupada. H2 comprueba NULL, texto UTF-8 y alias cualificado; se añadieron dos respuestas completas a `grouped_scalar_projections_extended_oracle.jsonl`.

Verificación: `grouped_scalar_projection_extended_matrix_matches_questdb` pasó; `tools/check.sh` pasó con 418 pruebas SQL, 4 de storage y 3 de types; `tools/run_differential.sh` terminó con código 0, 4447 cuentas generales y 20 resultados más 1 error de la matriz extendida coinciden en vivo con QuestDB 10.1.0. Pasaron formato, sintaxis del runner y `git diff --check`.

## Próxima tarea

Implementar `CASE WHEN` buscado y `CASE valor WHEN` simple como proyecciones escalares agrupadas; cubrir ramas de texto/NULL, resultados de columna, alias cualificados y errores de tipos/aridad. Después extender la misma resolución para resultados escalares anidados dentro de `switch`.


## 2026-11-19 — `CASE` simple y buscado en GROUP BY

El parser convierte `CASE WHEN ... THEN ... [ELSE ...] END` y `CASE valor WHEN ... THEN ... END` a ramas condicionales reutilizadas por la proyección `switch`. Se evalúan condiciones por fila antes de agregar y se admiten resultados de texto literal, columna o NULL. Los alias cualificados se eliminan de condiciones y resultados al preparar la clave. H2 añade diez capturas completas: ramas de texto y columna, CASE simple sin ELSE, alias cualificado, columna inválida, condición no booleana y mezcla INT/CHAR con posiciones exactas. Se fija además el tipo de salida CHAR para literales de un carácter/NULL y INT para ramas numéricas enteras.

Verificación: `grouped_scalar_projection_extended_matrix_matches_questdb` pasó; `tools/check.sh` pasó con 418 pruebas SQL, 4 de storage y 3 de types; `tools/run_differential.sh` terminó con código 0, 4447 cuentas generales y 27 resultados más 4 errores de la matriz extendida coinciden en vivo con QuestDB 10.1.0. Pasaron formato, sintaxis del runner y `git diff --check`.

## Próxima tarea

Completar evaluación condicional: admitir resultados escalares anidados dentro de `switch` (incluidos NULL, alias cualificados y coerciones), cotejando tipos y errores con QuestDB 10.1.0.


## 2026-11-19 — resultados escalares anidados en `CASE`

Las ramas de `CASE` ahora usan el mismo operando escalar del ejecutor SELECT, por lo que pueden evaluar `lower(note)`, `concat(note, '!')`, combinaciones `lpad(lower(note), ...)`/`concat(...)` y resultados NULL. La comparación de expresiones de CASE recorre operandos anidados, lo que permite agrupar por alias con referencias cualificadas (`d.note`). Se mantienen las reglas de inferencia CHAR/INT y se ajusta a la posición del nombre de columna el error de una rama `lower(missing)`. El manifest H2 suma cinco capturas completas (cuatro resultados, un error) a la matriz: ahora contiene 36 (31 resultados, 5 errores), cotejadas con QuestDB 10.1.0.

Verificación: `grouped_scalar_projection_extended_matrix_matches_questdb` pasó; `tools/check.sh` pasó con 418 pruebas SQL, 4 de storage y 3 de types; `tools/run_differential.sh` terminó con código 0: 4447 consultas generales y 31 resultados más 5 errores de la matriz extendida coinciden en vivo. Pasaron `cargo fmt --all -- --check` y `git diff --check`.

## Próxima tarea

Añadir cobertura de una clave FLOAT real a `switch` con resultados escalares. Los fixtures H1/H2 disponibles solo aportan DOUBLE, no FLOAT; buscar una tabla fijada que tenga FLOAT o generar una captura aislada verificable antes de declarar esa rama cubierta.


## 2026-11-19 — resultados escalares anidados en `switch`

`switch(key, case, result, ..., else)` acepta ahora resultados anidados de proyección (por ejemplo `lower(note)` y `concat(note, '!')`). Las llamadas con resultados escalares se convierten a condiciones por igualdad y reutilizan la resolución/evaluación por fila de `CASE`; los argumentos clave y casos conservan validación de tipos, clave soportada y ramas duplicadas. Se prueban alias cualificados (`d.id`, `d.note`), resultado NULL, incompatibilidad INT/STRING, columna ausente y rama duplicada, con posiciones cotejadas. Se capturaron seis respuestas completas adicionales del oráculo; la matriz extendida suma 42 (34 resultados, 8 errores).

Verificación: `grouped_scalar_projection_extended_matrix_matches_questdb` pasó; `tools/check.sh` pasó con 418 pruebas SQL, 4 de storage y 3 de types; `tools/run_differential.sh` terminó con código 0: 4447 consultas generales y 34 resultados más 8 errores de la matriz extendida coinciden en vivo con QuestDB 10.1.0. Pasaron `cargo fmt --all -- --check`, `bash -n tools/run_differential.sh` y `git diff --check`.

## Próxima tarea

Añadir cobertura de una clave FLOAT real a `switch` con resultados escalares. Los fixtures H1/H2 disponibles solo aportan DOUBLE, no FLOAT; buscar una tabla fijada que tenga FLOAT o generar una captura aislada verificable antes de declarar esa rama cubierta.


## 2026-11-19 — coerciones y claves de `switch` con ramas anidadas

La matriz de ramas escalares de `switch` confirma que las claves BOOLEAN son válidas, que un caso STRING numérico puede convertirse a LONG, y que una cadena no convertible falla con el mensaje y posición de QuestDB. Las ramas numéricas mixtas INT/LONG ahora promueven el tipo común a LONG; se conserva la validación de tipos incluso con `LIMIT 0`. Se añadió una captura H1 de clave BOOLEAN y seis respuestas H2 (cuatro resultados y dos errores); el manifest H2 tiene 48 respuestas completas (38 resultados, 10 errores).

Verificación: `grouped_scalar_projection_extended_matrix_matches_questdb` y `switch_nested_scalar_boolean_key_matches_questdb` pasaron; `tools/check.sh` pasó con 419 pruebas SQL, 4 de storage y 3 de types; `tools/run_differential.sh` terminó con código 0: 4447 consultas generales, 38 resultados/10 errores H2 y un resultado H1 de `switch` coinciden en vivo con QuestDB 10.1.0. Pasaron formato, sintaxis del runner y `git diff --check`.

## Próxima tarea

Añadir cobertura de una clave FLOAT real a `switch` con resultados escalares. Los fixtures H1/H2 disponibles solo aportan DOUBLE, no FLOAT; buscar una tabla fijada que tenga FLOAT o generar una captura aislada verificable antes de declarar esa rama cubierta.


## 2026-11-19 — claves tipadas de `switch` con ramas escalares

La comparación completa de `/exec` confirma resultados para claves BOOLEAN, SYMBOL, CHAR, FLOAT, DOUBLE, DATE y TIMESTAMP en `switch` con `lower(note)` como rama. `sensors.score` aporta una clave FLOAT real: se cotejaron casos FLOAT y STRING numérico, además del error FLOAT para texto inválido. Las ramas temporales convierten números a sus unidades nativas (DATE ms, TIMESTAMP µs) y aceptan fechas ISO; las fechas inválidas y los textos no numéricos conservan errores y posición 0. Los errores INT en claves SYMBOL/CHAR conservan mensaje y posición. `switch_nested_oracle.jsonl` contiene 17 respuestas H1 (11 resultados, 6 errores); la matriz H2 conserva 48 respuestas completas (38 resultados, 10 errores).

Verificación: `switch_nested_scalar_key_types_match_questdb` pasó; `tools/check.sh` pasó con 419 pruebas SQL, 4 de storage y 3 de types; `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` terminó con código 0: 4447 consultas generales, 38 resultados/10 errores H2 y 11 resultados/6 errores H1 cotejados en vivo con QuestDB 10.1.0. Pasaron formato, sintaxis del runner y `git diff --check`.

## Próxima tarea

Extender la matriz condicional a resultados BOOLEAN y SYMBOL/CHAR, incluidos NULL y mezclas de tipos; cotejar encabezados, valores y errores con QuestDB 10.1.0.

## 2026-11-19 — coerciones FLOAT/DOUBLE y temporales en `CASE`

`CASE` simple y buscado ahora convierten los valores de rama al tipo común inferido: una rama INT con FLOAT produce FLOAT (`1.0`) y FLOAT con DOUBLE produce DOUBLE. Las ramas NULL conservan el tipo concreto FLOAT, DATE o TIMESTAMP. Las combinaciones incompatibles DATE/TIMESTAMP y TIMESTAMP/LONG reproducen mensaje y posición del oráculo; la resolución conserva sus errores con `LIMIT 0`. `case_scalar_coercions_oracle.jsonl` contiene diez respuestas H1 completas (ocho resultados y dos errores).

Verificación: `case_numeric_and_temporal_result_coercions_match_questdb` pasó; `tools/check.sh` pasó con 420 pruebas SQL, 4 de storage y 3 de types; `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` terminó con código 0: 4447 consultas generales y coinciden en vivo las matrices H2 existentes, 11 resultados/6 errores de `switch` H1 y 8 resultados/2 errores de `CASE` H1. Pasaron formato, sintaxis del runner y `git diff --check`.

## Próxima tarea

Extender la matriz condicional a resultados BOOLEAN y SYMBOL/CHAR, incluidos NULL y mezclas de tipos; cotejar encabezados, valores y errores con QuestDB 10.1.0.

## 2026-11-22 — formato de `exec.rs` y posición del error de `CASE`

`tools/check.sh` fallaba en el paso de formato sobre `merge_case_result_tag` (`exec.rs:12421`): el último commit no estaba formateado, y ese fallo ocultaba una regresión. `case_boolean_symbol_char_results_match_questdb` esperaba posición 29 y el port devolvía 37 en `SELECT CASE WHEN id = 1 THEN ok ELSE 'x' END AS k, count() FROM sensors GROUP BY k`; `/exec` de QuestDB 10.1.0 confirma `inconvertible types: BOOLEAN -> CHAR [from=BOOLEAN, to=CHAR]` en 29.

La matriz de pares THEN/ELSE (10 tipos, 90 sentencias con `=` y `>`) mostró que QuestDB informa la posición del operando nombrado como `from=` en el mensaje, que es la rama previa cuando el par incluye BOOLEAN, DATE o TIMESTAMP y la rama nueva en el resto. `merge_case_result_tag` recibe ahora la posición de ambos lados y aplica esa regla; `resolve_case` solo ordena los tipos y conserva el resto del comportamiento. Ese modelo se superó el mismo día, ver la entrada siguiente: la diferencia real es el orden de plegado de la reescritura a `switch`, no el tipo del par.

Verificación: `cargo test -p qdb-sql --offline` y `tools/check.sh` terminaron con código 0 (421 pruebas SQL, 4 de storage, 2 de servidor, 1 de platform y 3 de types); `cargo fmt --all -- --check` pasa. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` terminó con código 0: 27 bloques de capturas y 4447 consultas cotejadas en vivo, incluidas las 38 proyecciones escalares H2, las 11 de `switch` y las 8 de coerciones de `CASE`. `git diff --check` también pasa.

Divergencias descubiertas y no corregidas (sin captura que las cubra): con condiciones distintas de `=`, QuestDB invierte el par y culpa al ELSE; por ejemplo `CASE WHEN id > 1 THEN 1 ELSE ts END` da `TIMESTAMP -> INT` en 36 y el port devuelve `INT -> TIMESTAMP` en 29. Además, en el camino de igualdad la promoción numérica no se refleja en el mensaje: `CASE WHEN id = 1 THEN 1 WHEN id = 2 THEN 10000000000 ELSE ok END` da `INT -> BOOLEAN` en el oráculo y `LONG -> BOOLEAN` en el port.

## Próxima tarea

Cubrir los dos caminos de resolución de `CASE` frente a QuestDB 10.1.0: condiciones de igualdad (incluida la promoción numérica en el mensaje) y condiciones generales (donde el ELSE fija el tipo base y se culpa al ELSE). Añadir capturas completas de `/exec` para ambas familias y ajustar `resolve_case`/`merge_case_result_tag` hasta que coincidan mensaje y posición.

## 2026-11-22 — los dos caminos de resolución de `CASE`

El código del oráculo (`SqlParser.rewriteCase` y `SwitchFunctionFactory`) explica la diferencia: un `CASE WHEN` cuyas condiciones son todas `<columna> = <constante>` sobre la misma columna se reescribe como `switch`, y el switch siembra el tipo común con el ELSE para plegar después los THEN en orden. Cualquier otra condición (`>`, `<>`, `IN`, `AND`, `= <columna>`, `= <expresión>`, un literal negativo) lo deja como `case`, que pliega los THEN y luego el ELSE. Ambos usan `CaseCommon.getCommonType`, que informa `<valor> -> <acumulado>` en la posición del propio valor. La regla anterior —culpar al lado `from` cuando el par incluía BOOLEAN, DATE o TIMESTAMP— era un atajo que solo acertaba en los pares ya capturados y se elimina.

Cambios: `CaseExpr.simple` marca `CASE x WHEN` y `switch(...)`, que QuestDB compila siempre como switch; `case_resolution_uses_switch_order` decide el orden y descarta los literales negativos, que en QuestDB son operaciones unarias; `merge_case_result_tag` informa siempre el valor nuevo contra el acumulado; la promoción numérica elige el tipo más ancho (`BYTE` + `SHORT` da `SHORT`, antes `BYTE`); el texto sigue el `typeEscalationMap` asimétrico (`CHAR`+`SYMBOL` da `SYMBOL`, `SYMBOL`+`CHAR` da `STRING`, `VARCHAR` gana) y un `SYMBOL` nunca sale de un `CASE` (sale `STRING`); la rama sin ELSE y las ramas NULL de `BYTE`, `SHORT`, `BOOLEAN` y `CHAR` rinden `0`/`false`/carácter 0 como el `NullConstant` del oráculo, y un `CHAR` 0 se convierte en NULL al pasar a texto.

Capturas: `case_result_type_paths_oracle.jsonl` (3078 respuestas completas de `/exec`: 875 resultados y 2203 errores) recorre 20 valores × 20 pares en los dos caminos, más dos ramas con y sin ELSE, `CASE x WHEN`, mezcla de `=` y `>`, y las condiciones `IS NULL`, `= NULL`, `= <columna>`, `IN`, `AND`, paréntesis y `= 1.5`. `tools/run_differential.sh` las coteja en vivo.

Verificación: `tools/check.sh` terminó con código 0 (422 pruebas SQL, 4 de storage, 3 de types, 2 de servidor y 1 de platform); `case_result_type_paths_match_captured_exec` cubre 90 errores con mensaje y posición y 48 resultados con filas y tipo declarado; el runner diferencial terminó con código 0. Además, una matriz de 3200 consultas contra el `/exec` en marcha coincidió en mensaje, filas y tipos, sin discrepancias.

Límite encontrado (ajeno a la resolución de tipos): en una proyección agrupada el parser del port no acepta condiciones de `CASE` con literal negativo (`id = -1`), con aritmética (`id = 1 + 0`) ni con `::cast`; QuestDB sí.

## Próxima tarea

Arreglar el troceado de la expresión `CASE` en proyecciones agrupadas para condiciones con literal negativo, aritmética y `::cast`, que hoy responden `unsupported CASE expression: expected THEN` o `unsupported: SELECT list must name columns or *`. Añadir capturas de `/exec` y cotejar mensaje y posición, y entonces cubrir en la matriz de tipos las condiciones con `-1` que QuestDB deja en el camino general.

## 2026-11-23 — condiciones `CASE` agrupadas y primer HTTP de consulta

`parse_filter_operand` ahora reconoce la expresión `CASE` completa antes de trocear operadores aritméticos. `execute_group` conserva la posición de la expresión seleccionada al resolver su clave, de modo que los errores de tipos mantienen las posiciones capturadas. Se añadieron tres capturas completas H1 de `/exec` para condición con literal negativo, aritmética y cast de columna, además de `grouped_case_conditions_accept_negative_arithmetic_and_cast_operands` y comparación viva en el runner.

Se añadió `qdb serve --data-dir DIR [--http-bind HOST:PORT]` con `/health` y `GET /exec?query=...` sobre el lector actual. `QueryResult` conserva el tipo de cada columna aunque no se devuelvan filas y el endpoint expone SYMBOL como VARCHAR; conserva el índice temporal al proyectar directamente la columna designada. POST se cotejó con QuestDB y responde 405 `Method POST not supported`. El endpoint es de solo lectura y no cubre aún todos los errores ni el contrato completo.

Verificación: `tools/check.sh` pasó con 422 pruebas SQL, 4 de storage, 3 unitarias de servidor, 1 integración HTTP, 2 de CLI y 3 de types. El runner diferencial terminó con código 0, incluyendo 4447 recuentos de filas en vivo, 875 resultados/2203 errores de la matriz de tipos `CASE` y 3 respuestas completas nuevas de condición agrupada. Para HTTP, respuestas GET de consulta, resultado vacío tipado, timestamp y rechazo POST se contrastaron manualmente con `/exec` 10.1.0. Pasaron formato y `git diff --check`.

## 2026-11-23 — metadatos HTTP alineados con `/exec`

`QueryResult` conserva tipos declarados y el índice temporal de salida. `GET /exec` usa esos metadatos incluso con `LIMIT 0`, convierte SYMBOL a VARCHAR en el protocolo y etiqueta la columna temporal solo cuando proyecta directamente la designada. El endpoint normaliza `unknown column` a `Invalid column` con su posición. POST reproduce el 405 de QuestDB (`Method POST not supported`), confirmado en el endpoint 10.1.0.

Pruebas: la integración HTTP coteja JSON completo para selección de filas, resultado vacío (tipo SYMBOL/VARCHAR), timestamp y error de columna. Tres pruebas unitarias cubren JSON/UTF-8/POST. `tools/check.sh` pasó con 422 SQL, 4 storage, 3 de servidor, 1 integración HTTP, 2 CLI, 1 platform y 3 types. `cargo fmt --all`, `bash -n tools/run_differential.sh` y `git diff --check` pasaron. El runner diferencial anterior al cambio de metadatos ya había cotejado 4447 cuentas vivas y las matrices CASE; esta modificación no cambia los valores TSV.

## 2026-11-23 — append durable mínimo y apertura cruzada

`qdb-storage::append_fixed_row` añade una fila a tablas no-WAL `PARTITION BY NONE` con timestamp designado y columnas escalares de ancho fijo. Sincroniza los datos de columnas antes de publicar el slot inactivo de `_txn`; serializa escritores Rust con un lock local y rechaza timestamps fuera de orden. La fixture independiente `tests/fixtures/h1_write` se creó con QuestDB 10.1.0 y no altera H1/H2. Se conserva el centinela real de la tabla NONE en la sección de particiones y se copian tamaños A/B al alternar slots.

Verificación: las pruebas cubren append/reapertura desde Rust y rechazo de fila fuera de orden sin cambiar `_txn`. QuestDB 10.1.0 abrió una copia modificada por Rust y devolvió las cuatro filas en orden; en la misma copia el motor hizo su migración normal de versión 426 a 430. `tools/check.sh` pasó con 422 pruebas SQL, 6 storage, 3 unitarias de servidor, 1 integración HTTP, 2 CLI, 1 platform y 3 types. No se anuncia compatibilidad general: este corte no implementa el lock de QuestDB, WAL, tipos variables, particiones, rollback tras fallo a mitad de append ni coordinación con un writer QuestDB concurrente.

## 2026-11-23 — lectura HTTP más robusta

El lector de requests ahora espera el terminador de cabeceras aunque llegue fragmentado, rechaza conexiones cerradas antes de completarlo con 400, limita cada cabecera a 16 KiB (431) y aplica un timeout de lectura de 15 segundos (408). Las pruebas de socket cubren fragmentación, truncado y exceso de tamaño; la integración cubre además `/exec` sin `query` y un escape porcentual inválido. El arranque y ejemplos de consulta están en `README.md`.

Evidencia del oráculo 10.1.0: una solicitud truncada y un target con escape inválido cierran la conexión sin respuesta; QuestDB devolvió 404 para `/health` (no implementa esa ruta). El port emite respuestas 400/431 explícitas para entradas malformadas, por lo que esos casos no se anuncian como paridad HTTP exacta.

## 2026-11-23 — primer ILP/TCP de escritura

`qdb serve` acepta ahora `--ilp-bind HOST:PORT`. El listener procesa líneas con measurement existente, campos numéricos/booleanos y STRING/VARCHAR entrecomillados, timestamp nanosegundo explícito y tags SYMBOL existentes o nuevos; convierte ns a µs y usa el append del storage. Una conexión puede enviar varias líneas. Requiere esquema previo. No implementa autenticación, UDP, batches transaccionales ni confirmación/reintento; los errores cierran la conexión y quedan en stderr.

Verificación: la prueba de integración levanta HTTP e ILP en puertos efímeros, copia la fixture de escritura bajo `target`, divide una línea entre dos escrituras TCP, envía luego una segunda línea por la misma conexión, comprueba datos y timestamp, apaga el servidor y vuelve a leer la tabla desde un proceso CLI nuevo. El oráculo 10.1.0 recibió la línea `append_probe value=30i 1577836802000000000` y PostgreSQL Wire devolvió las tres filas, incluida `2020-01-01 00:00:02.000000 / 30`. `tools/check.sh` pasó con 422 SQL, 6 storage, 4 unitarias de servidor, 2 integraciones HTTP/ILP, 2 CLI, 1 platform y 3 types; formato y `git diff --check` pasan.

## 2026-11-23 — tags ILP sobre mapas SYMBOL existentes

El writer admite columnas SYMBOL si el valor ya existe en el mapa y conserva el tamaño de las secciones de símbolos al alternar slots `_txn`. ILP separa tags de fields, exige que cada tag apunte a SYMBOL y rechaza valores de tag desconocidos antes de publicar la fila. No cambia `.c`, `.o` ni `.k`; por eso no inventa claves ni deja desactualizado el índice hash.

Verificación: la fixture `tag_probe` (TIMESTAMP, SYMBOL, LONG) la creó QuestDB 10.1.0. Un test Rust añade una fila con la clave `north`, rechaza `west` sin modificar `_txn` y comprueba que el conteo SYMBOL permanece en dos. La integración HTTP/ILP transmite el tag `site=north`, comprueba el rechazo de `west` y reabre ambas tablas tras detener el servidor. QuestDB 10.1.0 abrió la copia escrita por Rust y PostgreSQL Wire devolvió `north / 30` como tercera fila. `tools/check.sh` pasó con 422 SQL, 7 storage, 4 unitarias de servidor, 2 integraciones HTTP/ILP, 2 CLI, 1 platform y 3 types; `cargo fmt --all` y `git diff --check` pasan.

## 2026-11-23 — PostgreSQL Wire para consultas simples

Se añadió `--pg-bind HOST:PORT` al servidor. El listener implementa handshake PostgreSQL v3 sin TLS/autenticación, respuestas de parámetros de sesión y el protocolo simple-query: `SELECT` devuelve `RowDescription`, `DataRow`, `CommandComplete` y `ReadyForQuery`; los errores SQL salen como `ErrorResponse`. El listener usa el mismo ejecutor SQL y las mismas restricciones de lectura que HTTP/CLI. Extended query, prepared statements, cancelación, autenticación, TLS y semántica completa de OID/tipos siguen fuera.

Verificación: `simple_query_returns_rows_over_postgres_wire` cubre handshake y una consulta sobre `tests/fixtures/h1`. Se arrancó el binario con HTTP y PostgreSQL Wire en puertos locales; `psql 'host=127.0.0.1 port=19177 user=qdb dbname=qdb sslmode=disable' -X -A -t -c 'SELECT id FROM sensors ORDER BY id LIMIT 3'` recibió las tres filas esperadas (incluido NULL). `tools/check.sh` pasó: 422 pruebas SQL, 7 de storage, 5 unitarias del servidor, 2 integraciones HTTP/ILP, 2 CLI, 1 platform y 3 types; `git diff --check` también pasó.

## 2026-11-23 — escapes ILP para nombres y tags

El receptor separa delimitadores no escapados y decodifica escapes en measurement, nombres y valores de tags antes de resolver el esquema y mapa SYMBOL. `tests/fixtures/h1_write/oracle/ilp_new_symbol_escaped.json` conserva la respuesta de QuestDB 10.1.0 para tags `west` y `west\ bay`. Los campos STRING/VARCHAR entrecomillados se añadieron en la entrada siguiente.

Verificación: pruebas unitarias cubren `\ `, `\,`, `\=`, escapes incompletos y delimitadores; la integración verifica `_txn`/conteo sin cambios para tags desconocidos y escapados.

## 2026-11-23 — append durable STRING/VARCHAR e ILP de texto

El writer añade STRING con offsets `.i` y payload UTF-16 `.d`, y VARCHAR con registros auxiliares de 16 bytes, hasta 9 bytes UTF-8 inline y payload `.d` para valores mayores. Para ambas familias el payload llega a disco antes de su índice auxiliar y `_txn`; NULL y cadena vacía mantienen sus representaciones QuestDB. ILP acepta STRING/VARCHAR existentes con valores entrecomillados, comas y escapes `\"`/`\\`, y la integración confirma lectura tras reiniciar el proceso.

Verificación: pruebas Rust cubren STRING Unicode suplementario, vacío y NULL, más VARCHAR de 9 y 10 bytes, Unicode multibyte, vacío y NULL. QuestDB 10.1.0 abrió copias escritas por Rust y devolvió las mismas filas; respuestas completas están en `tests/fixtures/h1_write/oracle/string_append_crossopen.json` y `varchar_append_crossopen.json`. La integración ILP inserta STRING/VARCHAR con coma y Unicode, detiene el servidor y lee ambos por CLI. `tools/check.sh` pasó con 422 SQL, 9 storage, 8 unitarias del servidor, 2 integraciones HTTP/ILP, 2 CLI, 1 platform y 3 types.

## 2026-11-23 — nuevas claves SYMBOL y escritura ILP de texto

El append ahora añade claves SYMBOL a `.c/.o`, al índice hash `.k/.v` y al conteo de `_txn`, incluyendo posting adicional por colisión, overflow a un segundo bloque y crecimiento para un bucket disperso. ILP decodifica tags escapados y acepta fields STRING/VARCHAR entrecomillados con coma, comillas escapadas y Unicode. Las fixtures `string_probe` y `varchar_probe`, junto con las capturas `string_append_crossopen.json`, `varchar_append_crossopen.json` y `symbol_append_crossopen.json`, permiten abrir en QuestDB 10.1.0 los archivos escritos por Rust y leer las filas nuevas.

Verificación: `tools/check.sh` pasó con 422 pruebas SQL, 9 de storage, 8 unitarias de servidor, 2 integraciones HTTP/ILP, 2 CLI, 1 platform y 3 types. Las pruebas específicas de append SYMBOL e ILP pasaron; `git diff --check` y la validación JSON de las cuatro capturas de escritura también pasaron. El proceso de QuestDB compartido en 127.0.0.1:19011 se dejó intacto.

El servidor ya ofrece HTTP `/health` y `/exec`, PostgreSQL Wire simple-query e ILP/TCP con append limitado a tablas existentes. En esta fecha el append aún no tenía una marca durable para aislar una interrupción; la entrada siguiente añade ese guardado dentro del port.

## Próxima tarea

Ampliar PostgreSQL Wire con extended-query/prepared statements para que clientes PostgreSQL habituales puedan preparar consultas. Mantener acotado el protocolo y cotejar handshake, Parse/Bind/Describe/Execute/Sync y errores con clientes PostgreSQL.

## 2026-11-23 — intent durable y bloqueo ante append interrumpido

El writer crea y sincroniza `.qdb-rust-append.intent` antes de modificar mapas o columnas, y lo elimina después de publicar `_txn`. El intent guarda la versión base: si el proceso se interrumpe antes de avanzar `_txn`, `open_table` bloquea lecturas y escrituras Rust para que no se expongan filas ni se siga escribiendo sobre índices parciales; si `_txn` avanzó exactamente una versión, la siguiente apertura reconoce el commit y limpia el intent. El lock Rust pasó de un archivo `create_new` susceptible a quedar huérfano a un lock exclusivo del sistema operativo que se libera al morir el proceso.

Los failpoints cubren escrituras de `.c`, `.o`, postings `.v`, entradas `.k`, cabecera del índice, columnas y después del commit `_txn`. Las pruebas verifican que `_txn` permanezca idéntico y el port rechace abrir la tabla para cada corte precommit, y que un corte postcommit permita limpiar y continuar. Esto no repara ficheros para que una instancia externa de QuestDB los abra después de una interrupción; el acceso directo tras un fallo sigue fuera de compatibilidad.

Verificación: `tools/check.sh` pasó con 422 pruebas SQL, 13 de storage, 8 unitarias de servidor, 2 integraciones HTTP/ILP, 2 CLI, 1 platform y 3 types; también pasaron `cargo fmt --all` y `git diff --check`.

## Próxima tarea

Ampliar PostgreSQL Wire con extended-query/prepared statements. Empezar por el ciclo Parse/Bind/Describe/Execute/Sync y los tipos textuales; cotejar los mensajes y errores con un cliente PostgreSQL real y QuestDB 10.1.0.

## 2026-11-23 — PostgreSQL Wire extended-query inicial

El listener mantiene statements y portals por conexión y acepta Parse, Bind, Describe, Execute, Sync, Close y Flush. Bind aplica parámetros NULL/textuales con OID de texto, booleano o numérico; escapa comillas y solo sustituye `$n` fuera de cadenas, identificadores y comentarios. Describe devuelve metadatos de parámetro/fila; Execute devuelve filas y `CommandComplete`; los errores extended esperan Sync antes de reanudar. Los formatos binarios y Execute con límite de filas se rechazan explícitamente.

`extended_query_binds_and_executes_a_typed_parameter` recorre Parse/Bind/Describe portal/Execute/Sync sobre socket; dos pruebas unitarias cubren escaping anti-inyección y placeholders dentro de comentarios/cadenas/identificadores. También se compiló un cliente C temporal contra libpq 18.6: `PQprepare` y `PQexecPrepared` ejecutaron `SELECT id FROM sensors WHERE id = $1` y devolvieron `PGRES_TUPLES_OK`, una fila con `1`. El cliente y el binario de prueba quedaron bajo `target/`, no en el source tree.

Verificación: `tools/check.sh` pasó con 422 pruebas SQL, 13 de storage, 11 unitarias de servidor, 2 integraciones HTTP/ILP, 2 CLI, 1 platform y 3 types; `cargo fmt --all -- --check` y `git diff --check` pasan. El servidor de prueba en 127.0.0.1:19121 se detuvo; el QuestDB compartido en 127.0.0.1:19011 quedó intacto.

Límites: los formatos de resultado/parámetro binarios y `Execute` con máximo de filas no están implementados; el SQLSTATE es genérico y no se ha cotejado una matriz de errores con QuestDB. El port sigue sin autenticación/TLS.

## Próxima tarea

Completar semántica extendida que esperan drivers: mantener `PortalSuspended` y cursor al limitar filas, formatos binarios para tipos PostgreSQL básicos y pruebas de recuperación tras error hasta Sync; contrastar errores y descripciones con libpq y QuestDB 10.1.0.

## 2026-11-23 — PostgreSQL Wire PortalSuspended

`Execute` ahora conserva el resultado y la siguiente posición de cada portal. Si el cliente pide un máximo de filas, envía ese bloque y `PortalSuspended`; los Execute posteriores continúan desde el cursor y el último termina con `CommandComplete`. Los portales retienen la consulta preparada incluso si se cierra el nombre del statement.

`extended_query_binds_and_executes_a_typed_parameter` prepara `id >= $1`, limita la consulta a tres filas y ejecuta tres bloques de una fila; comprueba dos suspensiones y un cierre completo sin filas repetidas ni perdidas. La prueba anterior de libpq `PQprepare`/`PQexecPrepared` se mantiene para el ciclo sin límite.

Verificación: `tools/check.sh` pasó con 422 pruebas SQL, 13 de storage, 11 unitarias de servidor, 2 integraciones HTTP/ILP, 2 CLI, 1 platform y 3 types; `cargo fmt --all -- --check` y `git diff --check` pasan.

## 2026-11-23 — Dockerfile del servidor

Añadidos `Dockerfile` multi-etapa (build `rust:1.85-bookworm`, runtime `debian:bookworm-slim`, usuario sin privilegios `qdb`, volumen `/var/lib/qdb`) y `.dockerignore`. El comando por defecto es `qdb serve --data-dir /var/lib/qdb --http-bind 0.0.0.0:9000`; PostgreSQL Wire e ILP/TCP quedan desactivados salvo que se añadan `--pg-bind`/`--ilp-bind`. No cambia el motor.

Verificación: `docker build -t qdb-rust:dev .` terminó con código 0. Un contenedor con `tests/fixtures/h1` montado en `/var/lib/qdb:ro` respondió `{"status":"ok"}` en `/health` y `GET /exec` devolvió `[[2]]` para `SELECT id FROM sensors WHERE id > 1`. El contenedor se eliminó al terminar. `git diff --check` pasa.

## Próxima tarea

Añadir formatos PostgreSQL binarios para parámetros y resultados de BOOLEAN, enteros y FLOAT/DOUBLE; preservar NULL, endianness de red y metadatos OID. Validar con libpq `PQexecParams`/`PQexecPrepared` solicitando formato binario y añadir recuperación de errores hasta Sync.

## 2026-11-24 — formatos binarios PG Wire y recuperación tras error

Bind acepta formatos text/binary para parámetros BOOL, int2/int4/int8, float4/float8 y texto, valida anchuras y convierte bytes de red a literales SQL seguros. Execute serializa en binary BOOL, enteros, FLOAT/DOUBLE, DATE, TIMESTAMP y texto; RowDescription informa OID, tamaño fijo y formato de cada columna. Los parámetros/resultados NULL conservan longitud `-1`. `PQprepare`/`PQexecPrepared` con int4 binario de entrada e int8 binario de salida devolvió una fila `1` con `PQfformat == 1` en libpq 18.6.

El test de socket combina portal paginado y binary Bind/Execute; las pruebas unitarias cubren endianness, anchuras, tipos y OID. `extended_query_error_recovers_at_sync` inyecta una columna inexistente, comprueba ErrorResponse/ReadyForQuery y ejecuta después una consulta válida en la misma conexión.

Verificación: `tools/check.sh` pasó con 422 pruebas SQL, 13 de storage, 14 unitarias de servidor, 2 integraciones HTTP/ILP, 2 CLI, 1 platform y 3 types. `cargo fmt --all -- --check` y `git diff --check` pasan. libpq 18.6 también devolvió `PGRES_TUPLES_OK` en formato textual y binario. El servidor temporal se detuvo y QuestDB compartido en 127.0.0.1:19011 quedó intacto.

Límites: no se portaron parámetros binarios DATE/TIMESTAMP, ni todos los OID de QuestDB; SQLSTATE y errores aún no tienen paridad completa, y siguen fuera TLS, autenticación y cancelación.

## Próxima tarea

Contrastar con QuestDB 10.1.0 y libpq los metadatos RowDescription y errores extended (SQLSTATE, posición y orden de mensajes) para consultas válidas e inválidas con y sin `Describe`; después ampliar parámetros binarios DATE/TIMESTAMP y tipos de texto menos comunes.

## 2026-11-24 — contrato CRUD de Seawater

Se inspeccionaron `../seawater/AGENTS.md`, `README.md`, `model.sal`, `migrate.sal`, `pgsal/pg.sal` y el ejemplo `examples/blog`. Seawater depende de PostgreSQL Wire extended para parámetros `$n`; usa `CREATE TABLE` en migraciones transaccionales, `bigserial`, `INSERT ... RETURNING`, `UPDATE ... RETURNING`, `DELETE`, `BEGIN/COMMIT`, consultas parametrizadas de `information_schema`, y envoltorios `to_jsonb`/`jsonb_agg`. El servidor Rust actual solo ejecuta SELECT por PostgreSQL Wire; el writer nativo solo añade una fila a tablas QuestDB no-WAL `PARTITION BY NONE` existentes y no implementa DDL, secuencias, UPDATE, DELETE ni transacciones SQL. Por tanto, hoy no puede alojar una aplicación CRUD de Seawater ni sus migraciones; ILP append no cubre ese contrato.

Verificación inicial: `tools/check.sh` pasó con 422 pruebas SQL, 13 storage, 14 unitarias de servidor, 2 integraciones HTTP/ILP, 2 CLI, 1 platform y 3 types. No se modificó `../seawater` ni se ejecutaron sus migraciones/tests contra una base externa.

## Próxima tarea

Diseñar e implementar una primera ruta vertical de CRUD para Seawater con persistencia durable y pruebas de protocolo: empezar por `CREATE TABLE` del subconjunto de columnas generado por `seawater generate scaffold`, `INSERT ... RETURNING` parametrizado y lectura posterior; definir explícitamente cómo se almacenan IDs y defaults. No anunciar compatibilidad CRUD hasta cubrir también `UPDATE`, `DELETE`, transacciones, reinicio y las consultas de introspección/JSON que usa `model.sal`. Mantener el append binario QuestDB separado de cualquier formato aún no verificado.

## 2026-11-24 — DDL/INSERT nativos para Seawater

Se añadió creación atómica de tablas QuestDB nativas vacías, no-WAL y `PARTITION BY NONE`, con timestamp no designado. Escribe `_meta`, `_txn`, `_cv`, `_name`, `_todo_` y archivos iniciales de columnas en una carpeta temporal; sincroniza los archivos y publica el directorio con rename. `qdb-storage` ahora admite append a este formato sin timestamp designado. La apertura propia y una apertura cruzada con QuestDB 10.1.0 confirmaron metadatos, valores y nombres de columnas; la respuesta upstream está en `tests/fixtures/h1_write/oracle/rust_create_crossopen.json`.

PostgreSQL Wire acepta `CREATE TABLE [IF NOT EXISTS]` para un subconjunto tipado (por ejemplo `bigserial`→LONG, `text`→STRING y `timestamptz`→TIMESTAMP), `INSERT` de una fila con parámetros y `RETURNING`, y los CTE de Seawater que convierten el resultado con `to_jsonb`. También interpreta los envoltorios `to_jsonb(t)` y `jsonb_agg` de las lecturas del modelo tipado. Los inserts serializados dentro del proceso asignan a `id` LONG el máximo existente más uno; una columna timestamp cuyo nombre termina en `_at` recibe la hora actual si se omite.

Límites: el formato nativo no almacena defaults, NOT NULL ni claves primarias; la capa SQL no valida esas restricciones de manera general. `bigserial` no es una secuencia QuestDB y solo se emula para `id` omitido. `BEGIN`/`COMMIT` se reconocen pero son no-ops, por lo que el lote de migración de prueba no demuestra atomicidad ni recuperación transaccional. UPDATE/DELETE, `information_schema`, funciones JSONB generales y CRUD completo aún no están implementados.

Verificación: `tools/check.sh` pasó con 422 pruebas SQL, 14 storage, 18 unitarias de servidor, 2 integraciones HTTP/ILP, 2 CLI, 1 platform y 3 types. Incluye protocolo extendido Parse/Bind/Describe/Execute para crear e insertar una vez y comprobar `INSERT 0 1`, el lote de migración limitado, lectura simple/JSON desde el port y apertura cruzada por QuestDB 10.1.0 en una raíz aislada. `cargo fmt --all` y `git diff --check` pasan; la referencia compartida `127.0.0.1:19011` quedó intacta.

## 2026-11-24 — UPDATE/DELETE nativos por PostgreSQL Wire

Se implementó UPDATE y DELETE de una fila mediante `WHERE id = valor` sobre tablas QuestDB nativas no-WAL `PARTITION BY NONE` sin timestamp designado. La operación reconstruye las columnas en una tabla nativa de staging, conserva `_meta`/table ID y `_name`, y publica el nuevo directorio con rename. Los nombres `.qdb-old`/`.qdb-new` permiten que la próxima apertura Rust resuelva cortes entre renames: restaura la tabla anterior si no se publicó la nueva o termina la limpieza si ya se publicó. Las lecturas y escrituras dentro del proceso se serializan durante la publicación. No se crea un formato de filas propio.

PG Wire admite UPDATE parametrizado con `RETURNING *`, incluyendo el CTE `WITH w AS (...) SELECT to_jsonb(w)::text FROM w` de Seawater, y DELETE parametrizado sin retorno. CommandComplete informa `UPDATE n`/`DELETE n`. La regresión extended-query crea e inserta, actualiza `$1/$2`, inserta una segunda fila, la elimina con parámetro y comprueba las respuestas y la fila persistida. Pruebas adicionales cubren recuperación simulada en ambos lados de los renames y que `Describe` no ejecute el UPDATE. `information_schema.columns` emite `column_name` y `data_type` en orden ordinal para la consulta parametrizable de `record.sal`. `psql` 18 verificó los tags y el JSON; QuestDB 10.1.0 reabrió después del UPDATE la fila escrita por Rust (`rust_update_crossopen.json`) y después del DELETE confirmó `count() = 0` (`rust_delete_crossopen.json`).

Límites: predicado limitado a `id = literal/parámetro`, una fila, tabla no-WAL `PARTITION BY NONE` y tipos que el writer puede reconstruir; no implementa UPDATE/DELETE multi-fila ni el catálogo PostgreSQL general; solo se implementó la consulta de columnas de Seawater. La recuperación se comprobó mediante estados de directorio simulados, no con kill -9 en cada barrera. La operación requiere acceso exclusivo: no abrir la misma raíz simultáneamente con QuestDB. `BEGIN`/`COMMIT` siguen siendo no-ops, por lo que aún no se pueden ejecutar migraciones transaccionales de Seawater con atomicidad.

Verificación: `tools/check.sh` pasó con 422 pruebas SQL, 15 storage, 21 unitarias de servidor, 2 integraciones HTTP/ILP, 2 CLI, 1 platform y 3 types; también pasó `cargo clippy --workspace --all-targets -- -D warnings`. El test extended-query de CRUD pasó tras añadir Bind de UPDATE/DELETE. Apertura cruzada contra el binario QuestDB 10.1.0 aislado en `target/qdb-native-crud-crossopen` pasó; el proceso se detuvo y el QuestDB compartido en 127.0.0.1:19011 quedó intacto.

## Próxima tarea

Ampliar las operaciones parametrizadas de UPDATE/DELETE a los filtros y conjuntos de filas que usan las APIs de Seawater; luego reemplazar `BEGIN`/`COMMIT` no-op por una estrategia que haga atómicas las migraciones CREATE/INSERT. Ejecutar el contrato CRUD y migraciones de Seawater (`pgsal`) contra el servidor Rust y ampliar UPDATE/DELETE a los predicados y conjuntos de filas usados por sus APIs antes de declarar CRUD completo.


## 2026-11-24 — transacciones PG por conexión y cierre CRUD básico

Se extendió UPDATE/DELETE a varios registros usando el filtro del ejecutor SQL, incluida la consulta del ejemplo que actualiza todos los registros que cumplen una condición. PostgreSQL Wire mantiene BEGIN entre mensajes de la misma conexión, informa el estado transaccional ReadyForQuery, confirma en COMMIT, descarta en ROLLBACK y bloquea la sesión tras error hasta rollback. El commit copia `db` a staging y publica por renames recuperables; el contenido persistido sigue siendo únicamente archivos nativos QuestDB. Se incorporó DROP TABLE para tablas no-WAL `PARTITION BY NONE`.

Límites actuales: INSERT solo acepta una fila por sentencia, no persiste defaults/NOT NULL/PRIMARY KEY, bigserial solo emula el id, y faltan secuencias, JSONB/subconsultas correlacionadas generales y el catálogo PostgreSQL completo. Las reescrituras de UPDATE/DELETE y DROP se restringen a NONE no-WAL; las transacciones copian toda la raíz db y mantienen un lock global. Por ello el contrato de Seawater sigue parcial. No se declara compatibilidad general de escritura.

Verificación: `tools/check.sh` pasó (422 SQL, 16 storage, 25 tests unitarios de servidor, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types), incluido Clippy. `crud::tests::drop_table_removes_native_table_and_if_exists_is_idempotent` valida borrado nativo e idempotencia de IF EXISTS. Las aperturas cruzadas previas de CREATE/UPDATE/DELETE/transacción se conservan en `tests/fixtures/h1_write/oracle/`; DROP no tiene aún apertura cruzada del oráculo.

Siguiente tarea: implementar INSERT multi-VALUES con validación completa antes de publicar filas y probar `record_demo.sal` en los casos no dependientes de JSONB; luego abordar defaults/constraints o el subconjunto JSONB requerido por `with_many`.


## 2026-11-24 — INSERT multi-VALUES nativo para Seawater

PostgreSQL Wire acepta `INSERT ... VALUES (...), (...)`, con listas de columnas, parámetros ya sustituidos por Bind y `RETURNING` sobre cada fila. El parser recorre paréntesis y comillas para separar tuplas, conserva comas dentro del texto, convierte y valida todas las filas antes de publicar, y asigna IDs consecutivos en una misma sentencia. Para varios valores, combina las filas previas y nuevas y usa la reescritura recuperable de tabla no-WAL sin timestamp designado; así los bytes publicados siguen el formato nativo QuestDB. El wrapper CTE `to_jsonb` devuelve una salida JSON por fila.

`multi_values_insert_validates_then_publishes_native_rows_and_returns_each` cubre dos filas, Unicode/coma, IDs, RETURNING, wrapper JSON y fallo de validación en la segunda tupla sin publicar la primera. El directorio nativo de `tests/fixtures/h1_write/multi_values` lo creó el servidor Rust. Se abrió una copia aislada con QuestDB 10.1.0 del commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`; `/exec` devolvió las dos filas de `multi_values_oracle.json`. El proceso aislado se detuvo; el QuestDB preexistente en 127.0.0.1:19011 siguió intacto.

Límite: el lote multi-VALUES requiere una tabla no-WAL `PARTITION BY NONE`, sin timestamp designado y con tipos reconstruibles por el writer; no se ha probado con símbolos indexados en lote. Defaults, restricciones y catálogo PostgreSQL general siguen impidiendo completar el contrato Seawater.

Verificación de esta unidad: test enfocado, `cargo test -p qdb-server extended_query_creates_native_table_and_inserts_once_with_returning --offline`, `tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check` terminaron con código 0. La suite completa pasó con 422 SQL, 16 storage, 27 unitarias de servidor, 2 integraciones HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy pasó. El test de protocolo también comprueba que Execute con límite de filas informa `INSERT 0 2` sin suspender una sentencia que no devuelve tuplas.

Siguiente tarea: incorporar defaults de columnas de forma compatible sin inventar metadatos ajenos al formato QuestDB, y ampliar el subconjunto de consultas JSON/correlacionadas necesario para `with_many`; mantener los límites explícitos para lo que no pueda representarse en archivos nativos QuestDB.


## 2026-11-24 — consultas JSON del ejemplo Record

Se añadieron adaptadores PostgreSQL Wire para las formas concretas que genera Seawater: `jsonb_agg(x.col)` para `Query.pluck`, `jsonb_agg(t)` sobre `SELECT t.*` para `Query.all`, y `with_many` como una agregación correlacionada de hijos por `t.id` dentro de `Query.first`/`Query.all`. El normalizador de consultas convierte identificadores SQL entrecomillados de Seawater al subconjunto ASCII del parser existente, respeta cadenas literales y admite `t.*`. Los JSON de asociaciones se ensamblan desde filas nativas, sin añadir archivos de formato auxiliar.

Pruebas `seawater_pluck_wrapper_returns_a_json_array_of_values` y `seawater_with_many_wrapper_embeds_matching_children_as_json` cubren SQL con la forma exacta del builder, Unicode, comas, listas vacías, dos hijos y la consulta `first` con relación. El intento de ejecutar el SQL `with_many` idéntico en QuestDB 10.1.0 por `/exec` obtuvo HTTP 400; por ello esta ruta se presenta como emulación de la interfaz PostgreSQL de Seawater, no como función SQL upstream compatible ni como paridad general JSONB. La tabla base sigue almacenada en archivos nativos QuestDB.

Verificación local: pruebas de pluck, with_many, multi-VALUES y protocolo extended-query pasan. `tools/check.sh` y `git diff --check` terminaron con código 0: 422 SQL, 16 storage, 29 unitarias de servidor, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy pasó.

Siguiente tarea: ejecutar un contrato Rust integrado que reproduzca las operaciones CRUD de `record_demo.sal` y cerrar discrepancias concretas restantes; después abordar defaults/restricciones sin crear un formato de persistencia ajeno a QuestDB.


## 2026-11-24 — contrato SQL integrado de `record_demo.sal`

El test `seawater_record_demo_crud_contract_runs_on_native_tables` recorre en una sola regresión SQL las operaciones principales del ejemplo: CREATE, INSERT CTE `WITH w` de Record con columnas entrecomilladas, find/save, INSERT de comentarios multi-VALUES, asociaciones `has_many`/`belongs_to`, count, pluck, `with_many(...).first`, página con `LIMIT n OFFSET m`, `update_all`, BEGIN/DELETE/ROLLBACK en una conexión Session, destroy, `DELETE FROM tabla` sin WHERE y DROP. Se implementó este último DELETE sin filtro sobre todas las filas mediante reescritura nativa recuperable. El normalizador del adaptador Seawater convierte el `LIMIT/OFFSET` del builder al rango LIMIT soportado por el ejecutor.

La regresión encontró también que el almacenamiento no aceptaba NULL para BOOLEAN/BYTE/SHORT/CHAR, aunque QuestDB representa esos valores con el mismo sentinel que false/cero. Se añadieron encoders nativos para esos sentinels y se extendió CREATE al tipo CHAR; `appends_native_null_sentinels_for_supported_fixed_width_types` comprueba apertura del resultado. `Record.save` usa `WITH w AS (INSERT...)`, que ahora se distingue del CTE de UPDATE con el mismo alias.

Límite: esto ejecuta el contrato SQL directamente contra el servidor CRUD Rust, pero no lanza el compilador/cliente Seawater ni cubre sus validaciones de modelo. Defaults, NOT NULL, PRIMARY KEY y secuencias no se persisten en el formato de tabla nativo; JSON y subconsultas fuera de las formas indicadas siguen sin soporte general. Toda la persistencia del test es nativa QuestDB.

Verificación: el contrato integrado, la prueba PG Wire extended con CTE `WITH w` parametrizado, `cargo fmt --all -- --check`, `tools/check.sh` y `git diff --check` terminaron con código 0. Suite: 422 SQL, 17 storage, 31 unitarias de servidor, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy pasó.

Siguiente tarea: portar o acotar el subconjunto restante de introspección y errores PostgreSQL que consume `record.sal`, y decidir con evidencia qué defaults pueden emularse sin metadatos ajenos al formato QuestDB.


## 2026-11-24 — catálogo parametrizado y relación `with_one`

Se verificó por PostgreSQL extended-query el SQL real de `db_schema`: `information_schema.columns` filtrado con `table_schema = current_schema()` y `table_name = $1`, con Describe/Bind/Execute. `RowDescription`/`DataRow` devolvieron `id → bigint` y CommandComplete informó las cuatro columnas de `posts`.

También se emuló la forma de `Query.with_one`: subconsulta de `to_jsonb(p)` que asocia `p.id` con la clave foránea de `t`, incorporada como objeto JSON dentro de `Query.first`/`Query.all`; la FK sin padre se serializa como JSON `null`. `seawater_with_one_wrapper_embeds_parent_or_json_null` cubre ambos casos. Es una adaptación de la interfaz PG de Seawater, no soporte JSONB general ni una nueva estructura de persistencia.

Verificación: test de protocolo extended-query, `seawater_with_one_wrapper_embeds_parent_or_json_null`, `cargo fmt --all -- --check`, `tools/check.sh` y `git diff --check` terminaron con código 0. Suite completa: 422 SQL, 17 storage, 32 unitarias de servidor, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy pasó.

Siguiente tarea: revisar coerciones de parámetros y comandos SQL que faltan en `record.sal` (paginación, `find_by`, validación de unicidad) y ampliar el contrato integrado solo cuando la ruta sea reproducible.


## 2026-11-24 — comprobación de unicidad de Seawater

Se añadió un adaptador acotado para `SELECT 1 FROM <tabla> ...`, la forma que `model.sal` usa al validar unicidad y buscar por `id`. Ejecuta el mismo filtro y límite sobre las filas nativas, y emite una columna PostgreSQL `INT` llamada `1` con el valor constante por coincidencia. La prueba `seawater_uniqueness_select_one_returns_one_for_each_match` cubre duplicado existente, exclusión del registro editado y ausencia de duplicado.

El oráculo QuestDB 10.1.0, commit `e11c837f8a169b533540bd6fa57ef3d520b68ad9`, respondió a `SELECT 1 FROM sensors WHERE id > 1 LIMIT 2` con columna `1` de tipo `INT` y una fila; la fixture solo tiene una fila que cumple. El adaptador conserva ese resultado observable sin ampliar el parser SQL general. No se añadieron formatos de persistencia: los datos de la regresión se escriben y leen en archivos nativos QuestDB.

Verificación: regresión focalizada, `tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check` terminaron con código 0. Suite completa: 422 SQL, 17 storage, 33 unitarias de servidor, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy pasó.

Siguiente tarea: comprobar por el cliente real de Seawater si queda alguna coerción de parámetros o comando CRUD básico sin cubrir; en particular, decidir cómo manejar `DEFAULT VALUES` y restricciones cuando no deben guardarse metadatos fuera del formato de tabla QuestDB.


## 2026-11-24 — unicidad parametrizada por PostgreSQL Wire

Se amplió `extended_query_creates_native_table_and_inserts_once_with_returning` con Parse/Bind/Describe/Execute para el SQL de `model.sal`: `SELECT 1 FROM posts WHERE title = $1 AND id <> $2 LIMIT 1`. El caso de un registro excluyéndose a sí mismo entrega cero filas (`SELECT 0`); después se inserta una segunda fila con el mismo título y el mismo plan preparado entrega la columna `1`, valor `1`, y `SELECT 1`. Así se comprueban sustitución de los dos parámetros, filtro, límite y resultado por el protocolo usado por Seawater.

La tabla se crea, muta y vuelve a abrir con los ficheros nativos QuestDB que usa el writer Rust; no se ejecutó ni modificó el repositorio hermano de Seawater.

Verificación: prueba focused de extended-query, `tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check` terminaron con código 0. Suite completa: 422 SQL, 17 storage, 33 unitarias de servidor, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy pasó.

En la misma prueba PG Wire se añadió `Record.find` con Bind: `SELECT to_jsonb(t)::text FROM (SELECT * FROM posts WHERE id = $1) t LIMIT 1` devuelve JSON con el registro actualizado y `SELECT 1`. Esto cubre ahora las consultas parametrizadas principales de lectura de Record junto a la validación de unicidad; se verificó la prueba focalizada y se volvió a pasar la suite completa con el mismo resultado.


## 2026-11-24 — `DEFAULT VALUES` y JSON temporal en CRUD

La prueba de contrato detectó que el parser de INSERT no reconocía `DEFAULT VALUES` porque buscaba primero `VALUES` dentro de esa cláusula. Ahora reconoce `DEFAULT VALUES` antes de parsear tuplas, lo que permite la ruta que `Record.save` genera cuando el registro no tiene atributos. `seawater_record_default_values_use_native_id_boolean_and_timestamp_columns` crea una fila con id asignado, BOOLEAN false visible y timestamp `now()`; esos valores se materializan solo como columnas/datos nativos, sin persistir definiciones DEFAULT fuera de `_meta` QuestDB.

La misma prueba reveló JSON inválido en `RETURNING`: DATE/TIMESTAMP se emitían sin comillas. `row_json` ahora serializa ambos tipos como cadenas JSON. El BOOLEAN nulo se normaliza a false, el valor que expone QuestDB al leer su sentinel nativo; esa limitación inherente impide distinguir false de NULL en este tipo.

Verificación: pruebas focalizadas para `DEFAULT VALUES` y el contrato `record_demo`, `tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check` pasaron. Suite completa: 422 SQL, 17 storage, 34 unitarias de servidor, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy pasó.


## 2026-11-24 — lecturas parametrizadas `find_by` y `where`

El test PG Wire extended-query ahora prepara las dos formas de consulta que `model.sal` usa para `Record.find_by` y `model_where`: `to_jsonb` sobre una fila filtrada por `$1`, y `jsonb_agg` sobre la misma selección. Ambas reciben el valor mediante Bind y devuelven JSON con la fila esperada; `where` también devuelve `[]` cuando no encuentra coincidencias. No se interpolan parámetros del test manualmente ni se añade formato de persistencia.

Verificación: `extended_query_creates_native_table_and_inserts_once_with_returning`, `tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check` terminaron con código 0. Suite completa: 422 SQL, 17 storage, 34 unitarias de servidor, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy pasó.

Siguiente tarea: revisar el resto de `model.sal` y `record.sal` contra el contrato del servidor, especialmente errores/SQLSTATE y conversiones de valores CRUD; conservar los límites de defaults y restricciones que no caben en metadatos nativos.


## 2026-11-24 — NULL y cadena vacía por PostgreSQL Bind

Se añadió al test PG Wire extended-query un INSERT parametrizado de la forma que genera `Record.save`, con dos valores distintos: el parámetro numérico viaja con longitud `-1` (SQL NULL) y el parámetro de texto con longitud `0` (cadena vacía). `RETURNING` devuelve `amount: null` y `note: ""`; la tabla y las columnas se crean/escriben en formato nativo QuestDB. Esto valida el comportamiento descrito por `rec_param` en `record.sal` sin convertir los valores del cliente a mano.

Verificación: prueba focused `extended_query_creates_native_table_and_inserts_once_with_returning`, `tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check` pasaron. Suite completa: 422 SQL, 17 storage, 34 unitarias de servidor, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy pasó.


## 2026-11-24 — SQLSTATE de errores PostgreSQL Wire

El código de QuestDB 10.1.0 en `PGPipelineEntry.outError` (`reference/questdb/core/src/main/java/io/questdb/cutlass/pgwire/PGPipelineEntry.java`) envía SQLSTATE `00000` para errores SQL normales; reserva `0A000` para planes obsoletos. La conexión Rust no tiene revalidación de planes, así que `send_error` ahora reproduce `00000` en su ErrorResponse genérico, en lugar del `42601` fijo que asignaba incorrectamente a errores de cualquier tipo. `extended_query_error_recovers_at_sync` verifica el campo `C00000` y la recuperación de la conexión hasta Sync.

Límite: los mensajes y posiciones de error no tienen aún paridad completa, y no hay un camino de stale-plan `0A000`.

Verificación: prueba focalizada, `tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check` pasaron. Suite completa: 422 SQL, 17 storage, 34 unitarias de servidor, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy pasó.


## 2026-11-24 — conservar IDs `bigserial` tras vaciar la tabla

La reescritura nativa de filas (DELETE/UPDATE y transacciones) reconstruía `_txn` desde cero; al borrar la última fila, `bigserial` volvía a 1. Ahora la publicación conserva un `_txn` monotónico dentro del formato QuestDB, y el generador usa ese valor como piso si no quedan filas. La regresión `generated_bigserial_id_is_not_reused_after_deleting_the_last_row` confirma que el ID no se reutiliza; la emulación admite saltos y no pretende ser una secuencia PostgreSQL completa. No se crean ficheros auxiliares ni se persiste fuera del formato nativo QuestDB.

Verificación: `cargo test -p qdb-server generated_bigserial_id_is_not_reused_after_deleting_the_last_row`, `cargo test -p qdb-storage` y `tools/check.sh` pasaron; suite completa: 422 SQL, 17 storage, 35 unitarias de servidor, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types.


## 2026-11-24 — estado abortado y cierre de transacciones por sesión

Se reforzó `Session::discard_transaction`: siempre limpia el estado y libera el lock aun si falla la eliminación del staging. Las regresiones `failed_transaction_requires_rollback_and_releases_session_state` y `dropping_session_discards_uncommitted_native_snapshot_and_releases_lock` verifican respectivamente el estado abortado (rechaza comandos y COMMIT, revierte al hacer rollback, permite una transacción nueva) y el rollback implícito al cerrar una sesión. Los cambios confirmados se siguen publicando mediante rename recuperable de una raíz `db` que contiene exclusivamente tablas/ficheros nativos QuestDB.

Verificación: ambas pruebas focalizadas, `tools/check.sh`, `cargo fmt --all` y `git diff --check`. Límite: no hay aislamiento frente a un proceso externo QuestDB que escriba la misma raíz.


## 2026-11-24 — aislamiento de lecturas durante una transacción

`concurrent_reader_waits_for_commit_and_never_reads_uncommitted_rows` abre una transacción que inserta una fila y lanza una lectura desde otro hilo. La lectura queda bloqueada durante el snapshot no confirmado y, después de COMMIT, obtiene el valor publicado. Esto verifica aislamiento entre sesiones del mismo proceso servidor; el lock actual abarca todo el directorio de datos y serializa también lectores no relacionados. No se modifica el formato persistente: COMMIT publica la raíz `db` con tablas nativas QuestDB.

Verificación: prueba focalizada, `tools/check.sh`, `cargo fmt --all` y `git diff --check`.


## 2026-11-24 — recuperación de COMMIT con snapshots nativos

Se amplió `database_publish_recovery_restores_old_or_finishes_commit` para simular tres interrupciones de publicación con tablas nativas reales: snapshot nuevo todavía sin publicar (se descarta y queda intacto el original), directorio original renombrado pero snapshot nuevo no publicado (se restaura el original), y snapshot nuevo publicado con el anterior aún presente (se conserva el nuevo y se elimina el anterior). La tabla de staging contiene una fila adicional y la prueba verifica los datos después de cada recuperación, no solo la existencia de directorios vacíos.

Verificación: prueba focalizada, `tools/check.sh`, `cargo fmt --all` y `git diff --check`. Estos casos validan recuperación local del rename; no simulan pérdida física de energía ni fallos del sistema de archivos.


## 2026-11-25 — devolver `RETURNING` en lotes transaccionales

`execute_transaction_batch` ahora conserva el resultado de la última sentencia ejecutada y lo devuelve tras publicar el snapshot; antes lo descartaba y respondía vacío aunque el último `INSERT` tuviera `RETURNING`. `committed_transaction_batch_returns_rows_from_last_returning_statement` cubre `BEGIN; CREATE TABLE; INSERT ... RETURNING; COMMIT`, verifica columnas/valores devueltos y vuelve a abrir la tabla nativa confirmada.

Verificación: prueba focalizada, `tools/check.sh`, `cargo fmt --all` y `git diff --check`. Los lotes con ROLLBACK siguen descartando el staging y devuelven resultado vacío.


## 2026-11-27 — serialización transaccional entre writers Rust

Se añadió `qdb_storage::DatabaseLock`, un lock compartido/exclusivo del sistema operativo sobre el propio directorio de datos, sin crear un lockfile. PostgreSQL Wire lo mantiene desde BEGIN hasta COMMIT/ROLLBACK y lo usa en operaciones de escritura; las lecturas y Describe usan lock compartido. ILP toma el mismo lock exclusivo antes de resolver la tabla y hacer append, por lo que no puede escribir a la vez que una publicación transaccional de PG. `database_lock_serializes_handles_without_creating_a_lock_file` comprueba exclusión/release y ausencia de sidecar; las pruebas PG concurrente e ILP siguen pasando.

Verificación: pruebas focalizadas de lock, transacción y ILP; `tools/check.sh`, `cargo fmt --all` y `git diff --check`. Límite: el lock coordina procesos que usan este writer Rust, no un servidor QuestDB externo que acceda directamente a la misma raíz.


## 2026-11-27 — limpieza de snapshots de transacción abandonados

La recuperación del servidor, ejecutada bajo el lock exclusivo de la raíz, elimina directorios `.qdb-rust-txn-stage-*` que quedaron tras un cierre abrupto. Estos directorios contienen copias de tablas nativas y no participan en el commit; su limpieza evita acumular snapshots huérfanos. `recovery_removes_abandoned_native_transaction_snapshot` copia una base nativa al nombre de staging y comprueba que la siguiente consulta la elimina mientras conserva intacta la tabla confirmada. ILP invoca la misma recuperación antes de resolver una tabla para append.

Verificación: regresiones focalizadas de recuperación e ILP, `tools/check.sh`, `cargo fmt --all` y `git diff --check`. La limpieza cubre snapshots de transacción abandonados reconocidos por el prefijo del servidor; no borra directorios ajenos.


## 2026-11-27 — defaults persistentes en catálogo QuestDB nativo

`CREATE TABLE` conserva defaults escalares soportados (literales, `NULL` y `now()`/`CURRENT_TIMESTAMP`) en `_qdb_rust_defaults`, una tabla auxiliar escrita con el formato nativo de QuestDB. Las sentencias con defaults construyen y publican juntas la tabla de usuario y el catálogo mediante snapshot/rename; los lotes de migración ya publicaban ambos en la misma transacción. INSERT aplica el default solo si la columna se omitió, conserva NULL explícito y vuelve a leer la definición nativa tras COMMIT/reapertura. DROP elimina la tabla y sus entradas del catálogo de forma atómica. `native_schema_defaults_survive_commit_and_explicit_null_bypasses_default` verifica persistencia, omisión, NULL explícito y recreación sin defaults obsoletos.

Límites: el catálogo `_qdb_rust_defaults` es visible como una tabla QuestDB normal; solo se soportan expresiones escalares que el evaluador literal actual entiende, no defaults SQL generales ni secuencias. En ese momento NOT NULL y PRIMARY KEY aún no estaban validados; la siguiente entrada cierra ese caso.

Verificación: prueba focalizada, `tools/check.sh`, `cargo fmt --all` y `git diff --check`.


## 2026-11-27 — validar NOT NULL y PRIMARY KEY nativos

El catálogo QuestDB `_qdb_rust_defaults` ahora conserva flags de NOT NULL y PRIMARY KEY junto a defaults. Se admiten claves primarias de una sola columna declaradas inline o en una cláusula de tabla; las claves compuestas se rechazan. INSERT valida la fila final (incluidos defaults y multi-VALUES) contra datos existentes y entre las filas nuevas antes de escribir. UPDATE valida el conjunto completo antes de `replace_table_rows`, por lo que una violación deja intacta la tabla. DROP limpia el catálogo de forma atómica. El upgrade del catálogo anterior de tres columnas preserva sus expresiones y añade flags nativos falsos. Las regresiones `native_not_null_and_primary_key_constraints_validate_before_publish` y `schema_catalog_upgrade_preserves_existing_native_defaults` cubren fallos, no publicación y migración del catálogo.

Límites: solo PRIMARY KEY de una columna y NOT NULL; `UNIQUE` separado, claves compuestas/FK y nombres/SQLSTATE de error PostgreSQL aún no están cubiertos. Toda regla persiste como filas de una tabla QuestDB nativa, visible para herramientas QuestDB.

Verificación: pruebas focalizadas, `tools/check.sh`, `cargo fmt --all` y `git diff --check`.

## 2026-11-27 — restricción UNIQUE individual para CRUD

`CREATE TABLE` ya no acepta `UNIQUE` como cláusula sin efecto: conserva la regla en la tabla QuestDB nativa `_qdb_rust_defaults` y valida duplicados en INSERT (incluido multi-VALUES) y UPDATE antes de publicar. Se soportan declaraciones inline y `CONSTRAINT nombre UNIQUE (columna)`; las columnas UNIQUE permiten varios NULL. Las claves PRIMARY KEY también se marcan únicas. El catálogo evolucionó de cinco a seis columnas; la migración preserva defaults y flags NOT NULL/PRIMARY KEY existentes. Las pruebas `native_unique_constraint_validates_inserts_and_updates_but_allows_nulls` y `schema_catalog_upgrade_from_five_columns_preserves_constraints` verifican rechazos atómicos, NULL y migración; `schema_catalog_upgrade_preserves_existing_native_defaults` mantiene cobertura de la versión antigua de tres columnas.

Verificación: `cargo test -p qdb-server native_unique_constraint_validates_inserts_and_updates_but_allows_nulls`, `cargo test -p qdb-server schema_catalog_upgrade_from_five_columns_preserves_constraints`, `tools/check.sh`, `cargo fmt --all` y `git diff --check`. Suite: 45 pruebas de servidor, 422 SQL, 18 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy pasó.

Límites: constraints UNIQUE compuestas, claves foráneas e índices SQL siguen sin soporte; `_qdb_rust_defaults` es visible como tabla QuestDB nativa. Próxima tarea: auditar conversiones de parámetros textuales PostgreSQL por OID que usa el CRUD de Seawater y añadir casos de borde con evidencia de QuestDB 10.1.0.

## 2026-11-27 — abortar transacciones ante errores de Bind

PostgreSQL Wire ahora marca la sesión transaccional como abortada si falla Bind, Describe o Execute antes de completar el ciclo extendido. Antes, un Bind inválido se notificaba y se ignoraba hasta Sync, pero ReadyForQuery seguía indicando `T`; el cliente podía emitir comandos posteriores dentro de una transacción que ya había fallado. `invalid_bind_aborts_open_transaction_until_rollback` verifica Parse/Bind con parámetro entero inválido, estado `E` tras Sync, rechazo de una consulta simple posterior y recuperación a `I` solo con ROLLBACK. También amplié de 2 a 30 segundos el plazo de la regresión de aislamiento del lector: el lock global puede serializar pruebas/handles independientes bajo carga, sin cambiar el límite de 100 ms que comprueba que no se vean filas no confirmadas.

Verificación: `cargo test -p qdb-server invalid_bind_aborts_open_transaction_until_rollback`, `cargo test -p qdb-server concurrent_reader_waits_for_commit_and_never_reads_uncommitted_rows`, `tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check`. Suite completa: 46 pruebas de servidor, 422 SQL, 18 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy pasó.

Límite: esto cierra el estado abortado para errores del ciclo extendido; SQLSTATE y mensajes siguen la emulación descrita en compatibilidad. Próxima tarea: probar COMMIT/ROLLBACK CRUD extendido a través de un cliente libpq real y completar los fallos de transacción que dependen de errores de protocolos Parse/Close, sin afirmar paridad total Seawater.

## 2026-11-27 — claves foráneas individuales en CRUD transaccional

El DDL PostgreSQL Wire admite `REFERENCES tabla(columna)` y `FOREIGN KEY (columna) REFERENCES ...`, incluso restricciones nombradas y referencias a la propia tabla. La columna destino debe ser UNIQUE o PRIMARY KEY de una columna y del mismo tipo QuestDB; si se omite el destino, se resuelve la PRIMARY KEY individual. INSERT/UPDATE validan que los valores no NULL tengan padre; UPDATE/DELETE del padre fallan si dejan una referencia colgante; DROP del padre falla mientras haya tablas que lo referencien. El catálogo QuestDB nativo `_qdb_rust_defaults` añade `reference` como séptima columna. La migración 6→7 conserva defaults/NOT NULL/PK/UNIQUE. `native_foreign_key_validates_mutations_and_blocks_orphaning_transactions` prueba el flujo, NULL, autorreferencia, operaciones dentro de Session, rollback tras fallo y creación de padre/hija confirmada en una transacción.

Verificación: regresión focalizada, `tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check`. Suite: 48 pruebas de servidor, 422 SQL, 18 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy pasó.

Límites: claves compuestas, acciones `ON DELETE/UPDATE CASCADE` y `ALTER TABLE ... ADD CONSTRAINT` no están implementados. La próxima unidad será soportar el ciclo de claves foráneas de Seawater a través de PG Wire extended-query con Bind y `RETURNING`, y verificar que las restricciones se aplican sin perder atomicidad al fallar una sentencia.

## 2026-11-27 — FK transaccional por extended-query PG Wire

`extended_query_foreign_key_failure_aborts_and_valid_insert_commits` cubre el recorrido del cliente preparado: Parse/Bind con OID int8, Describe/Execute de `INSERT ... RETURNING`, y Sync. Un Bind que apunta a un padre ausente devuelve ErrorResponse, deja ReadyForQuery en `E`, y ROLLBACK descarta la fila. Una transacción nueva enlaza un padre existente, devuelve la inserción y la confirma; al reabrir las tablas QuestDB nativas queda exactamente esa fila.

Verificación: prueba focalizada, `tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check`. Suite completa: 49 pruebas de servidor, 422 SQL, 18 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy pasó. Esta prueba respalda la restricción individual descrita arriba; no acredita la cobertura completa de PostgreSQL Wire ni del CRUD de Seawater. Próxima tarea: portar `ALTER TABLE ... ADD COLUMN` con publicación atómica de datos y catálogo nativo, necesario para migraciones incrementales.

## 2026-11-28 — ALTER ADD COLUMN transaccional y apertura cruzada

`ALTER TABLE ... ADD [COLUMN] [IF NOT EXISTS]` añade una columna con tipo, default escalar y restricciones inline soportadas. Los valores para filas existentes se materializan antes de publicar; una columna NOT NULL sin default sobre una tabla poblada y cualquier violación UNIQUE/PRIMARY KEY/FOREIGN KEY fallan sin cambiar la tabla. El rewrite conserva el table id nativo, y tabla/catálogo se publican juntos mediante staging recuperable. `Session` incluye ALTER en COMMIT/ROLLBACK. Las regresiones `alter_add_column_rewrites_native_rows_and_publishes_schema_atomically` y `native_schema_rewrite_adds_a_column_and_preserves_table_identity` cubren esas rutas.

Verificación: `tools/check.sh` (50 servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform, 3 types y Clippy); `cargo fmt --all -- --check`; `git diff --check`. También se creó una tabla con Rust, se alteró dentro de una sesión PG Wire, se insertó una segunda fila y se abrió una copia aislada con el binario QuestDB 10.1.0 fijado en `e11c837f8a169b533540bd6fa57ef3d520b68ad9`: `/exec` devolvió columnas `id LONG`, `label STRING`, `active BOOLEAN` y las filas `(1, before, false)`, `(2, after, false)`.

Límites en esta entrada: ADD admitía una sola columna; `ALTER ... ADD CONSTRAINT` se implementa en la entrada siguiente. Siguen pendientes DROP/RENAME COLUMN y defaults SQL generales. Reescribir tablas con tipos que el writer no reconstruye se rechaza; la transacción sigue siendo snapshot/rename de `db`, no WAL nativo. Próximo paso: contrastar el DDL incremental y el ciclo de restricciones que realmente emiten las migraciones de Seawater, y cubrirlo con aperturas cruzadas antes de ampliar la compatibilidad declarada.

## 2026-11-28 — ALTER ADD CONSTRAINT transaccional

`ALTER TABLE ... ADD CONSTRAINT` ahora incorpora PRIMARY KEY, UNIQUE o FOREIGN KEY sobre una columna existente. Antes de publicar, comprueba todas las filas actuales: PK rechaza NULL/duplicados, UNIQUE rechaza duplicados y FK requiere padres existentes y un destino UNIQUE/PK compatible. La publicación reescribe `_qdb_rust_defaults` dentro del snapshot nativo, conserva defaults y constraints anteriores, y participa en COMMIT/ROLLBACK. `alter_add_constraint_validates_existing_rows_and_is_transactional` cubre cada tipo, un ALTER rechazado por datos previos, rollback, commit, defaults conservados y aplicación posterior de las reglas; también comprueba que se rechazan PK compuestas, FK duplicadas en una columna y cláusulas DEFERRABLE no implementadas.

Verificación: regresión focalizada y `tools/check.sh` (51 servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform, 3 types; Clippy incluido), además de `cargo fmt --all` y `git diff --check`.

Verificación cruzada: QuestDB 10.1.0 abrió una copia aislada de la base generada por PG Wire después de `ALTER ... ADD CONSTRAINT`. Su `/exec` leyó padres, hijos, labels y `_qdb_rust_defaults`, con `parents.id` PK, `children.parent_id → parents.id`, `labels.value` UNIQUE y su default persistidos en la tabla nativa.

Límites en la entrada: el catálogo aún no guarda nombres de constraints, por lo que no se soporta `DROP CONSTRAINT`; PK/UNIQUE/FK siguen limitadas a una columna, sin CASCADE. La entrada siguiente contrasta el CRUD de los ejemplos Seawater observados.

## 2026-11-28 — contrato PostgreSQL Wire de Model de Seawater

Contrasté la migración del ejemplo Blog (`CREATE TABLE posts` / `DROP TABLE`) y las consultas que construye `model.sal` con el servidor. La regresión extended-query existente ahora usa los alias CTE exactos `ins` y `upd` para `model_create`/`model_update`, con Bind y `RETURNING`; en la misma conexión comprueba búsquedas JSON, existencia `SELECT 1`, DELETE parametrizado y COMMIT. La suite de CRUD cubre además CREATE/DROP de la migración, operaciones de `record.sal`, defaults, actualización/borrado multi-fila, asociaciones y rollback. El recorrido escribe únicamente tablas nativas QuestDB, incluido el catálogo auxiliar nativo de defaults/restricciones.

Verificación: `cargo test -p qdb-server extended_query_creates_native_table_and_inserts_once_with_returning`, `tools/check.sh` (51 servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform, 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. La apertura cruzada anterior confirma que QuestDB 10.1.0 lee las tablas y el catálogo escritos por las operaciones de CRUD/ALTER.

Alcance alcanzado: migración y CRUD transaccional de los ejemplos `record`/`Model` observados, sobre archivos nativos QuestDB, con las operaciones y restricciones individuales descritas arriba. Esto no declara compatibilidad general con SeaWater ni completa el motor PostgreSQL: JSONB/subconsultas arbitrarias, catálogo general, secuencias PostgreSQL completas, restricciones compuestas/CASCADE y operaciones de esquema restantes siguen fuera del contrato verificado. Siguiente unidad general del port: persistir nombres de constraints y cubrir `DROP CONSTRAINT` atómico.

## 2026-11-28 — DROP CONSTRAINT transaccional

El catálogo nativo `_qdb_rust_defaults` persiste ahora nombres de PRIMARY KEY, UNIQUE y FOREIGN KEY en su metadato existente, con lectura retrocompatible del formato anterior. CREATE TABLE admite nombres inline y de tabla; para restricciones sin nombre se generan los nombres PostgreSQL habituales. `ALTER TABLE ... DROP CONSTRAINT [IF EXISTS]` quita solo la regla indicada y publica el catálogo en el snapshot recuperable. Al quitar PK se elimina el NOT NULL implícito, pero se conserva un NOT NULL explícito; al quitar la última clave UNIQUE/PK se rechaza si hay FK que dependen de ella. `alter_drop_constraint_removes_named_rules_atomically` cubre CREATE con restricciones nombradas, fallos por dependencias, rollback/commit, eliminación FK/UNIQUE/PK e inserciones posteriores.

Verificación: `tools/check.sh` (Clippy y suite completa), `cargo fmt --all -- --check`, `git diff --check` y repetición focalizada de la integración ILP. La prueba ILP falló una vez durante la ejecución anterior sin stderr capturado y pasó en las dos ejecuciones posteriores; el test ahora incluye el stderr del servidor en ese fallo para facilitar diagnóstico.

Límites: constraints individuales de una columna; sin restricciones compuestas, CASCADE ni semántica de nombres entrecomillados sensible a mayúsculas. Los metadatos son una codificación privada en una columna STRING de una tabla QuestDB nativa; no se declara escritura compatible con QuestDB.

## 2026-11-28 — ciclo DDL de constraints por PostgreSQL Wire

La regresión `simple_query_transaction_spans_commands_and_publishes_on_commit` también ejercita `ALTER TABLE ... DROP CONSTRAINT` por la conexión PostgreSQL Wire: después de ROLLBACK, repetir la clave UNIQUE sigue fallando; después de COMMIT, INSERT multi-VALUES con duplicados se confirma. La prueba comprueba ReadyForQuery en estado `T` mientras la transacción está abierta y `I` después de COMMIT/ROLLBACK. Así queda cubierto el ciclo CRUD transaccional tanto en `Session` como en el protocolo usado por Seawater.

Verificación: test focalizado, `tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check`. El contrato sigue limitado a constraints individuales y archivos nativos QuestDB no-WAL.

## 2026-11-28 — acciones FK ON DELETE/UPDATE CASCADE

CREATE TABLE inline/table-level y `ALTER TABLE ... ADD CONSTRAINT` aceptan `ON DELETE CASCADE` y `ON UPDATE CASCADE`; las acciones se guardan en el metadato privado versión 3 de la STRING del catálogo QuestDB nativo, manteniendo lectura de versiones anteriores. DELETE elimina descendientes y UPDATE propaga la nueva clave por niveles. Cada mutación con cascadas aplica todos los cambios en una copia staging y valida el conjunto final antes de publicar, así que una restricción no-CASCADE en cualquier nivel o un error de validación no deja cambios parciales. DROP CONSTRAINT limpia también las acciones guardadas.

`foreign_key_cascade_actions_apply_recursively_and_rollback_atomically` cubre CREATE y ALTER, UPDATE en dos niveles, DELETE en varios niveles, FK restrictivo que aborta sin cambios parciales, rollback y eliminación de la regla CASCADE. La integración PG Wire confirma que ROLLBACK restaura los descendientes y COMMIT conserva el borrado cascaded.

Verificación: prueba focalizada, integración PostgreSQL Wire, `tools/check.sh` (53 servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`.

Límites: solo FK individuales; las acciones explícitas RESTRICT, SET NULL y SET DEFAULT se rechazan. No hay tope por cantidad de filas; una transición repetida por la misma FK con filas aún coincidentes se detecta como ciclo/conflicto y aborta antes de publicar. La escritura sigue siendo sobre archivos nativos no-WAL y no se afirma compatibilidad de escritura con QuestDB.

## 2026-11-28 — retirar el tope fijo de filas en CASCADE

Retiré el guard de 100.000 filas. La protección ahora identifica transiciones por tabla/columna de ambos lados y valores exactos (incluidos los bits de FLOAT/DOUBLE); si una FK vuelve a recorrer la misma transición y todavía encuentra filas, se trata como ciclo/conflicto y la operación staging se descarta. Esto mantiene el rechazo seguro de cascadas que no progresan sin limitar una cascada válida por su cardinalidad.

`cascade_propagates_more_than_one_hundred_thousand_rows` verifica la propagación de 100.001 filas; la regresión recursiva sigue cubriendo rollback y no publicación ante restricciones. Verificación: pruebas CASCADE focalizadas, `tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check`.


## 2026-11-28 — claves y FK compuestas

CREATE TABLE y ALTER TABLE ADD CONSTRAINT aceptan PRIMARY KEY, UNIQUE y FOREIGN KEY de varias columnas. Las FK validan la tupla completa con semántica MATCH SIMPLE (si algún componente es NULL, no se exige padre), y apuntan a una PK/UNIQUE compuesta compatible por posición y tipo. Las acciones CASCADE propagan o eliminan filas solo cuando coincide la tupla completa; DROP CONSTRAINT retira todos los miembros de la regla. El test `composite_foreign_keys_validate_tuples_and_cascade_as_a_unit` cubre solapamiento parcial de componentes, rechazo de tuplas inexistentes, UPDATE/DELETE CASCADE, ALTER y DROP; también confirma rollback de una cascada compuesta y de una inserción inválida dentro de una Session.

Verificación: regresión focalizada, `tools/check.sh` (55 servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. El catálogo sigue siendo privado y nativo QuestDB; esto no declara compatibilidad de escritura con QuestDB ni soporta acciones FK distintas de CASCADE.


## 2026-11-28 — recuperación transaccional del protocolo extendido

Los errores al decodificar Parse ahora marcan la transacción PostgreSQL como abortada hasta ROLLBACK. Close de sentencia/portal inexistentes es un no-op, como `PGConnectionContext.msgClose` del upstream fijado `e11c837f8a169b533540bd6fa57ef3d520b68ad9`; cerrar una sentencia también descarta sus portales ligados. Los nombres preparados duplicados se rechazan sin reemplazar el statement o portal anterior. `invalid_bind_aborts_open_transaction_until_rollback` verifica errores de Bind y Parse estructural, nombres de statement duplicados, estado `E`, Close de portal inexistente conservando `T` y recuperación mediante ROLLBACK; `close_of_missing_names_is_a_noop_and_statement_close_discards_its_portals` cubre la limpieza asociada.

Verificación: `tools/check.sh` (56 servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), pruebas focalizadas, formato y diff-check. El árbol de referencia confirma el Close no-op; no se recompiló upstream Java.


## 2026-11-28 — SAVEPOINT y concurrencia de lectores en transacciones NONE

Se implementaron `SAVEPOINT`, `ROLLBACK TO [SAVEPOINT]` y `RELEASE [SAVEPOINT]`, incluidos nombres repetidos con sombra, recuperación de una transacción abortada y lotes simples; se añadieron los command tags PostgreSQL correspondientes y los alias básicos `START TRANSACTION`, `END` y `ABORT`. Los snapshots activos mantienen un lock de directorio independiente: las lecturas no bloquean por una transacción abierta y la recuperación solo elimina snapshots cuyo lock está libre (incluidos los que quedan tras muerte del proceso). Las sesiones READ COMMITTED refrescan la copia por sentencia y preservan las entradas nativas modificadas localmente; al confirmar, solo comparan conflictos en las entradas que la transacción cambió. Todo esto se limita a `PARTITION BY NONE`.

Pruebas nuevas: `savepoints_restore_nested_transaction_state_and_recover_failed_statements` (incluye rollback de error y batch), `concurrent_reader_sees_committed_snapshot_during_open_transaction`, `concurrent_transaction_commit_detects_snapshot_conflict_without_lost_updates` y `close_of_missing_names_is_a_noop_and_statement_close_discards_its_portals`; `simple_query_transaction_spans_commands_and_publishes_on_commit` valida SAVEPOINT por PostgreSQL Wire. Verificación: `tools/check.sh` (58 servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform, 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`.

Mientras la transacción no haya escrito, cada sentencia (incluida la primera escritura) refresca la copia desde el último commit y actualiza la huella base. La regresión concurrente cubre un commit ocurrido entre BEGIN y la primera escritura: conserva ambas escrituras y confirma correctamente.

Brechas para compatibilidad PostgreSQL completa: después de una escritura local, READ COMMITTED refresca las entradas nativas no tocadas y conserva las entradas modificadas por la sesión; un cambio concurrente sobre una misma entrada tocada se rechaza al confirmar; faltan niveles y modos de aislamiento, SSI SERIALIZABLE, READ ONLY/WRITE, BEGIN con modos, límites de transacción implícita completos y errores/SQLSTATE exactos. El objetivo continúa abierto y acotado a tablas no particionadas.

## 2026-11-28 — modos de BEGIN y transacciones de solo lectura

`BEGIN` y `START TRANSACTION` aceptan `ISOLATION LEVEL READ UNCOMMITTED/READ COMMITTED/REPEATABLE READ/SERIALIZABLE` y `READ ONLY/READ WRITE`, en ambas posiciones de opciones. READ UNCOMMITTED usa el comportamiento READ COMMITTED de PostgreSQL; REPEATABLE READ y SERIALIZABLE conservan la copia inicial; READ ONLY rechaza mutaciones y deja la transacción en estado abortado hasta ROLLBACK. `transaction_modes_keep_repeatable_snapshot_and_enforce_read_only` cubre snapshot repetible, rechazo de escritura/estado `E` y transacción serializable de escritura.

Verificación focalizada: `cargo test -p qdb-server transaction_modes_keep_repeatable_snapshot_and_enforce_read_only`, formato y diff-check. SERIALIZABLE conserva snapshot fijo y rechaza al confirmar cualquier cambio concurrente de la base completa; esta validación optimista evita pérdida/escritura sesgada bajo conflictos observados, pero no implementa SSI ni garantías equivalentes a PostgreSQL. DEFERRABLE efectivo y demás reglas temporales de configuración siguen pendientes.


## 2026-11-28 — merge READ COMMITTED por entrada nativa

Las sesiones READ COMMITTED ahora comparan y mezclan entradas de primer nivel de `db` por separado; REPEATABLE READ conserva su snapshot durante las sentencias y mezcla al confirmar las entradas externas no tocadas. Antes de cada sentencia, el staging se reconstruye con la última base confirmada y se superponen las entradas modificadas localmente; las huellas base avanzan solo para entradas no tocadas. COMMIT vuelve a mezclar la última base confirmada antes de validar conflictos solo en entradas cambiadas por la transacción, conservando escrituras concurrentes en otras tablas incluso si llegaron tras la última sentencia de la sesión. La regresión `concurrent_transaction_commit_detects_snapshot_conflict_without_lost_updates` cubre lectura tras escritura de un commit independiente, confirmación de ambos y rechazo de conflicto sobre una entrada que ambas transacciones tocan. Savepoints restauran también sus huellas al hacer ROLLBACK TO.

Límite: la unidad de conflicto es una entrada de primer nivel (normalmente una tabla nativa), no una fila. Una escritura concurrente distinta dentro de la misma tabla todavía genera conflicto conservador; tampoco se ha probado contra modificaciones externas hechas por QuestDB mientras su motor tiene la base abierta.


## 2026-11-28 — SET TRANSACTION antes de la primera consulta

La sesión PostgreSQL acepta `SET TRANSACTION ISOLATION LEVEL ...` y `SET TRANSACTION READ ONLY/READ WRITE` antes de ejecutar una consulta o mutación. Los ajustes parciales conservan las demás características; un intento tardío aborta la transacción y requiere ROLLBACK. El command tag PostgreSQL es `SET`. `transaction_modes_keep_repeatable_snapshot_and_enforce_read_only` cubre configuración previa y rechazo tardío en Session; `simple_query_transaction_spans_commands_and_publishes_on_commit` verifica tags y estado `T/E/I` de SET por PostgreSQL Wire.

Verificación focalizada: test de modos y `cargo check -p qdb-server`. La configuración de sesión ya se verifica abajo; siguen pendientes DEFERRABLE efectivo y demás reglas temporales de configuración.


## 2026-11-28 — defaults transaccionales de sesión

`SET SESSION CHARACTERISTICS AS TRANSACTION` configura por conexión los valores predeterminados de aislamiento y READ ONLY/WRITE para transacciones futuras; modos explícitos en BEGIN o SET TRANSACTION prevalecen. Dentro de una transacción, los cambios quedan pendientes hasta COMMIT, ROLLBACK los descarta y ROLLBACK TO restaura el valor guardado en savepoint. La regresión `session_transaction_characteristics_apply_to_future_transactions` cubre aislamiento por defecto, snapshot repetible, acceso por defecto, commit/rollback del ajuste y separación entre el modo actual y el próximo. `simple_query_transaction_spans_commands_and_publishes_on_commit` verifica tag SET, persistencia por conexión y rechazo READ ONLY por PostgreSQL Wire.

Verificación focalizada: tests de sesión y PostgreSQL Wire, `cargo fmt --all -- --check` y `git diff --check`.


## 2026-11-28 — transacción implícita para batches simples

Un mensaje Session con varias sentencias ordinarias, sin BEGIN/COMMIT/SAVEPOINT, ahora abre un staging implícito, ejecuta en orden y confirma al final. Ante el primer error, descarta lo anterior, no ejecuta lo posterior y deja ReadyForQuery en estado idle. `SET SESSION CHARACTERISTICS` dentro del batch queda pendiente del mismo commit implícito y se descarta ante error. `simple_query_batches_are_implicit_transactions` cubre errores, no ejecución posterior, éxito y rollback del ajuste de sesión; `simple_query_multistatement_message_commits_or_rolls_back_as_one_unit` verifica el protocolo PostgreSQL Wire.

Verificación: `tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check`. Queda pendiente emitir CommandComplete para cada sentencia del mensaje.


## 2026-11-28 — modo de acceso en autocommit individual

Las mutaciones ordinarias individuales de `Session` ahora se ejecutan mediante una transacción implícita, usando los defaults de la conexión. Un `READ ONLY` de sesión rechaza una mutación autocommit antes de abrir staging y deja ReadyForQuery en estado idle; `READ WRITE` permite la siguiente mutación. Las lecturas autocommit conservan la ruta directa de solo lectura y no crean staging. `session_transaction_characteristics_apply_to_future_transactions` y `simple_query_transaction_spans_commands_and_publishes_on_commit` cubren el comportamiento por Session y PostgreSQL Wire.

Verificación: tests focalizados, `tools/check.sh`, formato y diff-check.


## 2026-11-28 — bloques implícitos y explícitos en simple-query

PostgreSQL Wire procesa ahora un mensaje simple de varias sentencias siguiendo transiciones entre bloques: `BEGIN` convierte el bloque implícito abierto en explícito (incluidas las sentencias anteriores del mensaje), `COMMIT`/`ROLLBACK` lo cierra y las sentencias siguientes abren otro bloque implícito. Un error revierte el bloque implícito completo y detiene el mensaje; dentro de un bloque explícito deja estado `E` y no ejecuta un `ROLLBACK` posterior del mismo mensaje. `simple_query_multistatement_message_commits_or_rolls_back_as_one_unit` verifica rollback retroactivo, commit explícito y autocommit posterior, error implícito y error explícito.

Verificación focalizada: test de PostgreSQL Wire. Pendientes transaccionales: ajustar `DEFERRABLE` y añadir SSI para `SERIALIZABLE`; el aislamiento serializable actual no es equivalente al de PostgreSQL.


## 2026-11-28 — CommandComplete por sentencia simple-query

El resultado de un mensaje simple conserva la pareja sentencia/resultado de cada comando completado. PostgreSQL Wire emite cada `CommandComplete` y filas en orden; si una sentencia falla, envía los completados previos antes del `ErrorResponse`. La regresión de transacciones simples verifica tags por comando y el orden de respuesta en fallo implícito y explícito.

Verificación: `tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check`.


## 2026-11-28 — timing diferible para claves foráneas

Se implementa `DEFERRABLE INITIALLY IMMEDIATE/DEFERRED` para FOREIGN KEY simples y compuestas, y `SET CONSTRAINTS ALL/nombre DEFERRED/IMMEDIATE` dentro de transacciones. El modo diferido vive en el catálogo QuestDB nativo de la copia transaccional; `SET ... IMMEDIATE` valida retroactivamente antes de cambiar modo, COMMIT valida todas las filas y restablece los modos iniciales antes de publicar. Un error diferido al confirmar descarta el staging y devuelve la sesión a idle. `initially_deferred_foreign_keys_validate_at_transaction_commit` cubre insertar hijo antes de padre y rollback por huérfano; `set_constraints_changes_fk_timing_and_checks_deferred_rows_retroactively` cubre cambios de modo, retroactividad y reset entre transacciones; `simple_query_transaction_spans_commands_and_publishes_on_commit` lo verifica por PostgreSQL Wire.

`DEFERRABLE` para PRIMARY KEY/UNIQUE se rechaza explícitamente porque todavía se valida inmediatamente; tampoco se admiten nombres cualificados de constraint en `SET CONSTRAINTS`. Próxima brecha: SSI para `SERIALIZABLE`, actualmente sustituido por detección conservadora de cambios de base/tabla.


## 2026-11-28 — snapshots seguros para SERIALIZABLE READ ONLY DEFERRABLE

`BEGIN ... ISOLATION LEVEL SERIALIZABLE READ ONLY DEFERRABLE` reconoce el modo y espera a que finalicen las transacciones activas del servidor antes de copiar la base, manteniendo la compuerta durante la captura del snapshot. `SET TRANSACTION ... DEFERRABLE` puede establecerlo antes de la primera consulta y refresca el snapshot de forma segura; los defaults `SET SESSION CHARACTERISTICS` aplican también al BEGIN explícito y a la lectura autocommit. La regresión `serializable_read_only_deferrable_waits_for_active_transactions` comprueba la espera, los defaults y la transición previa a la primera consulta.

Verificación: `tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check`. Esta implementación conservadora de safe snapshot no implementa SSI. Sigue pendiente el aislamiento `SERIALIZABLE` completo de PostgreSQL, además de `DEFERRABLE` para PRIMARY KEY/UNIQUE y nombres cualificados en `SET CONSTRAINTS`.


## 2026-11-28 — nombres cualificados en SET CONSTRAINTS

`SET CONSTRAINTS` acepta también `public.nombre_constraint`, equivalente al nombre sin cualificar en el único esquema emulado. Rechaza explícitamente otros esquemas en vez de resolverlos como si fueran `public`. La regresión `set_constraints_changes_fk_timing_and_checks_deferred_rows_retroactively` ahora cubre el nombre cualificado y el rechazo de un esquema inexistente.

Verificación: `tools/check.sh` (65 tests del servidor, 422 SQL y el resto de crates), `cargo fmt --all -- --check` y `git diff --check`. Siguen pendientes las claves PRIMARY KEY/UNIQUE diferibles y SSI.


## 2026-11-29 — PRIMARY KEY y UNIQUE diferibles

Se implementa `DEFERRABLE INITIALLY IMMEDIATE/DEFERRED` para PRIMARY KEY y UNIQUE, simples o compuestas, en restricciones inline, `CREATE TABLE` y `ALTER TABLE ... ADD CONSTRAINT`. INSERT/UPDATE pueden dejar temporalmente duplicados cuando el modo es diferido; `SET CONSTRAINTS ALL/nombre IMMEDIATE` valida retroactivamente y COMMIT valida todas las claves antes de publicar. Los estados inicial, actual y diferible se almacenan en `@QDBMETA6` dentro de `_qdb_rust_defaults`; las versiones anteriores del catálogo se siguen leyendo como no diferibles. La regresión `initially_deferred_unique_constraint_allows_temporary_duplicates_until_commit` cubre los tres formatos DDL, corrección previa al commit, rechazo en COMMIT e IMMEDIATE, PK compuesta y el modo ALL.

La espera `SERIALIZABLE READ ONLY DEFERRABLE` ahora se coordina por directorio de datos. La reserva del snapshot suelta el mutex de seguimiento durante el I/O y bloquea BEGIN del mismo directorio hasta copiar la base, evitando un ciclo con el lock de publicación. `serializable_read_only_deferrable_waits_for_active_transactions` pasa dentro de la suite paralela.

Verificación: `tools/check.sh` (66 tests del servidor, 422 SQL, 19 storage y crates restantes), `cargo fmt --all -- --check` y `git diff --check`. Siguen pendientes SSI de PostgreSQL para SERIALIZABLE y la paridad completa de errores/SQLSTATE.


## 2026-11-29 — dependencias lectura/escritura para SERIALIZABLE

Se sustituye el rechazo de cualquier cambio concurrente de la base por seguimiento de lecturas y escrituras a nivel de tabla para transacciones SERIALIZABLE. El grafo conserva transacciones ya confirmadas mientras haya otra transacción solapada y detecta ciclos de dependencias lectura/escritura; la regresión `serializable_transactions_allow_disjoint_writes_and_abort_read_write_cycles` demuestra tanto commits simultáneos sobre tablas disjuntas como el aborto de un write skew entre tablas distintas. Los cambios nativos no tocados se incorporan al publicar, mientras los conflictos de escritura sobre la misma entrada siguen abortando. El parser SQL determina las tablas leídas; si no reconoce una consulta, se marca lectura global para mantener la detección conservadora. Los abortos de serialización usan SQLSTATE `40001`; `serializable_cycle_reports_sqlstate_40001_over_postgres_wire` verifica el ciclo con dos conexiones reales y `explicit_sqlstate_is_sent_in_error_response` cubre la codificación del campo.

Este mecanismo es SSI aproximado con conflictos por relación, no paridad completa de PostgreSQL: no rastrea rangos/filtros por predicado ni todos los accesos internos del motor (por ejemplo, DML complejos/FK). Las escrituras simultáneas en una misma tabla siguen usando conflicto optimista de entrada y pueden abortar aunque las filas sean disjuntas.

Verificación: `tools/check.sh` (69 tests del servidor, 422 SQL, 19 storage y crates restantes), `cargo fmt --all -- --check` y `git diff --check`. Próxima brecha: llevar las dependencias a nivel de predicado/fila y completar la semántica de SQLSTATE/error de las transacciones.


## 2026-11-29 — lecturas implícitas de claves foráneas en SERIALIZABLE

Las operaciones CRUD bajo SERIALIZABLE registran también el acceso a su tabla objetivo y a ambos extremos de las relaciones FK incidentes. Esto captura las lecturas usadas al validar PK/UNIQUE/FK y al comprobar filas dependientes antes de borrar o cambiar una clave padre. Si una escritura no se puede clasificar, se conserva la lectura global conservadora. `serializable_foreign_key_checks_track_implicit_reads` ejecuta en dos sesiones concurrentes una inserción de hijo y un borrado del padre; el commit que formaría el ciclo falla con SQLSTATE `40001`, y ambas tablas conservan un estado íntegro.

Verificación: `cargo test -p qdb-server serializable_foreign_key_checks_track_implicit_reads`; `tools/check.sh` (70 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Pendiente: SSI de PostgreSQL por fila/rango/predicado, incluidos conflictos que no involucren FK, y paridad de errores/SQLSTATE. La granularidad actual por relación puede abortar transacciones serializables que PostgreSQL permitiría confirmar.


## 2026-11-29 — snapshot repeatable al primer comando ejecutado

Las transacciones REPEATABLE READ/SERIALIZABLE que aún no han ejecutado una sentencia de datos refrescan su staging inmediatamente antes de la primera consulta o mutación. Esto cubre tanto el aislamiento especificado en BEGIN como un cambio previo mediante SET TRANSACTION, e incluye commits ocurridos después de BEGIN/SET pero antes del primer comando; los siguientes comandos conservan ese snapshot. Se mantiene intacto el snapshot seguro ya adquirido por READ ONLY DEFERRABLE. `repeatable_read_snapshot_starts_at_first_statement_after_set_transaction` comprueba que se ven commits previos a la primera consulta y que se excluyen los posteriores.

Verificación: `cargo test -p qdb-server repeatable_read_snapshot_starts_at_first_statement_after_set_transaction`; `tools/check.sh` (71 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Pendiente: completar SSI por fila/rango/predicado y revisar casos de comandos de control que validan datos (por ejemplo SET CONSTRAINTS IMMEDIATE) antes de la primera consulta ordinaria.


## 2026-11-29 — límites de transacción con AND CHAIN

Se aceptan `COMMIT` y `ROLLBACK` con `WORK`/`TRANSACTION` y `AND [NO] CHAIN`. `AND CHAIN` abre inmediatamente otra transacción con el mismo nivel, acceso y modo DEFERRABLE; el estado ReadyForQuery permanece `T`. `COMMIT` sobre una transacción fallida la descarta y devuelve el tag `ROLLBACK`; junto con `AND CHAIN` comienza después la transacción encadenada. `commit_and_rollback_chain_reopen_with_current_transaction_modes` comprueba publicación, rollback, conservación de modos y `AND NO CHAIN`; `simple_query_transaction_spans_commands_and_publishes_on_commit` cubre tags y ReadyForQuery por PostgreSQL Wire, también al encadenar un commit abortado.

Verificación: `cargo test -p qdb-server commit_and_rollback_chain_reopen_with_current_transaction_modes`, `cargo test -p qdb-server simple_query_transaction_spans_commands_and_publishes_on_commit`, `tools/check.sh` (72 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Fuente semántica: [documentación PostgreSQL COMMIT](https://www.postgresql.org/docs/current/sql-commit.html) y [ROLLBACK](https://www.postgresql.org/docs/current/sql-rollback.html), que especifica las características de la transacción nueva y el tag `ROLLBACK` cuando el bloque estaba abortado. Siguiente tarea: extender el seguimiento SERIALIZABLE de claves primarias simples a claves compuestas y rangos; mantener conservador cualquier acceso no reconocido.


## 2026-11-29 — dependencias SERIALIZABLE por clave primaria simple

Las lecturas con igualdad o `IN` sobre una clave primaria de una sola columna registran las claves consultadas, incluidas las claves ausentes. UPDATE/DELETE con esos predicados hacen lo mismo; INSERT/UPDATE/DELETE comparan las filas nativas antes y después para registrar las claves escritas. Las tablas con claves compuestas, rangos, restricciones únicas adicionales o relaciones FK conservan dependencias más amplias. `serializable_primary_key_points_avoid_false_table_level_cycles` confirma que transacciones que leen/escriben claves distintas pueden confirmar pese a compartir tablas; las pruebas previas siguen comprobando write skew y validación FK.

Verificación: `cargo test -p qdb-server serializable_` (5 pruebas), `tools/check.sh` (73 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), formato y diff-check. Esto reduce falsos conflictos, pero aún no implementa SSI completo: faltan rangos/predicados, claves compuestas, efectos de índices/constraints más amplios y paridad de SQLSTATE.


## 2026-11-29 — puntos para claves primarias compuestas en SERIALIZABLE

El seguimiento de puntos ahora también forma la tupla completa de claves primarias compuestas. Las conjunciones con igualdad/`IN` en cada componente se identifican para SELECT y UPDATE/DELETE; cambios de fila usan las mismas tuplas al confirmar. Si falta un componente, una expansión supera 4096 combinaciones o el acceso toca FK/restricciones únicas adicionales, la dependencia sigue siendo amplia. `serializable_composite_primary_key_points_track_full_tuples` demuestra que claves compuestas distintas evitan el falso ciclo sin perder la detección de dependencias entre tablas.

Verificación focalizada: `cargo test -p qdb-server serializable_` (6 pruebas). Siguiente: cerrar casos restantes de rangos en PK y después revisar aislamiento snapshot, caducidad del grafo SSI y paridad PostgreSQL Wire.


## 2026-11-29 — rangos enteros de PK y phantoms en SERIALIZABLE

SELECT y UPDATE/DELETE registran rangos sobre una PK numérica simple (`BYTE`, `SHORT`, `INT`, `LONG`), con límites abiertos/cerrados de `<`, `<=`, `>`, `>=` y `BETWEEN`; conjunciones intersectan intervalos y alternativas conservan todos los intervalos. La detección compara las claves escritas, aunque no existieran al tomar el snapshot, y limita el seguimiento exacto a predicados reconocidos. `serializable_primary_key_ranges_detect_phantom_inserts` verifica que una inserción dentro del rango provoca `40001` al cerrar un ciclo, mientras una inserción fuera del intervalo confirma.

Verificación focalizada: `cargo test -p qdb-server serializable_primary_key_ranges_detect_phantom_inserts`. Pendiente: rangos temporales/textuales, rangos sobre claves compuestas, predicates no-PK y auditoría completa de accesos internos/vida del grafo SSI.


## 2026-11-29 — merge de filas concurrentes para READ COMMITTED y REPEATABLE READ

Al refrescar/publicar una transacción, las modificaciones concurrentes del mismo archivo nativo se reconcilian por tupla PK si el esquema sigue igual y la tabla es no-WAL `PARTITION BY NONE` sin timestamp designado. Se combinan INSERT/UPDATE/DELETE en claves disjuntas y se devuelve `40001` cuando ambos snapshots cambiaron la misma fila; tablas sin PK o cambios de esquema siguen en el fallback conservador. `read_committed_merges_concurrent_disjoint_inserts_without_lost_updates` comprueba inserciones simultáneas disjuntas y snapshot nuevo por sentencia; `repeatable_read_merges_disjoint_row_updates_and_rejects_same_row_updates` cubre el merge de filas disjuntas y el rechazo de actualización concurrente de la misma fila.

Verificación focalizada: `cargo test -p qdb-server read_committed_merges_concurrent_disjoint_inserts_without_lost_updates`, `cargo test -p qdb-server repeatable_read_merges_disjoint_row_updates_and_rejects_same_row_updates` y `cargo test -p qdb-server repeatable_read_`. Pendiente: paridad de UPDATE READ COMMITTED que espera/re-evalúa una fila concurrente, conflicto de INSERT con SQLSTATE de unicidad, alcance de tablas sin PK y cierre de restricciones diferibles al mezclar commits concurrentes.


## 2026-11-29 — SQLSTATE de constraints y bloque transaccional abortado

Las violaciones de NOT NULL, PK/UNIQUE y FK emiten ahora SQLSTATE `23502`, `23505` y `23503`; comandos posteriores a un error dentro de una transacción abortada emiten `25P02`. Las pruebas `native_constraint_violations_use_postgresql_sqlstates` y `failed_transaction_requires_rollback_and_releases_session_state` verifican los estados en Session; `extended_query_foreign_key_failure_aborts_and_valid_insert_commits` y `invalid_bind_aborts_open_transaction_until_rollback` comprueban los campos de error en PostgreSQL Wire.

Verificación focalizada: las cuatro regresiones anteriores. Sigue pendiente la paridad de mensajes/detalles/posiciones y los SQLSTATE de las demás clases de error.


## 2026-11-29 — SQLSTATE de PK duplicada concurrente

Cuando dos bloques READ COMMITTED insertan la misma PK antes de que ninguno publique, el segundo commit ahora devuelve `23505` con el constraint de PK en el mensaje, en vez de clasificar la colisión como conflicto de serialización `40001`. `concurrent_primary_key_insert_reports_unique_violation` comprueba el SQLSTATE, el rollback del segundo bloque y que solo permanece una fila.

Verificación focalizada: `cargo test -p qdb-server concurrent_primary_key_insert_reports_unique_violation`. La notificación ocurre al confirmar porque el port no bloquea ni espera al primer escritor durante el INSERT; la sincronización y el momento exacto del error siguen siendo distintos de PostgreSQL.


## 2026-11-29 — regresión de UNIQUE diferible pendiente al COMMIT

Se añade `initially_deferred_unique_constraint_is_checked_at_commit`: mantiene el duplicado al final de la transacción y confirma que COMMIT devuelve `23505`, cierra el bloque y no publica filas. Esto completa el caso negativo que no quedaba demostrado por la regresión previa, donde el duplicado se corregía antes de confirmar.

Verificación focalizada: `cargo test -p qdb-server initially_deferred_unique_constraint_is_checked_at_commit`.


## 2026-11-29 — SQLSTATE de controles transaccionales

Los controles inválidos ahora identifican la clase PostgreSQL: SAVEPOINT/SET TRANSACTION fuera de bloque `25P01`, SET TRANSACTION después de empezar a ejecutar `25001` y escritura dentro de READ ONLY `25006`. `transaction_control_errors_use_postgresql_sqlstates` comprueba cada caso y que los bloques fallidos se recuperen con ROLLBACK.

Verificación focalizada: `cargo test -p qdb-server transaction_control_errors_use_postgresql_sqlstates`. Falta aún paridad en el resto de códigos/mensajes y en la semántica concurrente completa de PostgreSQL.

La misma regresión se amplió para cubrir `SET CONSTRAINTS ... IMMEDIATE`: una FK diferida inválida devuelve `23503`, deja la sesión abortada y el siguiente SELECT devuelve `25P02` hasta ROLLBACK. `tools/check.sh` vuelve a pasar (80 tests de servidor, 422 SQL, 19 storage y crates restantes); formato y diff-check también.


## 2026-11-29 — merge de INSERT append-only en tablas sin PK

El snapshot transaccional conserva ahora también las filas ordenadas para tablas sin clave primaria. Si dos transacciones cambiaron la misma tabla, el merge acepta únicamente que ambas mantengan intacto el prefijo base y añadan filas al final; concatena la cola confirmada y la local. Se rechazan UPDATE/DELETE concurrentes (o prefijos modificados) con `40001`; cualquier cambio de esquema sigue el rechazo conservador. `read_committed_merges_append_only_writes_without_primary_key` verifica commits disjuntos en READ COMMITTED y REPEATABLE READ, y conflicto de dos UPDATE a la fila base.

Verificación: `cargo test -p qdb-server read_committed_merges_append_only_writes_without_primary_key`, `tools/check.sh` (81 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. La siguiente iteración abordó los locks de fila READ COMMITTED; siguen pendientes restricciones diferibles durante merges concurrentes.


## 2026-11-29 — locks de fila y reevaluación READ COMMITTED

En tablas no-WAL `PARTITION BY NONE` sin timestamp designado, UPDATE/DELETE READ COMMITTED con filtros identificables por igualdad/IN sobre PK adquieren locks de fila hasta cerrar el bloque. Si otro escritor los retiene, esperan; al liberarse, refrescan el snapshot de sentencia y ejecutan de nuevo el DML, por lo que el WHERE puede dejar de coincidir. `read_committed_update_waits_and_reevaluates_primary_key_predicate` verifica que el segundo UPDATE espere al primero y afecte cero filas después de que el predicado deje de cumplirse. El gestor detecta ciclos entre locks, devuelve `40P01` y libera las filas del participante elegido; `read_committed_row_lock_cycle_aborts_with_deadlock_sqlstate` demuestra que el otro bloque puede continuar. Los locks se liberan con COMMIT/ROLLBACK, al descartar sesiones y al volver a un savepoint anterior.

La regla de espera/reevaluación está descrita en [PostgreSQL Transaction Isolation](https://www.postgresql.org/docs/current/transaction-iso.html). Cobertura aún parcial: entonces los locks cubrían solo predicados puntuales de PK; rangos, filtros no reconocidos, INSERT frente a UPDATE sobre una clave ausente y timeout/cancelación seguían sin locks PostgreSQL. Verificación: `cargo test -p qdb-server read_committed_update_waits_and_reevaluates_primary_key_predicate`, `cargo test -p qdb-server read_committed_row_lock_cycle_aborts_with_deadlock_sqlstate`, `tools/check.sh` (83 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. La iteración siguiente amplió el soporte a rangos numéricos de PK simple.


## 2026-11-29 — locks para rangos READ COMMITTED y conjunto inicial de filas

Los locks de UPDATE/DELETE ahora también se extraen de rangos numéricos de PK simple. Se materializa el conjunto de filas coincidentes antes de esperar; después de esperar y refrescar, el DML se limita a esas mismas claves y reevalúa su predicado, sin capturar inserciones posteriores. `read_committed_range_update_waits_and_limits_reevaluation_to_original_rows` cubre la espera y la reevaluación selectiva; `read_committed_range_reevaluation_excludes_later_phantoms` prueba que una fila insertada después del snapshot no se modifica. Se limita a 4096 filas por sentencia para mantener acotada la lista SQL de claves; rangos compuestos, predicados no reconocidos y rangos mayores siguen el conflicto conservador al COMMIT.

Verificación: `cargo test -p qdb-server read_committed_range_`, `tools/check.sh` (85 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Siguiente brecha: bloquear INSERT de PK conflictiva en la sentencia y emitir `23505` ahí para claves inmediatas; conservar la temporización diferible para constraints configuradas DEFERRABLE.


## 2026-11-29 — espera de INSERT para conflictos de PK inmediatos

INSERT con todas las columnas de PK explícitas toma sus row locks antes de ejecutar cuando la PK está en modo inmediato. Si espera y el otro bloque confirma, al refrescar el snapshot la validación nativa falla en el INSERT con `23505` y deja la sesión en estado abortado; si el otro bloque revierte, el INSERT continúa. `concurrent_primary_key_insert_reports_unique_violation` cubre ambas ramas, incluyendo estado `E` antes del ROLLBACK. PK DEFERRABLE configuradas como diferibles no toman este lock y siguen aceptando duplicados temporales hasta COMMIT.

Cobertura pendiente: PK omitida/generada por default, constraints UNIQUE no PK y timeout/cancelación. Verificación: `cargo test -p qdb-server concurrent_primary_key_insert_reports_unique_violation`, `tools/check.sh` (85 tests de servidor, 422 SQL, 19 storage y crates restantes), `cargo fmt --all -- --check` y `git diff --check`. El siguiente avance cubre locks de INSERT para UNIQUE inmediatas conservando la temporización de constraints diferibles.

## 2026-11-29 — espera de INSERT para constraints UNIQUE

La adquisición de locks de INSERT contempla claves explícitas de constraints UNIQUE inmediatas, incluidas constraints compuestas, y omite tuplas que contienen NULL. `concurrent_immediate_unique_insert_waits_and_reports_violation_in_statement` verifica que una segunda transacción espere a la primera y reciba `23505` en INSERT tras su COMMIT. El caso de UNIQUE `DEFERRABLE INITIALLY DEFERRED` verifica que no se adquiera un lock temprano y conserva la validación al COMMIT.

Verificación: `cargo test -p qdb-server unique` (7 tests), `tools/check.sh` (86 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. La cobertura aún se limita a INSERT con valores explícitos y READ COMMITTED; siguen pendientes defaults/generación, locks de UNIQUE durante UPDATE/DELETE y otras combinaciones de aislamiento.

## 2026-11-29 — reserva de claves UNIQUE en UPDATE/DELETE READ COMMITTED

UPDATE/DELETE que ya materializa filas por una igualdad/IN de PK o un rango numérico de PK simple ahora también toma locks de las claves PK y UNIQUE inmediatas anteriores; UPDATE reserva además las claves resultantes de sus asignaciones constantes. Esto sincroniza cambios de unicidad con INSERT concurrentes y libera la clave anterior para su reutilización después de COMMIT. `update_unique_key_locks_old_and_new_values_for_concurrent_insert` comprueba que un INSERT sobre la nueva clave espere y reciba `23505` si el UPDATE confirma; el test verifica tres locks retenidos (PK, valor anterior y nuevo). `delete_unique_key_blocks_concurrent_reuse_until_commit` comprueba que INSERT espere al DELETE y reutilice la clave al confirmar. Las constraints diferibles se excluyen del bloqueo temprano.

La semántica de espera sigue la comprobación de unicidad documentada por PostgreSQL: el INSERT espera a una transacción que añadió o eliminó una clave igual y vuelve a validar cuando termina ([PostgreSQL, Index Uniqueness Checks](https://www.postgresql.org/docs/current/index-unique-checks.html)). La cobertura de entonces se limitaba a DML con objetivo reconocido por PK, valores asignados constantes y READ COMMITTED; faltaban UPDATE/DELETE sin PK, defaults/generación y otras combinaciones de aislamiento. Verificación de esa iteración: test UPDATE, test DELETE, test INSERT UNIQUE, `cargo test -p qdb-server read_committed_`; `tools/check.sh` (88 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), formato y diff check.

## 2026-11-30 — locks para claves generadas y filas identificables por UNIQUE

El cálculo de targets INSERT ahora materializa los valores de fila con el mismo camino de defaults que la escritura, incluyendo `DEFAULT VALUES`, defaults literales y el `id` LONG generado. Si una generación esperada queda obsoleta mientras el INSERT espera, READ COMMITTED refresca el snapshot, calcula la clave nueva, adquiere su lock y vuelve a refrescar antes de ejecutar. `concurrent_generated_primary_keys_refresh_after_waiting` verifica que el segundo `bigserial` espere por el provisional `id = 1` y use `id = 2`; `concurrent_unique_default_waits_and_reports_violation_in_insert` prueba que un default de UNIQUE inmediata conflicto en la propia sentencia.

UPDATE/DELETE en tablas sin PK ahora pueden materializar filas mediante un predicado puntual/IN o rango numérico sobre una constraint UNIQUE inmediata. Se usa esa clave como identidad al limitar la reevaluación tras esperar. `read_committed_updates_same_unique_row_without_primary_key` verifica que un UPDATE concurrente espere y no cambie la fila después de que la primera transacción cambie su clave.

Límites pendientes: tablas sin PK ni UNIQUE reconocible (un fallback por fila completa no reevaluaría correctamente si otra columna cambia y el predicado PostgreSQL aún coincide), expresiones no literales en valores/assignments, valores de identidad no renderizables como SQL (por ejemplo NaN/Infinity), cancelación/timeout y aislamiento REPEATABLE READ/SERIALIZABLE para estos key locks. Verificación: tests `concurrent_generated_primary_keys_refresh_after_waiting`, `concurrent_unique_default_waits_and_reports_violation_in_insert`, `read_committed_updates_same_unique_row_without_primary_key`, locks de UPDATE/DELETE y `tools/check.sh` (91 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Siguiente: ampliar UPDATE/DELETE concurrency semantics a aislamientos RR/Serializable y mejorar la cobertura de expresiones/defaults de claves.

## 2026-11-30 — locks de DML y conflictos de fila en REPEATABLE READ/SERIALIZABLE

UPDATE/DELETE en REPEATABLE READ y SERIALIZABLE ahora adquieren los locks ya identificables por PK o UNIQUE inmediata puntual/rango antes de modificar. Si hubo espera, se compara la fila objetivo del snapshot con la versión confirmada más reciente; si cambió o desapareció, la sentencia aborta con SQLSTATE `40001`, sin refrescar el snapshot. `repeatable_read_update_waits_and_aborts_if_target_row_changed` verifica espera, error y que prevalece la fila confirmada por el primer escritor. Los INSERT RR conservan su propio lock de clave y, tras esperar, validan PK/UNIQUE contra las filas confirmadas recientes sin cambiar el snapshot; `repeatable_read_unique_insert_waits_and_checks_latest_committed_rows` lo cubre.

El alcance de DML sigue limitado a objetivos materializables por PK/UNIQUE inmediata, rangos numéricos simples y hasta 4096 filas. No cubre predicados no reconocidos, phantoms en RR, timeout/cancelación ni SSI completo en SERIALIZABLE; expresiones/defaults dinámicos de claves aún pueden quedar sin lock. Verificación: `repeatable_read_update_waits_and_aborts_if_target_row_changed`, `repeatable_read_unique_insert_waits_and_checks_latest_committed_rows`, `repeatable_read_merges_disjoint_row_updates_and_rejects_same_row_updates`; `tools/check.sh` (93 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Siguiente brecha: extender objetivos bloqueables a predicados no reconocidos/rangos compuestos y cubrir defaults o expresiones de clave sin literales; después, mejorar SSI y los errores/SQLSTATE restantes.

## 2026-11-30 — `DEFAULT` explícito en INSERT y locks UNIQUE

`INSERT ... VALUES (..., DEFAULT, ...)` ahora deja que el camino de defaults del esquema resuelva esa columna, igual que cuando se omite del target list. El extractor de locks usa ese mismo default literal para reservar PK/UNIQUE inmediatas antes de ejecutar; valores dinámicos siguen sin lock anticipado. `concurrent_unique_default_waits_and_reports_violation_in_insert` ahora hace que el segundo escritor envíe `DEFAULT` explícitamente y verifica que espera y recibe `23505` tras el commit del primero. `concurrent_generated_primary_keys_refresh_after_waiting` también usa `VALUES (DEFAULT, DEFAULT)` para comprobar la PK generada con DEFAULT explícito mientras espera.

Verificación: `cargo test -p qdb-server concurrent_unique_default_waits_and_reports_violation_in_insert`, `cargo test -p qdb-server concurrent_generated_primary_keys_refresh_after_waiting`; `tools/check.sh` (93 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Siguiente brecha: detectar y reservar claves resultantes de expresiones/defaults dinámicos; los values no literales continúan sin lock anticipado.

## 2026-11-30 — `CURRENT_TIMESTAMP` estable y locks sobre la clave efectiva

Cada bloque de transacción guarda su instante de inicio y lo propaga a INSERT/UPDATE, incluidos defaults `now()`/`CURRENT_TIMESTAMP`, `VALUES (..., DEFAULT)` y el cálculo de las claves inmediatas que se bloquean. Así un wait de unicidad protege el timestamp que después escribe la sentencia, y varios INSERT/UPDATE del mismo bloque observan el mismo instante. `current_timestamp_default_is_stable_for_the_transaction_and_locks_unique_key` espera 10 ms entre INSERT y entre UPDATE y comprueba igualdad; además confirma `23505` para el segundo default que reutiliza una UNIQUE.

El alcance demostrado cubre SELECTs con FROM y la ruta CRUD INSERT/UPDATE y sus locks. Las expresiones `SELECT CURRENT_TIMESTAMP` y `SELECT now()` sin FROM se completaron en la iteración siguiente; otras funciones de reloj todavía no están cubiertas. Los defaults que sean expresiones distintas de `now()`/`CURRENT_TIMESTAMP` siguen sin poder materializarse para lock y el ejecutor todavía rechaza varias expresiones generales. Verificación: `cargo test -p qdb-server current_timestamp_default_is_stable_for_the_transaction_and_locks_unique_key`; `tools/check.sh` (95 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima brecha: propagar el instante transaccional a SELECT/funciones de reloj y ampliar la evaluación de defaults expresivos; después, completar SSI y el resto de concurrencia PostgreSQL.

## 2026-11-30 — `SELECT CURRENT_TIMESTAMP` sin FROM

La sesión acepta las expresiones escalares `SELECT CURRENT_TIMESTAMP` y `SELECT now()` sin tabla, devuelve una fila `TIMESTAMP` con el instante capturado en BEGIN y conserva el alias explícito. Fuera de una transacción usa el reloj al ejecutar. `current_timestamp_default_is_stable_for_the_transaction_and_locks_unique_key` comprueba tipo, etiqueta, alias y estabilidad frente a lecturas con FROM; la prueba `transaction_timestamp_rewriter_skips_quoted_text_identifiers_and_comments` cubre que la sustitución en SELECTs con FROM no altere literales, identificadores citados ni comentarios.

Esto no habilita expresiones escalares generales ni SELECT sin FROM con listas múltiples, aritmética o funciones distintas de now/current_timestamp. Verificación: `tools/check.sh` (95 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), formato y diff-check. Verificación adicional: `SELECT CURRENT_TIMESTAMP` en autocommit devuelve una fila con tipo TIMESTAMP. Siguiente: CURRENT_TIMESTAMP(p) con su regla de redondeo PostgreSQL y ampliar evaluación de expresiones escalares sin FROM; después, seguir con defaults dinámicos y SSI.

## 2026-11-30 — precisión en `CURRENT_TIMESTAMP(p)`

`CURRENT_TIMESTAMP(p)` ahora redondea el reloj de transacción a la precisión fraccionaria pedida en SELECT escalar sin FROM, proyecciones con FROM, defaults de columna y asignaciones UPDATE. Precisión mayor que seis se limita a la resolución de microsegundos del tipo TIMESTAMP; el redondeo de valores negativos es simétrico respecto del epoch. `current_timestamp_default_is_stable_for_the_transaction_and_locks_unique_key`, `transaction_timestamp_rewriter_skips_quoted_text_identifiers_and_comments` y `current_timestamp_precision_rounds_half_away_from_zero` cubren alias, lectura desde tabla, defaults, UPDATE, clamp y bordes positivos/negativos.

Esto cubre solo la forma simple de `CURRENT_TIMESTAMP(p)`; `now(p)`, combinaciones escalares y otras funciones de reloj quedan pendientes. Verificación: tests focalizados y `tools/check.sh` (96 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), formato y diff-check. Siguiente: evaluar más expresiones escalares sin FROM y propagar/validar expresiones dinámicas de defaults y claves; continuar después con los huecos de SSI y concurrencia.

## 2026-11-30 — rangos de prefijo en PK compuesta para SERIALIZABLE

El tracking SSI representa ahora predicados sobre una PK compuesta cuando todas las columnas anteriores a la última tienen igualdad/`IN` y la última tiene un rango entero (`=`, comparadores o `BETWEEN`). La dependencia de lectura conserva cada prefijo y su intervalo final; un INSERT con esa tupla genera la arista rw si cae dentro del rango. `serializable_composite_primary_key_ranges_detect_only_matching_phantoms` cubre el registro del predicado desde un UPDATE que no encuentra filas y crea un ciclo con `(tenant_id IN (7,8), sequence_id ∈ [10,20))`, que falla al COMMIT con `40001`; también comprueba que insertar `(8,25)` desde la ruta SELECT no genera conflicto. Los prefijos `IN` se expanden con límite de 4096 combinaciones; predicados no reconocidos mantienen el fallback conservador por tabla.

La ampliación cubre intervalos solo en la última columna con prefijo completo de igualdad/`IN`; faltan rangos sobre columnas anteriores, predicados mixtos/OR no reconocidos, unicidades no PK con granularidad de fila y el resto de SSI. Verificación: test focalizado; `tools/check.sh` (97 tests de servidor, 422 SQL, 19 storage; Clippy incluido); `cargo fmt --all -- --check` y `git diff --check`. Siguiente: cubrir rangos y cambios de fila sobre identidades UNIQUE no PK en SSI, preservando fallback seguro para predicados generales.

## 2026-11-30 — claves UNIQUE secundarias en dependencias SSI

Las lecturas por igualdad/`IN` sobre una constraint UNIQUE no primaria ahora se registran con una firma que incluye el índice y la tupla completa. Las escrituras de tablas con PK agregan las firmas anteriores y nuevas de índices UNIQUE para cada fila insertada, actualizada o borrada; las tuplas con NULL quedan fuera porque no representan igualdad UNIQUE. `serializable_unique_secondary_points_track_conflicting_values_only` usa una UNIQUE compuesta `(tenant_id,email)`: leer una tupla ausente y luego insertarla o actualizar una fila para ocuparla genera un ciclo y `40001`, mientras insertar otra tupla del mismo índice permite confirmar ambas transacciones.

Solo se acotan búsquedas de punto por igualdad/`IN` y escrituras de filas rastreables por PK. Predicados incompletos/OR, joins, tablas sin PK y dependencias de constraints todavía usan el fallback conservador por tabla; no se añade tracking por rangos sobre UNIQUE secundarias. Verificación: test focalizado; `tools/check.sh` (98 tests de servidor, 422 SQL, 19 storage; Clippy incluido); formato y diff-check. Siguiente: cubrir cambios UPDATE de valores UNIQUE secundarios y ampliar los predicados de SSI sin perder el fallback conservador.

## 2026-11-30 — rangos de índices UNIQUE secundarios en SERIALIZABLE

El tracking de UNIQUE secundaria ahora también reconoce rangos enteros de una columna única y rangos en la última columna de una UNIQUE compuesta con prefijo completo de igualdad/`IN`, incluso si el prefijo es texto. Las firmas de lectura identifican índice, prefijo e intervalo; las escrituras comparan la tupla que insertan o actualizan contra esa firma. `serializable_unique_secondary_ranges_detect_only_matching_phantoms` valida phantom dentro/fuera de rango tanto en UNIQUE simple como compuesta, incluyendo prefijo textual.

Los intervalos siguen limitados a la última columna numérica y prefijos completos; predicados no reconocidos, joins y tablas sin PK conservan dependencias más amplias. Verificación: test focalizado; `tools/check.sh` (99 tests de servidor, 422 SQL, 19 storage; Clippy incluido); formato y diff-check. Siguiente: ampliar detección de dependencias a rangos sobre columnas anteriores y predicados generales, conservando el fallback conservador.

## 2026-11-30 — rangos sobre cualquier componente de índice compuesto en SERIALIZABLE

Las lecturas de PK compuesta y UNIQUE secundaria reconocen ahora un rango entero sobre cualquier componente del índice, si los componentes anteriores tienen igualdad/`IN`. Los componentes posteriores al intervalo quedan como sufijo sin restricción: la comparación SSI inspecciona el valor en la posición del rango y conserva la tupla completa para limitar conflictos a las filas que coinciden. `serializable_unique_secondary_ranges_detect_only_matching_phantoms` prueba un rango sobre el componente intermedio de una UNIQUE triple, con prefijo textual y sufijo sin restringir, e inserciones dentro/fuera; `serializable_composite_primary_key_ranges_detect_only_matching_phantoms` prueba el mismo patrón en una PK triple desde UPDATE que encuentra una fila y provoca `40001` ante un phantom dentro del rango, pero permite confirmar una inserción fuera.

La expansión de prefijos sigue limitada a 4096; solo se reconoce un componente de rango por firma y el rango requiere tipos enteros. Para el componente del rango se admiten varios intervalos unidos por OR cuando cada rama puede reducirse a rangos de esa misma columna; los prefijos deben ser igualdad/IN comunes fuera del OR. Los demás predicados no reconocidos conservan el fallback conservador. La misma función de rango compuesto alimenta PK y UNIQUE secundaria. Verificación: test focalizado y `tools/check.sh` (99 tests de servidor, 422 SQL, 19 storage; Clippy incluido), formato y diff-check pasaron. Siguiente: cubrir OR que distribuye predicados también sobre prefijos, varios componentes de rango y ciclos SSI con UPDATE/DELETE en UNIQUE secundaria; después revisar dependencias/locks sin clave identificable y los demás huecos RR/SSI.

## 2026-12-01 — OR distribuido sobre prefijos compuestos en SSI

El tracking de rangos compuestos expande filtros `AND`/`OR` a ramas DNF acotadas a 4096 y exige que cada rama tenga un prefijo igualdad/`IN` y un rango numérico reconocible; luego une las firmas de cada rama. Si una rama no puede analizarse o la expansión excede el límite, se conserva el fallback conservador por tabla. `serializable_composite_primary_key_ranges_detect_only_matching_phantoms` usa `(tenant_id = 7 AND bucket_id ∈ [10,20)) OR (tenant_id = 8 AND bucket_id ∈ [30,40))`, con suffix sin restringir; una inserción en la segunda rama aborta el ciclo con `40001` y otra fuera de ambas confirma.

La cobertura sigue limitada a un componente de rango por rama, tipos enteros y máximo 4096 ramas/firmas; predicados no reconocidos, joins y límites excedidos usan tracking amplio. `tools/check.sh` pasó (99 tests de servidor, 422 SQL, 19 storage; Clippy incluido), junto con formato y diff-check.

## 2026-12-01 — UPDATE sobre UNIQUE secundaria dentro de rangos SSI

`serializable_unique_secondary_ranges_track_updates_into_and_out_of_range` verifica el seguimiento de las claves UNIQUE secundaria anteriores y nuevas en un UPDATE concurrente: cambiar `score` de 25 a 15 dentro del rango leído forma el ciclo y aborta con `40001`; cambiarlo de 25 a 35 fuera del rango permite COMMIT. Esto confirma los cambios UPDATE, además de los INSERT phantom ya cubiertos.

La cobertura sigue siendo de una columna UNIQUE numérica y de DML identificado por PK. UNIQUE compuestas con varias restricciones solapadas, DELETE, filas sin PK y predicates/joins no reconocidos siguen pendientes. Verificación focalizada; `tools/check.sh` pasó (100 tests de servidor, 422 SQL, 19 storage; Clippy incluido), junto con formato y diff-check.

## 2026-12-01 — DELETE sobre UNIQUE secundaria dentro de rangos SSI

`serializable_unique_secondary_ranges_track_deletes_into_and_out_of_range` verifica que DELETE registre la firma UNIQUE secundaria anterior: borrar `score = 15` dentro del rango leído forma el ciclo y aborta con `40001`, mientras borrar `score = 25` fuera del rango permite COMMIT. Junto al test de UPDATE, confirma entradas y salidas por mutación además de INSERT phantom.

El alcance sigue limitado a UNIQUE numérica simple y filas identificadas por PK para la escritura; DELETE de filas sin clave, joins y predicates no reconocidos siguen pendientes. Verificación focalizada; `tools/check.sh` pasó (101 tests de servidor, 422 SQL, 19 storage; Clippy incluido), junto con formato y diff-check.

## 2026-12-01 — DELETE de UNIQUE compuesta dentro de rangos SSI

`serializable_composite_unique_ranges_track_deletes_into_and_out_of_range` verifica DELETE contra el tracking de una UNIQUE compuesta `(tenant, bucket, ordinal)`: liberar una tupla `('west', 15, 15)` dentro del rango de prefijo/rango leído forma el ciclo y aborta con `40001`; borrar `('west', 25, 25)` fuera del intervalo permite COMMIT. Esto amplía la cobertura previa de DELETE en UNIQUE simple.

Sigue pendiente DELETE en índices compuestos con columnas compartidas por varias restricciones, filas sin PK, predicados no reconocidos y otros huecos de SSI/RR. Test focalizado; `tools/check.sh` pasó (102 tests de servidor, 422 SQL, 19 storage; Clippy incluido), junto con formato y diff-check.

## 2026-12-01 — locks READ COMMITTED para rangos compuestos de identidad

`row_write_lock_targets_at` acepta ahora rangos numéricos compuestos cuando el filtro fija con igualdad/`IN` los componentes anteriores. La selección de filas sigue materializándose desde el snapshot inicial; tras esperar, READ COMMITTED reevalúa solo esas identidades completas y excluye las filas que dejaron de cumplir el predicado. `read_committed_composite_range_update_waits_and_limits_original_rows` reproducía que antes no se adquirían locks (0 frente a 2 esperados); ahora verifica espera, reevalúa dos filas tras un cambio concurrente y solo actualiza la restante, sin tocar otra partición lógica del prefijo.

La cobertura conserva el límite de 4096 filas y requiere clave PK/UNIQUE inmediata reconocible, prefijo igualdad/`IN` y un componente numérico de rango. Test focalizado; `tools/check.sh` pasó (103 tests de servidor, 422 SQL, 19 storage; Clippy incluido), junto con formato y diff-check.

## 2026-12-01 — DELETE READ COMMITTED por rango compuesto de UNIQUE

`read_committed_composite_range_delete_waits_and_limits_original_rows` cubre ahora una tabla sin PK identificada por UNIQUE compuesta `(tenant_id, bucket_id, sequence_id)`. Un DELETE por igualdad de prefijo y rango intermedio espera al DELETE concurrente de una fila objetivo; después del COMMIT, `RETURNING` solo devuelve la fila original restante y se conserva la fila de otro prefijo. La regresión prueba tanto locks sobre la identidad UNIQUE compuesta como la reevaluación restringida tras esperar.

El soporte sigue sujeto a una identidad PK/UNIQUE inmediata no nula y el límite de 4096 objetivos; sin clave reconocible o para predicados no materializables se mantienen los límites documentados. Test focalizado; `tools/check.sh` pasó (104 tests de servidor, 422 SQL, 19 storage; Clippy incluido), junto con formato y diff-check.

## 2026-12-01 — REPEATABLE READ aborta rangos compuestos concurrentemente modificados

`repeatable_read_composite_range_update_aborts_when_a_target_changes` verifica un UPDATE por rango intermedio identificado mediante una UNIQUE compuesta en una tabla sin PK. La transacción fija el snapshot, otra transacción cambia una de las dos filas objetivo y confirma; tras esperar, la primera aborta con `40001` y no publica la actualización de la fila restante. Esto demuestra el conflicto de fila en REPEATABLE READ para las identidades compuestas incorporadas al camino de locks.

La cobertura verifica UPDATE, sin extenderse a todos los predicados ni a filas sin PK/UNIQUE identificable. Test focalizado; `tools/check.sh` pasó (105 tests de servidor, 422 SQL, 19 storage; Clippy incluido), junto con formato y diff-check.

## 2026-12-01 — REPEATABLE READ aborta DELETE por rango compuesto

`repeatable_read_composite_range_delete_aborts_when_a_target_disappears` prueba DELETE en tabla sin PK y con identidad UNIQUE compuesta. La transacción fija snapshot y el rango incluye dos filas; otra transacción elimina una y confirma. Cuando la primera reanuda, aborta con `40001`; el DELETE de la fila restante no se publica y se conserva la fila de otro prefijo.

La cobertura de conflictos REPEATABLE READ abarca ahora UPDATE y DELETE por rango compuesto identificable; siguen pendientes predicados no materializables, filas sin PK/UNIQUE y otros huecos de concurrencia. Test focalizado; `tools/check.sh` pasó (106 tests de servidor, 422 SQL, 19 storage; Clippy incluido), junto con formato y diff-check.

## 2026-12-01 — UNIQUE diferida concurrente se valida al COMMIT

`concurrent_deferred_unique_inserts_are_checked_at_commit` abre dos transacciones READ COMMITTED, permite que ambas inserten la misma clave bajo `UNIQUE DEFERRABLE INITIALLY DEFERRED`, y verifica que la primera confirma y la segunda falla en COMMIT con `23505`, dejando intacta la fila ganadora y el estado de sesión idle. `concurrent_deferred_foreign_key_is_checked_at_commit` verifica el otro orden de conflicto: una transacción elimina el padre mientras otra inserta el hijo; tras confirmar el borrado, el COMMIT del hijo falla con `23503` y no publica la fila huérfana. Ambas prueban restricciones concurrentes tras combinar filas en tablas `PARTITION BY NONE`.

Es cobertura de UNIQUE y FK diferibles; no demuestra la resolución concurrente de todas las restricciones diferibles ni paridad transaccional PostgreSQL completa. Tras ambos casos, `tools/check.sh` pasó (108 tests de servidor, 422 SQL, 19 storage; Clippy incluido), junto con formato y diff-check.

## 2026-12-01 — `lock_timeout` para locks de fila

El servidor acepta `SET lock_timeout`/`SET SESSION lock_timeout`, `SET LOCAL lock_timeout`, `RESET lock_timeout` y `SHOW lock_timeout`; `current_setting('lock_timeout'[, missing_ok])` devuelve el valor efectivo para `missing_ok` booleano cuando es la proyección escalar directa. Valores en milisegundos, segundos, minutos u horas se muestran en milisegundos (o `0` si está desactivado). El ajuste LOCAL vive solo durante la transacción y respeta los rollback a savepoint. La espera temporizada de locks de fila termina con `55P03`; el test `lock_timeout_aborts_a_statement_waiting_for_a_unique_key` comprueba el valor mostrado antes y durante el override local, que el error deja la transacción abortada, y que `ROLLBACK TO SAVEPOINT` restaura los ajustes previos. `simple_query_returns_rows_over_postgres_wire` valida por wire `SHOW` y `current_setting` tras `SET`; también prueba `current_setting` con FROM. No se resuelven invocaciones anidadas, proyecciones mixtas ni ajustes distintos de `lock_timeout` en esta ruta. `ROLLBACK` completo también restaura el ajuste de sesión anterior; commit lo conserva.

Solo se temporizan los locks de fila del CRUD. Esperas por safe snapshots, locks de base de datos y cancelación PostgreSQL siguen fuera de esta implementación. `tools/check.sh` pasó (109 tests de servidor, 422 SQL, 19 storage; Clippy incluido), junto con formato y diff-check.

## 2026-12-01 — SET CONSTRAINTS conserva el modo IMMEDIATE

Se amplió `set_constraints_changes_fk_timing_and_checks_deferred_rows_retroactively`: además de la validación retroactiva, comprueba que tras cambiar UNIQUE o FK diferibles a IMMEDIATE, una inserción inválida posterior falla en esa sentencia con `23505` o `23503`, aborta la transacción y no publica sus filas al hacer ROLLBACK. Esto verifica el efecto temporal completo de `SET CONSTRAINTS` sobre escrituras posteriores.

La cobertura no resuelve el resto de SSI ni los límites de conflictos diferibles concurrentes documentados arriba. `tools/check.sh` pasó (108 tests de servidor, 422 SQL, 19 storage; Clippy incluido), junto con formato y diff-check.

## 2026-12-01 — SHOW de características de transacción

`SHOW transaction_isolation`, `SHOW transaction_read_only` y `SHOW transaction_deferrable` ahora reflejan el modo activo dentro de una transacción y los defaults configurados en sesión cuando no hay una transacción abierta. `transaction_modes_keep_repeatable_snapshot_and_enforce_read_only` comprueba `repeatable read`, `on`/`off` y que ROLLBACK restaura la lectura del default `read committed`.

Esto expone solo esos tres parámetros mediante SHOW; `current_setting` para ellos y los parámetros `default_transaction_*` siguen pendientes. Verificación: test focalizado; `tools/check.sh` pasó (109 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), junto con formato y diff-check.

## 2026-12-01 — `current_setting` para modos y defaults transaccionales

`current_setting` ahora devuelve los valores dinámicos de `transaction_isolation`, `transaction_read_only`, `transaction_deferrable` y sus tres `default_transaction_*` asociados. Admite las formas cualificadas `pg_catalog.current_setting` y el segundo argumento booleano `missing_ok`; para los parámetros conocidos, `true` y `false` producen el mismo valor. La ruta cubre proyección escalar sin FROM y proyección directa con FROM, tanto en el snapshot de la sesión como en la transacción activa. `transaction_modes_keep_repeatable_snapshot_and_enforce_read_only` verifica modos activos y defaults configurados; `simple_query_returns_rows_over_postgres_wire` comprueba la lectura por wire.

El reconocedor solo gestiona estos parámetros transaccionales y `lock_timeout`; otras configuraciones siguen la ruta actual de qdb-sql y no tienen paridad general de `missing_ok`. Verificación: `cargo test -p qdb-server transaction_modes_keep_repeatable_snapshot_and_enforce_read_only`; `cargo test -p qdb-server simple_query_returns_rows_over_postgres_wire`; `tools/check.sh` pasó (109 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), junto con formato y diff-check.

## 2026-12-01 — SET y SET LOCAL de defaults de transacción

`SET [SESSION|LOCAL]` y `RESET` ahora manejan `default_transaction_isolation`, `default_transaction_read_only` y `default_transaction_deferrable`. Los cambios de sesión dentro de una transacción se confirman con COMMIT y se descartan con ROLLBACK; los cambios LOCAL restauran el valor de sesión al cerrar la transacción y se revierten al volver a un SAVEPOINT anterior. `SHOW` y `current_setting` exponen los defaults efectivos, y un nuevo BEGIN toma el aislamiento confirmado. El estado local se incluye en snapshots de SAVEPOINT. PostgreSQL documenta que SET revierte con la transacción y SET LOCAL dura hasta COMMIT/ROLLBACK ([SET](https://www.postgresql.org/docs/current/sql-set.html)).

`default_transaction_settings_follow_set_local_savepoint_and_rollback_scope` cubre cambios fuera/dentro de transacción, rollback, rollback a savepoint, precedencia SET + SET LOCAL, RESET y el modo adoptado por el siguiente BEGIN. `simple_query_returns_rows_over_postgres_wire` verifica el comando SET y que el valor se ve por wire. Verificación: test focalizado; `cargo test -p qdb-server simple_query_returns_rows_over_postgres_wire`; `tools/check.sh` pasó (110 tests de servidor, 422 SQL, 19 storage y crates restantes; Clippy incluido), junto con formato y diff-check.

## 2026-12-01 — `lock_timeout` por adquisición de fila

La espera de un conjunto de row locks ahora los adquiere en orden estable y reinicia el plazo para cada clave. Antes se compartía un único deadline por sentencia. `lock_timeout_is_applied_per_row_lock_acquisition` reproduce tres transacciones con dos locks bloqueados en secuencia; cada espera dura 5,2 s con límite de 10 s y el waiter confirma tras 10,4 s acumulados. Los tests existentes de deadlock `40P01` y timeout `55P03` siguen pasando.

La corrección se limita a locks de fila que el ejecutor puede identificar; tablas sin PK ni UNIQUE siguen sin identidad estable para re-evaluar DML concurrente. Próxima unidad: diseñar una identidad transaccional segura para esas filas antes de ampliar locks/merge a UPDATE/DELETE sin clave. Verificación: `tools/check.sh` pasó (111 tests de servidor, 422 SQL, 19 storage, 3 types y crates restantes; Clippy incluido), junto con formato y diff-check.


## 2026-12-01 — locks de fila con predicados no clave

READ COMMITTED ahora descubre las filas seleccionadas por cualquier predicado que el ejecutor pueda evaluar y adquiere sus locks usando PK o UNIQUE inmediata como identidad, aunque el WHERE no mencione esas columnas; también materializa DML sin WHERE hasta el límite de 4096 filas. Tras esperar, refresca el snapshot y limita la reevaluación a las identidades capturadas, por lo que un predicado sobre otra columna puede seguir coincidiendo tras el cambio concurrente. `read_committed_update_locks_rows_selected_by_non_key_predicate` comprueba la espera y la reevaluación de `value > 0`; `read_committed_update_waits_and_reevaluates_primary_key_predicate` conserva la cobertura de predicados que dejan de coincidir.

Los locks liberados pasan primero a un waiter registrado para que un INSERT nuevo no reutilice la clave antes de que este refresque el snapshot; `released_row_lock_is_handed_to_an_existing_waiter` comprueba la transferencia y el timeout del siguiente contender. La clave de identidad que cambia mientras el waiter espera sigue sin poder remapearse de forma segura solo a partir de valores: DELETE + INSERT puede producir una fila indistinguible de UPDATE. Próxima tarea: conservar el vínculo de fila a través del historial de mutaciones transaccionales para cubrir este caso y las tablas sin PK ni UNIQUE. Verificación: `cargo test -p qdb-server read_committed_update_locks_rows_selected_by_non_key_predicate`; `cargo test -p qdb-server read_committed_update_waits_and_reevaluates_primary_key_predicate`; `tools/check.sh` pasó (113 tests de servidor, 422 SQL, 19 storage, 3 types y crates restantes; Clippy incluido), junto con formato y diff-check.

## 2026-12-01 — Identidad transaccional efímera para tablas sin clave

Se añadió un registro en memoria de IDs por versión nativa de tabla para conservar identidad de filas `PARTITION BY NONE` sin PK/UNIQUE sin alterar archivos QuestDB. Los IDs acompañan snapshots, cambios INSERT/DELETE, merges de escrituras disjuntas y SAVEPOINT; si la cantidad/alineación de filas ya no se puede demostrar, se descarta el seguimiento. READ COMMITTED puede bloquear hasta 4096 filas seleccionadas por cualquier predicado evaluable usando esos IDs, refrescar y reevaluar solo esas filas; `read_committed_update_locks_unkeyed_rows_and_reevaluates_predicate` prueba espera, cambio concurrente y exclusión de un INSERT phantom; `read_committed_merges_append_only_writes_without_primary_key` prueba merge disjunto, concurrencia de UPDATE/DELETE y conflicto solapado; `savepoint_restores_unkeyed_transaction_row_identity_history` prueba rollback del historial de IDs.

Los IDs son volátiles y no se escriben en disco. El caché compara también las filas, y está acotado a 64 MiB estimados, 1.000.000 de IDs y 8192 versiones; tras expulsión, sobrepasar esos límites, cambios externos o una mutación que desalineó filas, no se presume identidad. Sigue pendiente remapear de forma segura una PK/UNIQUE que cambia concurrentemente, aplicar esperas por identidad efímera también a REPEATABLE READ/SERIALIZABLE, y completar SSI/phantoms y los demás casos PostgreSQL. Verificación focalizada: `cargo test -p qdb-server read_committed_update_locks_unkeyed_rows_and_reevaluates_predicate`; `cargo test -p qdb-server read_committed_merges_append_only_writes_without_primary_key`; `cargo test -p qdb-server savepoint_restores_unkeyed_transaction_row_identity_history`. Próxima unidad: REPEATABLE READ para tablas sin PK/UNIQUE, con espera por identidad de fila y aborto `40001` tras cambio concurrente. `tools/check.sh` pasó: 115 tests de servidor + 2 HTTP + 2 fixture CLI, 422 SQL, 19 storage, 3 types y Clippy; `cargo fmt --all` y `git diff --check` también pasaron.


## 2026-12-01 — REPEATABLE READ en tablas sin identidad de esquema

REPEATABLE READ usa los IDs efímeros para bloquear filas en tablas `PARTITION BY NONE` sin PK/UNIQUE. Tras esperar compara la versión conservada con la confirmada y devuelve `40001` si cambió o desapareció la misma fila, manteniendo el snapshot; los cambios disjuntos se pueden combinar al commit. `repeatable_read_waits_and_merges_or_rejects_unkeyed_row_writes` prueba ambos caminos.

La identidad depende del caché acotado y de historial disponible en este proceso; no se extiende a SSI preciso sobre tablas sin clave ni al remapeo de una PK/UNIQUE que cambia durante la espera. Próxima unidad: seguir la misma fila cuando cambia su PK/UNIQUE, conservando el lock y reevaluando el predicado por ID. Verificación focalizada: `cargo test -p qdb-server repeatable_read_waits_and_merges_or_rejects_unkeyed_row_writes`. `tools/check.sh` pasó: 116 tests de servidor + 2 HTTP + 2 fixture CLI, 422 SQL, 19 storage, 3 types y Clippy; `cargo fmt --all` y `git diff --check` pasaron.


## 2026-12-01 — READ COMMITTED remapea filas tras cambios de clave

El registro efímero también se mantiene para tablas con PK o UNIQUE y sirve de identidad auxiliar al esperar locks. Tras refrescar, si cambió el valor de la clave elegida para bloquear, el waiter reconstruye el target usando la clave actual de la misma fila por ID; las filas borradas se descartan y no se confunden con INSERT que reutiliza la clave anterior. `read_committed_waiter_follows_row_when_primary_key_changes_and_is_reused` cubre PK y reutilización del valor antiguo; `read_committed_waiter_follows_row_when_unique_key_changes_and_is_reused` cubre UNIQUE secundaria.

El remapeo usa IDs solo cuando la versión de tabla está en el caché validado y acotado; de lo contrario se conserva el comportamiento conservador. `tools/check.sh` pasó: 118 tests de servidor + 2 HTTP + 2 fixture CLI, 422 SQL, 19 storage, 3 types y Clippy; `cargo fmt --all` y `git diff --check` pasaron. Próxima unidad: completar SSI para tablas sin PK, incluyendo rangos y phantoms bajo SERIALIZABLE.


## 2026-12-01 — SSI por UNIQUE en tablas sin PK

SERIALIZABLE captura el antes/después de tablas sin PK usando los IDs transaccionales y registra cambios por fila junto con las claves UNIQUE secundaria anteriores y nuevas. Las lecturas puntuales y rangos numéricos sobre UNIQUE pueden ahora formar dependencias precisas sin degradar a conflicto de tabla. `serializable_unique_points_track_writes_without_primary_key` verifica UPDATE coincidente, lectura no coincidente y phantom INSERT coincidente; `serializable_unique_ranges_track_phantoms_without_primary_key` verifica inserciones dentro/fuera del rango y UPDATE que mueve una clave al rango.

Cuando no existe PK ni UNIQUE reconocible, SSI conserva lectura amplia de tabla para no perder phantoms; puede abortar transacciones independientes que PostgreSQL permitiría. El caché de IDs no disponible también recurre al camino conservador. Próxima unidad: predicados SSI evaluables en tablas sin ningún índice único, acotando el conflicto por filas actuales y preservando detección de phantoms. `tools/check.sh` pasó: 120 tests de servidor + 2 HTTP + 2 fixture CLI, 422 SQL, 19 storage, 3 types y Clippy; `cargo fmt --all` y `git diff --check` pasaron.

## 2026-12-01 — SSI por igualdad en heap sin índices

Las lecturas SERIALIZABLE con igualdad o `IN` sobre columnas sin PK/UNIQUE registran puntos de predicado por columna y valor. Los cambios de filas publican las claves anteriores y nuevas de cada columna, así que UPDATE coincidente y INSERT phantom producen dependencias SSI; un UPDATE de otra fila que no comparte esos valores puede confirmarse sin falso conflicto. `serializable_equality_predicates_track_heap_writes_without_indexes` cubre los tres caminos en una tabla sin claves ni índices. Rangos y expresiones/predicados no reconocidos siguen en el fallback de tabla para no omitir phantoms.

Se añadieron rangos enteros de una columna sin índice (incluidos límites exclusivos/inclusivos) como predicados de SSI; se comparan con valores anteriores/nuevos escritos, detectando phantoms dentro del intervalo y dejando pasar inserciones fuera. `serializable_numeric_ranges_track_unindexed_heap_phantoms` cubre phantoms dentro/fuera, UPDATE que mueve valores hacia dentro/fuera y DELETE de filas dentro/fuera. Para que DELETE conserve su identidad, las filas sin clave ahora reciben IDs efímeros antes de ejecutar la mutación. Las conjunciones/DNF de igualdades y `IN` sobre varias columnas sin índice ahora se guardan como tuplas de predicado y las escrituras incluyen la firma completa de sus filas anteriores/nuevas; así se detecta el phantom coincidente sin abortar por compartir solo una columna. `serializable_composite_points_track_heap_rows_without_false_column_conflicts` prueba ambos resultados. La expansión se limita a 4096 tuplas y el caso no reconocible conserva el fallback. Se añadió la misma precisión para una conjunción de igualdad en prefijo y rango entero sin índice: `serializable_composite_prefix_ranges_track_unindexed_heap_phantoms` verifica phantom dentro/fuera, prefijos `IN`, ramas OR DNF, límites inclusivo/exclusivo, y UPDATE/DELETE dentro y fuera; el orden físico pone la columna de rango antes del prefijo de igualdad. `serializable_multiple_unindexed_ranges_track_matching_phantoms` cubre conjunciones de rangos enteros en varios componentes: INSERT, UPDATE y DELETE solo forman conflicto cuando la fila cumple todos los intervalos, con límites inclusivos/exclusivos. `serializable_real_ranges_track_unindexed_float_phantoms` añade rangos SSI por columna para `FLOAT` y `DOUBLE`, con límites convertidos a la precisión del tipo, phantoms dentro, exclusión fuera y límites inclusivo/exclusivo; un valor NaN escrito causa conflicto conservador. Próxima unidad: rangos temporales y predicados de texto no indexados. Verificación focalizada: `cargo test -p qdb-server serializable_numeric_ranges_track_unindexed_heap_phantoms`; `tools/check.sh` pasó: 126 tests de servidor + 2 HTTP + 2 fixture CLI, 422 SQL, 19 storage, 3 types y Clippy; `cargo fmt --all` y `git diff --check` pasaron.


## 2026-12-02 — rangos temporales SSI en heap sin índices

SERIALIZABLE registra rangos de DATE y TIMESTAMP en columnas sin índice usando los mismos parseadores de literales y las unidades del ejecutor (milisegundos para DATE, microsegundos para TIMESTAMP). `serializable_temporal_ranges_track_unindexed_date_and_timestamp_phantoms` verifica phantoms dentro/fuera de los intervalos y confirmación de transacciones. La prueba también encontró que `sql_cmp` intentaba convertir textos ISO-8601 a número antes de llegar al comparador temporal; ahora los tags DATE/TIMESTAMP usan sus parseadores temporales propios.

Los rangos de texto y los predicados no reconocidos siguen en fallback conservador por tabla. No se declara paridad SSI completa. Verificación focalizada: `cargo test -p qdb-server serializable_temporal_ranges_track_unindexed_date_and_timestamp_phantoms` y `cargo test -p qdb-sql where_temporal_cast_comparisons_match_questdb`. `tools/check.sh` pasó: 127 tests de servidor + 2 HTTP + 2 CLI, 422 SQL, 19 storage, 3 types y Clippy; `cargo fmt --all` y `git diff --check` pasaron. Próxima unidad: predicados de texto SSI no indexados.


## 2026-12-02 — prefijos LIKE en SSI sobre heap sin índices

SERIALIZABLE registra `LIKE 'literal%'` cuando el patrón tiene solo un `%` final, sin `_`, `%` internos ni backslash, en columnas STRING, SYMBOL y VARCHAR. La escritura compara valores anteriores y nuevos por prefijo; `serializable_text_predicates_track_unindexed_phantoms` verifica el phantom que coincide y una inserción fuera del prefijo en un ciclo que confirma o aborta según corresponde. Los LIKE con comodines adicionales, patrones dinámicos y búsquedas case-insensitive conservan el fallback amplio por tabla.

`cargo test -p qdb-server serializable_text_predicates_track_unindexed_phantoms` y `tools/check.sh` pasaron: 128 tests de servidor + 2 HTTP + 2 CLI, 422 SQL, 19 storage, 3 types y Clippy; `cargo fmt --all` y `git diff --check` pasaron. Próxima unidad: ampliar cobertura de predicados de texto solo cuando se pueda mantener una comparación segura respecto a la semántica SQL.


## 2026-12-02 — LIKE literal exacto en SSI de heap

Se añadió precisión para `LIKE 'literal'` cuando el patrón no contiene `%`, `_` ni backslash. Se representa como punto textual en SERIALIZABLE y se combina con otros puntos dentro de tuplas compuestas; los casos no exactos continúan con el camino de prefijos o el fallback conservador. La prueba `serializable_text_predicates_track_unindexed_phantoms` ahora cubre phantoms coincidentes y fuera del rango tanto para `LIKE 'al%'` como para `LIKE 'alice'`. `tools/check.sh` pasó: 128 tests de servidor + 2 HTTP + 2 CLI, 422 SQL, 19 storage, 3 types y Clippy; formato y diff-check pasaron.


## 2026-12-02 — rangos lexicográficos de texto en SSI de heap

Para columnas STRING, SYMBOL y VARCHAR sin índice, SERIALIZABLE ahora conserva límites textuales de `=`, `<`, `<=`, `>` y `>=`, además de `BETWEEN` y conjunciones/OR reconocibles. La comparación usa el orden de cadenas del ejecutor SQL. `serializable_text_predicates_track_unindexed_phantoms` comprueba una conjunción con límite inferior inclusivo y superior exclusivo, detectando el phantom dentro del intervalo y permitiendo confirmar una inserción fuera. Los patrones LIKE exactos y prefijos simples siguen cubiertos por sus reglas específicas; los demás patrones mantienen el fallback conservador. `cargo test -p qdb-server serializable_text_predicates_track_unindexed_phantoms` y `tools/check.sh` pasaron: 128 tests de servidor + 2 HTTP + 2 CLI, 422 SQL, 19 storage, 3 types y Clippy; formato y diff-check pasaron.


## 2026-12-02 — rangos textuales compuestos en SSI de heap

Las conjunciones/DNF con rangos en dos o más columnas de texto STRING, SYMBOL o VARCHAR ahora se guardan como una tupla de intervalos y se comparan contra la firma completa de fila. Esto evita conflictos falsos cuando una escritura cae en el rango de una columna, pero queda fuera del rango de otra. `serializable_text_predicates_track_unindexed_phantoms` prueba inserciones coincidentes y fuera de una conjunción de rangos textuales, junto con los casos LIKE exacto/prefijo y los rangos simples. Los rangos compuestos mixtos de texto y otros tipos siguen pendientes y conservan el fallback seguro. `cargo test -p qdb-server serializable_text_predicates_track_unindexed_phantoms` y `tools/check.sh` pasaron: 128 tests de servidor + 2 HTTP + 2 CLI, 422 SQL, 19 storage, 3 types y Clippy; formato y diff-check pasaron.


## 2026-12-02 — rangos mixtos texto + entero en SSI de heap

Las ramas DNF que combinan rangos textuales con rangos numéricos, DATE/TIMESTAMP o reales finitos se pueden guardar ahora como una sola firma compuesta tipada. La escritura se considera phantom solo si su fila satisface todos los componentes reconocidos. `serializable_mixed_text_integer_ranges_track_heap_phantoms` verifica coincidencia de ambos rangos, y que quedar fuera del intervalo entero o del textual evita el aborto. Las combinaciones texto+real usan la misma ruta tipada, pero quedan pendientes pruebas específicas; los casos no reconocidos conservan el fallback. `cargo test -p qdb-server serializable_mixed_text_integer_ranges_track_heap_phantoms` y `tools/check.sh` pasaron: 129 tests de servidor + 2 HTTP + 2 CLI, 422 SQL, 19 storage, 3 types y Clippy; formato y diff-check pasaron.


## 2026-12-02 — rangos mixtos texto + reales en SSI de heap

La firma compuesta tipada cubre ahora también ciclos SSI que combinan texto, FLOAT y DOUBLE. `serializable_mixed_text_real_ranges_track_heap_phantoms` verifica un phantom coincidente y que quedar fuera del intervalo textual, FLOAT o DOUBLE permite confirmar. Los valores FLOAT se comparan tras la conversión a precisión de 32 bits que usa su comparador; los límites no finitos siguen sin convertirse en rangos precisos. `cargo test -p qdb-server serializable_mixed_text_real_ranges_track_heap_phantoms` y `tools/check.sh` pasaron: 130 tests de servidor + 2 HTTP + 2 CLI, 422 SQL, 19 storage, 3 types y Clippy; formato y diff-check pasaron.


## 2026-12-03 — UPDATE/DELETE disjuntos con COMMIT invertido por PostgreSQL Wire

`pgwire::tests::disjoint_update_and_delete_commit_in_reverse_order_over_postgres_wire` abre dos sesiones Wire y comienza ambas transacciones antes de modificar filas distintas. Una ejecuta UPDATE parametrizado; la otra hace DELETE parametrizado. La transacción del DELETE confirma primero y la del UPDATE después. Tras cerrar ambas conexiones y reabrir la tabla nativa, el UPDATE aparece, la fila borrada falta y la fila restante no cambió. La prueba focalizada y `RUST_TEST_THREADS=1 tools/check.sh` pasaron con 186 pruebas de servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy; formato y `git diff --check` pasaron. Próxima unidad: conflicto concurrente UNIQUE sobre PostgreSQL Wire.


## 2026-12-03 — conflicto concurrente UNIQUE por PostgreSQL Wire

`pgwire::tests::concurrent_unique_insert_waits_over_wire_until_owner_commit_or_rollback` prueba dos sesiones que insertan la misma clave UNIQUE: la sesión en espera recibe `23505` tras COMMIT del dueño, o continúa y confirma después de su ROLLBACK. La reapertura confirma las filas persistidas. `RUST_TEST_THREADS=1 tools/check.sh` pasó con 187 pruebas de servidor y las suites HTTP, CLI, SQL, storage, types y Clippy; formato y diff-check pasaron. Próxima unidad: UPDATE frente a INSERT sobre una clave UNIQUE.


## 2026-12-03 — UPDATE e INSERT concurrentes sobre clave UNIQUE por PostgreSQL Wire

`pgwire::tests::unique_update_conflicts_with_concurrent_insert_over_postgres_wire` comprueba la espera de un INSERT por la clave reservada por UPDATE: el COMMIT del UPDATE produce `23505`; su ROLLBACK libera la clave para el INSERT. La tabla se reabre y verifica los valores. `RUST_TEST_THREADS=1 tools/check.sh` pasó con 188 pruebas de servidor y el resto de suites en verde; formato y diff-check pasaron. Próxima unidad: DELETE frente a reutilización concurrente de clave UNIQUE.


## 2026-12-03 — DELETE e INSERT concurrentes sobre clave UNIQUE por PostgreSQL Wire

`pgwire::tests::unique_delete_coordinates_with_concurrent_key_reuse_over_postgres_wire` comprueba que INSERT espera mientras otra transacción borra la fila con esa clave. DELETE confirmado permite reutilizarla; DELETE revertido hace que INSERT falle con `23505`. La reapertura comprueba la fila nueva y la fila restaurada sin asumir orden físico. `RUST_TEST_THREADS=1 tools/check.sh` pasó con 189 pruebas de servidor y el resto de suites en verde; formato y diff-check pasaron. Próxima unidad: timeout `lock_timeout` al esperar una clave UNIQUE.


## 2026-12-03 — `lock_timeout` de clave UNIQUE por PostgreSQL Wire

`pgwire::tests::unique_key_lock_timeout_aborts_wire_transaction_until_rollback` configura `lock_timeout = '20ms'` por Wire frente a una clave que otra sesión mantiene reservada. El INSERT recibe `55P03`; otra sentencia devuelve `25P02` hasta ROLLBACK. Tras revertir el dueño, la sesión recuperada inserta y confirma; la reapertura verifica la fila persistida. `RUST_TEST_THREADS=1 tools/check.sh` pasó con 190 pruebas de servidor; formato y diff-check pasaron. Próxima unidad: `SET LOCAL lock_timeout` con savepoints.


## 2026-12-03 — alcance de `SET LOCAL lock_timeout` y savepoints por PostgreSQL Wire

`pgwire::tests::local_lock_timeout_follows_savepoint_scope_over_postgres_wire` comprueba `current_setting` con savepoints anidados: 1000ms, 2000ms, restauración a 1000ms y después a 20ms tras `ROLLBACK TO`. Un `SET LOCAL` sobrevive a RELEASE, mientras COMMIT y ROLLBACK restauran el valor de sesión. `RUST_TEST_THREADS=1 tools/check.sh` pasó con 191 pruebas de servidor; formato y diff-check pasaron. Próxima unidad: timeout de UPDATE esperando un lock de fila.


## 2026-12-03 — timeout de lock de fila en UPDATE por PostgreSQL Wire

`pgwire::tests::row_update_lock_timeout_is_atomic_and_recovers_over_postgres_wire` ejecuta un UPDATE multirregistro mientras otra sesión conserva uno de sus locks de fila. Recibe `55P03`, luego `25P02`; `ROLLBACK TO SAVEPOINT` recupera la transacción y una consulta comprueba que el UPDATE fallido no dejó cambios parciales. Tras revertir el dueño, el reintento confirma las dos filas. `RUST_TEST_THREADS=1 tools/check.sh` pasó con 192 pruebas de servidor; formato y diff-check pasaron. Próxima unidad: el mismo timeout mediante Parse/Bind/Execute.


## 2026-12-03 — timeout de fila en Parse/Bind/Execute por PostgreSQL Wire

`pgwire::tests::extended_query_row_lock_timeout_aborts_until_sync_and_rollback` prepara un UPDATE parametrizado y fuerza el timeout mientras otra sesión conserva el lock. Execute devuelve `55P03`, mensajes posteriores del pipeline se descartan hasta Sync y la transacción queda fallida. Tras `ROLLBACK TO SAVEPOINT`, `current_setting` confirma que `SET LOCAL` restaurado sigue en 20ms; al volver al savepoint exterior retorna a 2000ms. El statement se reejecuta después de liberar el lock, confirma ambas filas y sobrevive a la reapertura. `RUST_TEST_THREADS=1 tools/check.sh` pasó con 193 pruebas de servidor; formato y diff-check pasaron. Próxima unidad: reevaluación de predicado READ COMMITTED tras espera Wire.


## 2026-12-03 — reevaluación READ COMMITTED de UPDATE concurrente por PostgreSQL Wire

`pgwire::tests::read_committed_update_reevaluates_predicate_after_wire_wait` comprueba dos desenlaces para un UPDATE que espera una fila: después del COMMIT del dueño, el cambio hace que el predicado ya no coincida y devuelve `UPDATE 0`; después de su ROLLBACK, la fila sigue coincidiendo y devuelve `UPDATE 1`. La reapertura verifica los valores finales 10 y 20. La prueba focalizada y `RUST_TEST_THREADS=1 tools/check.sh` pasaron con 194 pruebas de servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy; `cargo fmt --all -- --check` y `git diff --check` pasaron. Próxima unidad: probar por Wire un UPDATE concurrente bajo REPEATABLE READ, que tras esperar detecte el cambio confirmado, devuelva `40001`, mantenga la transacción fallida hasta ROLLBACK y deje verificadas las filas tras reapertura; no avanzar a WAL.


## 2026-12-03 — fallo de serialización REPEATABLE READ por PostgreSQL Wire

`pgwire::tests::repeatable_read_update_wait_returns_serialization_failure_over_wire` comprueba que un UPDATE espera el lock, y tras el COMMIT del dueño detecta que la fila cambió desde su snapshot y responde `40001`. La sesión queda fallida (`25P02`) hasta ROLLBACK; después observa el valor confirmado, actualiza en una transacción nueva y la reapertura conserva el resultado. Prueba focalizada y `RUST_TEST_THREADS=1 tools/check.sh` pasaron con 195 pruebas de servidor; las suites HTTP, CLI, SQL, storage y types y Clippy también pasaron. `cargo fmt --all -- --check` y `git diff --check` pasaron. Próxima unidad: probar por Wire un DELETE concurrente bajo REPEATABLE READ cuando la fila objetivo desaparece; no avanzar a WAL.


## 2026-12-03 — fallo de serialización REPEATABLE READ en DELETE por PostgreSQL Wire

`pgwire::tests::repeatable_read_delete_wait_returns_serialization_failure_over_wire` toma el snapshot antes de que otra sesión elimine la fila. El DELETE concurrente espera y, tras el COMMIT, devuelve SQLSTATE `40001`; la transacción requiere ROLLBACK (`25P02` en el intento intermedio). Después, el snapshot nuevo ve cero filas, el reintento responde `DELETE 0` y la reapertura de la tabla nativa confirma que la fila sigue ausente. La regresión focalizada pasó; el chequeo inicial del estado previo pasó con 195 pruebas de servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: ampliar cobertura de DELETE concurrente en `REPEATABLE READ` con una fila que cambia pero sigue coincidiendo con el predicado; no avanzar a WAL.

## 2026-12-03 — fallo de serialización REPEATABLE READ si la fila del DELETE cambió por Wire

`pgwire::tests::repeatable_read_delete_wait_fails_if_target_changed_over_wire` conserva un snapshot donde `value=0`; otra transacción cambia el valor a 10 y confirma. El DELETE bloqueado usa `value >= 0`, por lo que la fila todavía satisface el predicado actualizado, pero la diferencia respecto al snapshot devuelve `40001`. La sesión queda fallida hasta ROLLBACK; el valor 10 sigue visible, un DELETE nuevo elimina la fila y la reapertura confirma el resultado. La prueba focalizada pasó. `RUST_TEST_THREADS=1 tools/check.sh` pasó con 197 pruebas de servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy; `cargo fmt --all -- --check` y `git diff --check` pasaron. Próxima unidad: cubrir por Wire la reevaluación de un DELETE en READ COMMITTED después de esperar el lock, en los desenlaces de COMMIT y ROLLBACK del dueño; no avanzar a WAL.

## 2026-12-03 — reevaluación READ COMMITTED de DELETE concurrente por PostgreSQL Wire

`pgwire::tests::read_committed_delete_reevaluates_predicate_after_wire_wait` verifica ambos desenlaces de un DELETE bloqueado: si el dueño confirma `value=10`, el predicado `value=0` ya no coincide y la sentencia devuelve `DELETE 0`; si el dueño revierte, devuelve `DELETE 1`. La reapertura confirma que queda la fila confirmada por el dueño en el primer caso y ninguna fila en el segundo. La prueba focalizada pasó. `RUST_TEST_THREADS=1 tools/check.sh` pasó con 198 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy; `cargo fmt --all -- --check` y `git diff --check` pasaron. Próxima unidad: ejercitar por Wire un DELETE de varias filas con una espera concurrente, confirmando que el conjunto afectado se limita a los objetivos originales y no absorbe filas insertadas después; no avanzar a WAL.

## 2026-12-03 — DELETE READ COMMITTED multirregistro excluye inserciones concurrentes por Wire

`pgwire::tests::read_committed_multirow_delete_wait_excludes_later_matching_insert_over_wire` bloquea un DELETE cuyo predicado original selecciona dos filas; el dueño actualiza la primera y agrega una tercera fila que también satisface el predicado. Al confirmar el dueño, el DELETE reevaluado elimina solo la segunda fila original (`DELETE 1`) y la reapertura conserva la fila actualizada y la inserción nueva. El caso descubrió que el registro de identidad calculaba filas eliminadas usando un SELECT del SQL reescrito —que el parser no admitía consistentemente— y que podía incluir filas ajenas. Ahora alinea los IDs comparando las filas pre y post mutación, y al refrescar objetivos usa la identidad nativa de respaldo cuando el merge renueva IDs transaccionales. Pasaron las pruebas focalizadas del nuevo caso, el DELETE de rango compuesto y las escrituras append-only; `RUST_TEST_THREADS=1 tools/check.sh` pasó con 199 pruebas de servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. `cargo fmt --all -- --check` y `git diff --check` pasaron. Próxima unidad: ampliar cobertura de `DELETE ... RETURNING` concurrente por Wire para validar las filas devueltas además del contador; no avanzar a WAL.

## 2026-12-03 — RETURNING en DELETE multirregistro tras espera Wire

Amplié `pgwire::tests::read_committed_multirow_delete_returning_wait_excludes_later_insert_over_wire` para enviar `DELETE ... WHERE value = 0 RETURNING id` en el caso concurrente de varias filas. La sesión dueña actualiza id=1 e inserta id=3 con el predicado coincidente; tras su COMMIT, la sentencia bloqueada devuelve `DELETE 1` y exactamente la fila id=2. La tabla reabierta conserva id=1 actualizado e id=3 insertado, confirmando que RETURNING y la mutación comparten el conjunto original de objetivos. Pasaron la prueba focalizada y `RUST_TEST_THREADS=1 tools/check.sh` con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy; formato y diff-check pasaron. Próxima unidad: comprobar `DELETE ... RETURNING` por Wire cuando el dueño revierte el cambio que bloqueaba la fila, incluida la fila retornada y persistencia; no avanzar a WAL.

## 2026-12-03 — RETURNING tras COMMIT y ROLLBACK concurrentes en DELETE por Wire

Amplié `pgwire::tests::read_committed_delete_returning_wait_orders_composite_rows_across_transactions_over_wire` con dos desenlaces. Si el dueño confirma el cambio de la primera fila e inserta otra coincidencia, el DELETE bloqueado devuelve solo id=2 y deja intacta la inserción id=3. Si el dueño revierte el cambio que retenía el lock, `DELETE ... RETURNING id` elimina y devuelve id=3. La reapertura confirma el estado persistido después de ambos commits. La prueba focalizada y el chequeo final pasaron: `RUST_TEST_THREADS=1 tools/check.sh` ejecutó 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: ejercitar `DELETE ... RETURNING` con múltiples columnas y una clave compuesta para validar la forma de las filas retornadas; no avanzar a WAL.

## 2026-12-03 — RETURNING multicolumna con clave compuesta en DELETE concurrente Wire

Amplié `pgwire::tests::read_committed_delete_returning_wait_orders_composite_rows_across_transactions_over_wire` para usar la clave primaria compuesta `(tenant_id, id)` y comprobar los tres campos de `RETURNING` en los dos desenlaces. Tras el COMMIT, retorna `(1, 2, 0)` y excluye la inserción concurrente; tras el ROLLBACK, retorna `(1, 3, 0)`. La reapertura confirma que solo quedan `(1, 1, 10)` y las escrituras tienen el resultado esperado. La prueba focalizada pasó. `RUST_TEST_THREADS=1 tools/check.sh` pasó en la revisión final con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy; también pasaron formato y diff-check. Próxima unidad: comprobar `DELETE ... RETURNING` de una clave compuesta cuando dos filas originales coinciden pero solo una permanece tras reevaluar; no avanzar a WAL.


## 2026-12-03 — RETURNING vacío cuando ningún objetivo original sigue coincidiendo

La cobertura pendiente de reevaluar dos filas originales ya estaba probada en `pgwire::tests::read_committed_delete_returning_wait_orders_composite_rows_across_transactions_over_wire`: empieza con id=1 e id=2 coincidentes, el dueño cambia id=1 e inserta id=3, y RETURNING contiene solo `(1, 2, 0)`. Amplié ese mismo test con un desenlace adicional en una tabla de PK compuesta. El DELETE bloquea dos filas originales; el dueño actualiza ambas para que ya no coincidan e inserta una tercera que sí coincide. Tras COMMIT, la sentencia devuelve `DELETE 0` y cero DataRow; la inserción queda persistida y excluida de RETURNING. La prueba focalizada pasó. `RUST_TEST_THREADS=1 tools/check.sh` pasó en la revisión final con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy; también pasaron formato y diff-check. Próxima unidad: comprobar el orden de varias filas en `DELETE ... RETURNING` con clave compuesta y espera concurrente; no avanzar a WAL.

## 2026-12-03 — orden de varias filas en RETURNING tras espera concurrente

Amplié `pgwire::tests::read_committed_delete_returning_wait_orders_composite_rows_across_transactions_over_wire` con un caso donde tres objetivos originales de PK compuesta coinciden y el dueño cambia uno antes de confirmar. El DELETE reevaluado devuelve `DELETE 2` y las filas `(1, 8, 0)`, `(1, 9, 0)` en orden de almacenamiento; la fila actualizada queda y ambas eliminadas no aparecen tras reabrir la tabla nativa. Pasaron la prueba focalizada, `cargo fmt --all -- --check`, `git diff --check` y `RUST_TEST_THREADS=1 tools/check.sh`: 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: ampliar `DELETE ... RETURNING` concurrente bajo REPEATABLE READ y verificar su error de serialización y recuperación; no avanzar a WAL.

## 2026-12-03 — REPEATABLE READ aborta DELETE RETURNING multirregistro atómicamente

Amplié `pgwire::tests::repeatable_read_multirow_delete_returning_wait_is_atomic_over_wire` para cubrir ambos desenlaces del dueño. Si confirma el borrado de uno de los dos objetivos originales, `DELETE ... RETURNING` falla con `40001`, no emite DataRow ni borra el otro; tras ROLLBACK, la sesión recupera y borra la fila restante. Si el dueño revierte, el waiter termina con `DELETE 2` y devuelve ambas filas en orden. La prueba focalizada pasó. `RUST_TEST_THREADS=1 tools/check.sh` pasó en la revisión final con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy; también pasaron `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: cubrir concurrencia multirregistro de `UPDATE ... RETURNING` bajo REPEATABLE READ y verificar su atomicidad si uno de los objetivos cambió; no avanzar a WAL.

## 2026-12-03 — UPDATE RETURNING multirregistro atómico en REPEATABLE READ

Amplié `pgwire::tests::repeatable_read_multirow_update_returning_wait_is_atomic_over_wire` a dos objetivos y ambos desenlaces del dueño. Si confirma el cambio de id=1 a 10, el waiter intenta cambiar ids 1 y 2 a 20 con `RETURNING id, value`; la sentencia responde `40001` sin DataRow y no cambia id=2. Tras ROLLBACK, la sesión ve id=1 con 10 e id=2 con 0; en una transacción nueva actualiza id=2, devuelve `(2, 20)` y confirma. Si el dueño revierte su cambio, el waiter completa con `UPDATE 2` y devuelve `(1,20)`, `(2,20)` en orden. La reapertura nativa verifica finalmente ambos valores en 20. Pasaron la prueba focalizada, `cargo fmt --all -- --check`, `git diff --check` y el chequeo final `RUST_TEST_THREADS=1 tools/check.sh`: 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: extender la cobertura concurrente a restricciones únicas durante `UPDATE ... RETURNING` multirregistro, verificando rollback atómico; no avanzar a WAL.

## 2026-12-03 — conflicto UNIQUE en UPDATE RETURNING multirregistro concurrente

Extendí `pgwire::tests::unique_update_conflicts_with_concurrent_insert_over_postgres_wire`. En la tabla con UNIQUE simple, el dueño reserva code=45 al actualizar id=7; el waiter intenta asignar ese valor a ids 5 y 6 con `RETURNING id, code`. Tras el COMMIT del dueño, la sentencia devuelve `23505` sin DataRows. `ROLLBACK TO SAVEPOINT` recupera la transacción, verifica que ambos códigos siguen intactos y permite una actualización posterior con RETURNING. Añadí una tabla con UNIQUE compuesta `(tenant_id, code)`: el conflicto de COMMIT vuelve a fallar atómicamente; cuando el dueño revierte una segunda reserva, el waiter actualiza los dos objetivos y devuelve `(1,5,46)` y `(2,6,46)` en orden. La reapertura confirma todos los valores. Pasaron la prueba focalizada, `cargo fmt --all -- --check`, `git diff --check` y `RUST_TEST_THREADS=1 tools/check.sh` con 199 pruebas de servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: verificar `UPDATE ... RETURNING` multirregistro con constraint UNIQUE diferible y fallo al COMMIT, preservando la atomicidad; no avanzar a WAL.


## 2026-12-03 — fallo y reparación de UNIQUE diferible en UPDATE RETURNING

Amplié `pgwire::tests::unique_update_conflicts_with_concurrent_insert_over_postgres_wire` con una tabla cuya clave UNIQUE es `DEFERRABLE INITIALLY DEFERRED`. El UPDATE de dos filas a la misma clave devuelve `UPDATE 2` y ambas filas en `RETURNING`; COMMIT detecta la duplicidad con SQLSTATE `23505`, revierte la transacción y no publica cambios. Consultas posteriores por Wire y la reapertura nativa confirman que siguen los códigos originales. Luego, en otra transacción, el UPDATE multirregistro vuelve a introducir el duplicado; una segunda sentencia corrige uno de los valores antes del COMMIT, que confirma los dos cambios. Wire y la reapertura verifican los valores 9 y 10. Pasaron la prueba focalizada, `cargo fmt --all -- --check`, `git diff --check` y `RUST_TEST_THREADS=1 tools/check.sh` con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: comprobar actualización de claves UNIQUE diferibles en una permutación multirregistro que intercambia claves existentes; no avanzar a WAL.


## 2026-12-03 — intercambio de claves UNIQUE diferibles con UPDATE RETURNING

Amplié `pgwire::tests::unique_update_conflicts_with_concurrent_insert_over_postgres_wire` para intercambiar code=9 y code=10 en la tabla `DEFERRABLE INITIALLY DEFERRED`. En una misma transacción, el primer UPDATE crea temporalmente el duplicado y devuelve `(1,10)`; el segundo completa el intercambio y devuelve `(2,9)`. COMMIT valida el estado final, y las consultas por Wire y la reapertura confirman las claves intercambiadas. Pasaron la prueba focalizada, `cargo fmt --all -- --check` y `git diff --check`. El chequeo inicial, antes de esta ampliación, pasó con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: verificar que `SET CONSTRAINTS ... IMMEDIATE` comprueba una duplicidad diferida en una transacción con UPDATE RETURNING; no avanzar a WAL.


## 2026-12-03 — SET CONSTRAINTS IMMEDIATE detecta duplicado diferible en Wire

Amplié `pgwire::tests::unique_update_conflicts_with_concurrent_insert_over_postgres_wire`. En la transacción, un UPDATE con `RETURNING` lleva ambas filas al mismo code bajo UNIQUE diferida; `SET CONSTRAINTS wire_deferred_unique_update_code_key IMMEDIATE` detecta la duplicidad con `23505`. `ROLLBACK TO SAVEPOINT` restaura las claves del intercambio anterior y permite COMMIT. Las consultas y la reapertura confirman que los valores 10 y 9 siguen persistidos. En el siguiente escenario, `SET CONSTRAINTS ... IMMEDIATE` valida un intercambio correcto, y dos UPDATE posteriores que crearían el duplicado fallan con `23505`; el error persiste tras `ROLLBACK TO SAVEPOINT` a un savepoint creado después del cambio de modo. La consulta y reapertura confirman que los códigos permanecen 10 y 9. Pasaron la prueba focalizada, `cargo fmt --all -- --check`, `git diff --check` y `RUST_TEST_THREADS=1 tools/check.sh` con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. También amplié `pgwire::tests::simple_query_composite_match_full_commits_and_rolls_back_over_wire`: después de que `SET CONSTRAINTS ... IMMEDIATE` falle retroactivamente, `ROLLBACK TO SAVEPOINT` restaura el estado transaccional y el modo inicialmente diferido. Una segunda inserción parcialmente nula se acepta, ambas filas se reparan y COMMIT persiste el resultado, verificado al reabrir la tabla. Pasó el test focalizado. Amplié `pgwire::tests::simple_query_composite_match_full_commits_and_rolls_back_over_wire` con dos FK diferibles en tablas distintas. `SET CONSTRAINTS ALL IMMEDIATE` falla retroactivamente primero con ambas pendientes; tras volver al savepoint, corregir por separado cada tabla hace que la llamada falle por la otra constraint aún inválida, demostrando que ambas se revalidan. Corregidas ambas, ALL IMMEDIATE pasa y las dos constraints rechazan nuevas filas inválidas en la sentencia; los savepoints recuperan la sesión y la reapertura confirma las filas válidas de ambas tablas. Pasó el test focalizado. También verifiqué `SET CONSTRAINTS ALL DEFERRED` en Wire: después de ALL IMMEDIATE, las dos FK aceptan temporalmente filas inválidas y se reparan antes de COMMIT. `ROLLBACK TO SAVEPOINT` al punto previo a la transición elimina las escrituras diferidas y restaura el modo inmediato para ambas constraints; las nuevas filas inválidas fallan en la sentencia. Una segunda transición a diferido permite reparar ambas filas y confirmar. La prueba focalizada pasó. Añadí una segunda transacción tras confirmar la primera en modo ALL IMMEDIATE. Las dos FK, declaradas INITIALLY DEFERRED, aceptan primero filas inválidas; SET CONSTRAINTS ALL IMMEDIATE las detecta retroactivamente, y ROLLBACK TO SAVEPOINT vuelve al modo diferido inicial para reparar ambas y confirmar. La reapertura confirma las dos filas nuevas reparadas. Así se comprueba que el modo inmediato de una transacción no se filtra a la siguiente. Pasó el test focalizado. Añadí también el desenlace de ROLLBACK completo: una transacción ejecuta `SET CONSTRAINTS ALL IMMEDIATE` y revierte; en la siguiente, ambas FK `INITIALLY DEFERRED` aceptan filas inválidas, que se reparan antes del COMMIT. La reapertura confirma las filas. Así se verifica que ROLLBACK descarta el modo transaccional inmediato y conserva el modo inicial de las constraints. Pasó el test focalizado. Amplié `pgwire::tests::simple_query_composite_match_full_commits_and_rolls_back_over_wire` con una UNIQUE `DEFERRABLE INITIALLY DEFERRED`. En la misma transacción quedan pendientes violaciones de UNIQUE y de dos FK; `SET CONSTRAINTS ALL IMMEDIATE` detecta el estado inválido. Tras reparar ambas FK, vuelve a fallar con `23505` hasta eliminar el duplicado; una vez corregido, el comando pasa. Nuevas violaciones UNIQUE y FK fallan inmediatamente, y la reapertura confirma solo las filas válidas de las tres tablas. Pasó el test focalizado. `SET CONSTRAINTS ALL DEFERRED` también incluye la UNIQUE: inserta temporalmente un par duplicado sin error; volver al savepoint previo revierte esas filas y restaura el modo inmediato, por lo que un nuevo par falla en la sentencia con `23505`. Otra transición diferida permite reparar el duplicado eliminando una fila; COMMIT y reapertura confirman solo los códigos únicos válidos junto a las filas FK reparadas. Pasó el test focalizado. Amplié `pgwire::tests::simple_query_composite_match_full_commits_and_rolls_back_over_wire` para comprobar la UNIQUE en ambas fronteras. Después de COMMIT en modo ALL IMMEDIATE, la transacción siguiente acepta un duplicado temporal bajo INITIALLY DEFERRED; al revalidar, repara las FK, obtiene `23505` por la UNIQUE y la corrige antes de confirmar. Después de ROLLBACK de una transacción ALL IMMEDIATE, otra transacción también acepta y repara un duplicado antes de COMMIT. La reapertura confirma solo códigos únicos. Pasó el test focalizado. Añadí una constraint `UNIQUE DEFERRABLE INITIALLY IMMEDIATE` en la prueba de Wire. Un duplicado falla por sentencia con `23505`; tras `SET CONSTRAINTS ALL DEFERRED`, se insertan dos duplicados, `SET CONSTRAINTS ALL IMMEDIATE` detecta retroactivamente `23505`, y ROLLBACK TO SAVEPOINT permite retirar una fila y confirmar. Después de COMMIT, una transacción nueva vuelve a rechazar duplicados por sentencia; tras ROLLBACK de una transacción que difirió la constraint, la siguiente también inicia inmediata. La reapertura confirma solo los valores únicos. Pasó el test focalizado. Próxima unidad: comprobar que ROLLBACK TO SAVEPOINT revierte `SET CONSTRAINTS ALL DEFERRED` a INITIALLY IMMEDIATE para una UNIQUE y que el error puede recuperarse; no avanzar a WAL.

## 2026-12-03 — ROLLBACK TO restaura INITIALLY IMMEDIATE para UNIQUE

Amplié `pgwire::tests::simple_query_composite_match_full_commits_and_rolls_back_over_wire`: el savepoint se crea antes de `SET CONSTRAINTS ALL DEFERRED`, se insertan duplicados temporalmente y `ROLLBACK TO` elimina las filas y restaura el modo inicial inmediato. Un nuevo duplicado devuelve `23505`; volver al savepoint recupera la transacción, que confirma una fila válida. La reapertura confirma las tres filas esperadas. Pasaron la prueba focalizada, `cargo fmt --all -- --check`, `git diff --check` y `RUST_TEST_THREADS=1 tools/check.sh` con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: comprobar los errores de `SET CONSTRAINTS` para nombres desconocidos y constraints no diferibles, incluida la recuperación de la transacción; no avanzar a WAL.

## 2026-12-03 — errores y recuperación de SET CONSTRAINTS por nombre

Amplié `pgwire::tests::simple_query_composite_match_full_commits_and_rolls_back_over_wire` para cubrir un nombre de constraint desconocido y una clave primaria no diferible. Ambos comandos producen ErrorResponse con el mensaje actual `does not exist or is not deferrable`, marcan la transacción como fallida y hacen que el siguiente SELECT devuelva `25P02`. Tras ROLLBACK, la sesión abre otra transacción, inserta y confirma correctamente; la reapertura verifica ambas filas. La prueba focalizada pasó. QuestDB 10.1.0 no implementa esta extensión; la referencia local no contiene una implementación que permita atribuirle estos resultados. `RUST_TEST_THREADS=1 tools/check.sh` pasó en la verificación final con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy; también pasaron `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: decidir y probar SQLSTATE y mensajes distintos para constraint inexistente y constraint existente no diferible, antes de ampliar otros casos de SET CONSTRAINTS.


## 2026-12-03 — SQLSTATE de SET CONSTRAINTS por nombre

`set_constraint_timing` ahora distingue constraints inexistentes (`42704`, `constraint "name" does not exist`) de constraints existentes no diferibles solicitadas como DEFERRED (`42809`, `constraint "name" is not deferrable`). IMMEDIATE sobre una constraint no diferible se acepta sin cambiar su modo. La prueba Wire comprueba los códigos y mensajes, que los errores abortan la transacción (`25P02` en el siguiente comando), ROLLBACK y una inserción confirmada en una transacción nueva. La prueba focalizada pasó; `cargo fmt --all -- --check`, `git diff --check` y `RUST_TEST_THREADS=1 tools/check.sh` pasaron con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. La referencia de QuestDB 10.1.0 no implementa `SET CONSTRAINTS`; el comportamiento de error se alinea con la semántica PostgreSQL de esta extensión ([documentación](https://www.postgresql.org/docs/16/sql-set-constraints.html), [implementación](https://github.com/postgres/postgres/blob/master/src/backend/commands/trigger.c)). Próxima unidad: recuperar el error de SET CONSTRAINTS mediante ROLLBACK TO SAVEPOINT y verificar que el modo de las constraints vuelve al estado del savepoint; no avanzar a WAL.


## 2026-12-03 — recuperación de SET CONSTRAINTS con ROLLBACK TO SAVEPOINT

Amplié `pgwire::tests::simple_query_composite_match_full_commits_and_rolls_back_over_wire`: tras crear un savepoint, `SET CONSTRAINTS` difiere una UNIQUE válida y luego falla al resolver un nombre inexistente (`42704`). `ROLLBACK TO` recupera la transacción y restaura el modo inicialmente inmediato; un duplicado falla con `23505`. Otro rollback al mismo punto permite insertar y confirmar un valor válido, verificado al reabrir la tabla. Pasaron la prueba focalizada, `cargo fmt --all -- --check`, `git diff --check` y `RUST_TEST_THREADS=1 tools/check.sh` con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: ejercitar el mismo rollback tras `SET CONSTRAINTS ... DEFERRED` fallar por una constraint existente no diferible, con otra constraint diferible válida delante; comprobar el SQLSTATE `42809`, la restauración del modo y la persistencia tras recuperación. No avanzar a WAL.


## 2026-12-03 — ROLLBACK TO recupera SET CONSTRAINTS con error 42809

Amplié `pgwire::tests::simple_query_composite_match_full_commits_and_rolls_back_over_wire`: tras un savepoint, la lista `SET CONSTRAINTS` difiere una UNIQUE válida y luego encuentra una clave primaria no diferible, por lo que responde `42809`. `ROLLBACK TO` recupera la transacción y restaura el modo inmediato; el duplicado recibe `23505`. Otro rollback permite insertar y confirmar un valor válido, verificado al reabrir la tabla. Pasaron la prueba focalizada, `cargo fmt --all -- --check`, `git diff --check` y `RUST_TEST_THREADS=1 tools/check.sh` con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: comprobar el orden inverso de la lista, con la constraint no diferible antes de la diferible, y que el error no deja cambios de modo tras `ROLLBACK TO`; no avanzar a WAL.


## 2026-12-03 — orden inverso de SET CONSTRAINTS no diferible y diferible

Amplié `pgwire::tests::simple_query_composite_match_full_commits_and_rolls_back_over_wire` con el orden inverso: la clave primaria no diferible aparece antes de la UNIQUE diferible en la lista. El comando devuelve `42809`; `ROLLBACK TO` recupera la transacción y restaura el modo inmediato, demostrado por un duplicado que devuelve `23505`. Otro rollback permite insertar y confirmar una fila válida, verificada tras reabrir la tabla. Pasaron la prueba focalizada, `cargo fmt --all -- --check`, `git diff --check` y `RUST_TEST_THREADS=1 tools/check.sh` con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: comprobar en una transacción que un error `42809` con savepoint anidado recupera el savepoint interno sin alterar el estado de constraints anterior al savepoint externo; no avanzar a WAL.


## 2026-12-03 — SET CONSTRAINTS y rollback con savepoints anidados

Amplié `pgwire::tests::simple_query_composite_match_full_commits_and_rolls_back_over_wire`: tras un savepoint externo, `SET CONSTRAINTS ALL DEFERRED` establece el modo diferido; un savepoint interno precede al error `42809` de una lista con constraint no diferible y UNIQUE diferible. `ROLLBACK TO` el punto interno recupera la transacción y conserva el modo diferido externo, demostrado al aceptar duplicados temporalmente. `ROLLBACK TO` el externo elimina esas escrituras y restaura el modo inicialmente inmediato, demostrado por un duplicado que falla con `23505`; otro rollback permite confirmar una fila válida, verificada tras reabrir la tabla. Pasaron la prueba focalizada, `cargo fmt --all -- --check`, `git diff --check` y `RUST_TEST_THREADS=1 tools/check.sh` con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: repetir la recuperación anidada usando `SET CONSTRAINTS <nombre> DEFERRED` en el savepoint externo en lugar de `ALL`, para verificar restauración de un modo dirigido a una constraint; no avanzar a WAL.


## 2026-12-03 — savepoints anidados con SET CONSTRAINTS por nombre

Amplié `pgwire::tests::simple_query_composite_match_full_commits_and_rolls_back_over_wire`: el savepoint externo ahora aplica `SET CONSTRAINTS wire_initially_immediate_unique_code_key DEFERRED`. Tras un error `42809` en el savepoint interno, `ROLLBACK TO` este punto conserva el modo diferido dirigido y acepta duplicados temporales; `ROLLBACK TO` el externo elimina esas escrituras y restaura el modo inmediato, que vuelve a producir `23505` para un duplicado. Otro rollback permite confirmar una fila válida, verificada al reabrir la tabla. Pasaron la prueba focalizada, `cargo fmt --all -- --check`, `git diff --check` y `RUST_TEST_THREADS=1 tools/check.sh` con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: cubrir savepoints anidados donde el modo dirigido se cambia de DEFERRED a IMMEDIATE después del savepoint interno, falla la revalidación UNIQUE y el rollback recupera la transacción y el modo diferido del savepoint; no avanzar a WAL.


## 2026-12-03 — revalidación UNIQUE fallida con savepoints anidados

Amplié `pgwire::tests::simple_query_composite_match_full_commits_and_rolls_back_over_wire`: después de diferir por nombre la UNIQUE externa y crear duplicados, un savepoint interno precede a `SET CONSTRAINTS ... IMMEDIATE`. La revalidación retroactiva falla con `23505`; `ROLLBACK TO` el savepoint interno recupera la transacción y conserva el modo diferido, demostrado al aceptar otro duplicado. El rollback al savepoint externo elimina todas las escrituras y restaura el modo inicialmente inmediato; un duplicado falla y un rollback posterior permite confirmar una fila válida, persistida tras reabrir la tabla. Pasaron la prueba focalizada, `cargo fmt --all -- --check`, `git diff --check` y `RUST_TEST_THREADS=1 tools/check.sh` con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: comprobar que una transición nombrada a IMMEDIATE exitosa, seguida de `ROLLBACK TO` un savepoint, restaura el modo diferido específico y permite volver a aplazar duplicados; no avanzar a WAL.


## 2026-12-03 — rollback restaura modo nombrado tras SET IMMEDIATE exitoso

Amplié `pgwire::tests::simple_query_composite_match_full_commits_and_rolls_back_over_wire`: después de fallar y recuperarse de una revalidación retroactiva, reparé los duplicados; `SET CONSTRAINTS wire_initially_immediate_unique_code_key IMMEDIATE` pasó correctamente. `ROLLBACK TO` el savepoint anterior a esa transición restauró el modo diferido dirigido y permitió aceptar temporalmente otro duplicado. El rollback al savepoint externo eliminó las escrituras y restauró el modo inicialmente inmediato; una fila válida posterior se confirmó y persistió al reabrir la tabla. Pasaron la prueba focalizada, `cargo fmt --all -- --check`, `git diff --check` y `RUST_TEST_THREADS=1 tools/check.sh` con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: verificar que RELEASE de un savepoint interno conserva una transición nombrada a IMMEDIATE, mientras ROLLBACK TO un savepoint externo aún restaura el modo diferido; no avanzar a WAL.


## 2026-12-04 — ROLLBACK TO con tres savepoints de nombre repetido

Amplié `pgwire::tests::extended_query_savepoint_restores_update_delete_and_release_commits_changes` con tres savepoints `three_repeated`, separados por cambios distintos, y un savepoint descendiente adicional. ROLLBACK TO selecciona el más reciente, elimina el descendiente y recupera el valor de su snapshot; otro rollback conserva y vuelve a resolver el mismo objetivo. Tras liberar cada instancia más reciente, los rollbacks alcanzan sucesivamente los savepoints B y A y restauran sus snapshots respectivos. La ausencia del descendiente y ReadyForQuery en estado abortado tras consultarlo se verifican por wire; ROLLBACK total evita publicar los cambios. Pasaron la prueba focalizada, `cargo fmt --all -- --check`, `git diff --check` y `RUST_TEST_THREADS=1 tools/check.sh` con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: revisar el estado transaccional después de RELEASE repetido y ROLLBACK TO sucesivos cuando un statement falla entre ellos; no avanzar a WAL.


## 2026-12-04 — error entre RELEASE y ROLLBACK TO repetidos

La prueba `pgwire::tests::extended_query_savepoint_restores_update_delete_and_release_commits_changes` cubre tres savepoints `repeated_failure`. RELEASE quita el interno; una UPDATE que viola UNIQUE (`23505`) aborta la transacción. ROLLBACK TO el nombre resuelve el nivel medio, restaura `failure_outer` y recupera ReadyForQuery `T`. Otro error `23505` entre rollbacks vuelve a abortar; repetir ROLLBACK TO conserva el savepoint medio y restaura el mismo snapshot. Finalmente RELEASE del nivel medio permite alcanzar el externo, cuyo rollback recupera `kept`; ROLLBACK completo no publica los cambios. Pasaron la prueba focalizada, `cargo fmt --all -- --check`, `git diff --check` y `RUST_TEST_THREADS=1 tools/check.sh` con 199 pruebas del servidor, 2 HTTP, 2 CLI, 422 SQL, 19 storage, 3 types y Clippy. Próxima unidad: ejercitar `ROLLBACK TO` sobre un savepoint repetido tras errores en sentencias de distintos tipos (violación UNIQUE y error de análisis/ejecución), y confirmar recuperación y snapshot; no avanzar a WAL.


## 2026-12-04 — error UNIQUE y error de sintaxis con savepoint repetido

Amplié `pgwire::tests::extended_query_savepoint_restores_update_delete_and_release_commits_changes`: tras RELEASE del savepoint interno, un UPDATE con UNIQUE duplicada falla con `23505`; ROLLBACK TO recupera el nivel medio y restaura `failure_outer`. Antes del rollback siguiente, una sentencia `SELEC` mal formada falla con el SQLSTATE genérico QuestDB `00000`; otro ROLLBACK TO recupera la transacción y el mismo snapshot. Un nuevo `23505` y rollback prueban que el savepoint medio sigue activo; RELEASE permite luego alcanzar el externo y recuperar `kept`. Pasaron la prueba focalizada, `cargo fmt --all -- --check` y `git diff --check`; el chequeo completo se repetirá sobre esta versión. Próxima unidad: ejercitar un fallo de ejecución distinto de UNIQUE entre ROLLBACK TO consecutivos y verificar que no altera snapshots ni el estado de sesión; no avanzar a WAL.


## 2026-12-04 — error NOT NULL entre rollbacks de savepoint repetido

Amplié `pgwire::tests::extended_query_savepoint_restores_update_delete_and_release_commits_changes`: después de recuperar de `23505` y del error de sintaxis `00000`, una UPDATE que asigna NULL a la columna `value` falla con `23502`. ROLLBACK TO el savepoint repetido vuelve a recuperar el estado `T` y conserva `failure_outer`; el ciclo posterior de UNIQUE confirma que el punto sigue activo. Pasó la prueba focalizada y `cargo fmt --all -- --check`/`git diff --check`; el chequeo completo se ejecutará ahora sobre esta versión. Próxima unidad: comprobar un error de FK (`23503`) dentro de una secuencia equivalente de savepoints, seguido de recuperación y confirmación de persistencia válida; no avanzar a WAL.


## 2026-12-04 — violación FK recuperada con savepoints repetidos

Amplié `pgwire::tests::extended_query_savepoint_restores_update_delete_and_release_commits_changes` con tablas padre/hija nativas y FK inmediata. Bajo savepoints anidados `repeated_fk`, actualicé la fila en ambos niveles y liberé el interno; un INSERT con padre inexistente falla con `23503`. ROLLBACK TO el nombre resuelve el externo y restaura el valor original, deja la sesión activa y permite insertar una hija válida; COMMIT y reapertura verifican que las dos filas válidas persisten. Pasaron la prueba focalizada, `cargo fmt --all -- --check` y `git diff --check`; el chequeo completo se ejecutará ahora sobre esta versión. Próxima unidad: probar rollback de una violación FK diferida al ejecutar `SET CONSTRAINTS ... IMMEDIATE` dentro de savepoints repetidos y validar el commit recuperado; no avanzar a WAL.


## 2026-12-04 — SET CONSTRAINTS IMMEDIATE falla y rollback recupera FK diferida

Amplié `pgwire::tests::extended_query_nested_savepoints_rollback_and_commit_atomically` con una FK `INITIALLY DEFERRED` y dos savepoints `repeated_deferred_fk`. Tras insertar una referencia inválida, `SET CONSTRAINTS ... IMMEDIATE` falla retroactivamente con `23503`; ROLLBACK TO recupera el savepoint interno, restaura el valor y el modo diferido, que se demuestra aceptando temporalmente otra referencia inválida. Reparadas ambas referencias, el mismo SET IMMEDIATE pasa; RELEASE de los dos niveles y COMMIT persisten las dos filas válidas, comprobadas tras reabrir la tabla nativa. Pasaron la prueba focalizada, `cargo fmt --all -- --check` y `git diff --check`; el chequeo completo se ejecutará ahora sobre esta versión. Próxima unidad: comprobar un segundo ROLLBACK TO al mismo savepoint tras otro fallo retroactivo de SET CONSTRAINTS, y confirmar que restaura nuevamente el modo diferido; no avanzar a WAL.


## 2026-12-04 — segundo rollback recupera el modo FK diferido

Amplié `pgwire::tests::extended_query_nested_savepoints_rollback_and_commit_atomically`: después del primer `ROLLBACK TO` al savepoint repetido, una segunda fila inválida se acepta en modo diferido; `SET CONSTRAINTS ... IMMEDIATE` vuelve a fallar con `23503`; el segundo rollback al mismo savepoint elimina esa fila y restaura otra vez el modo diferido. Reinsertar el mismo id 2 con otra referencia inválida demuestra tanto la reversión del snapshot como la restauración del modo. Reparar ambas filas permite validar en IMMEDIATE, liberar los dos savepoints, confirmar y comprobar los valores persistidos tras reabrir la tabla. La prueba focalizada pasó. Próxima unidad: verificar por PostgreSQL Wire el fallo de COMMIT por una FK diferida con savepoints activos, la ausencia de publicación de filas inválidas y la recuperación de la sesión; no avanzar a WAL.


## 2026-12-04 — COMMIT FK diferido falla con savepoints y recupera la sesión

Amplié `pgwire::tests::extended_query_nested_savepoints_rollback_and_commit_atomically`: con dos savepoints activos, el COMMIT de una hija con referencia inexistente devuelve `23503` y ReadyForQuery `I`, terminando la transacción fallida. En la misma conexión, una transacción nueva reutiliza el id 3 con una FK válida y confirma; la reapertura muestra solo la hija válida para ese id junto a las filas confirmadas anteriores, por lo que la inserción huérfana no se publicó. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (199 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar que una violación UNIQUE diferida al COMMIT con savepoints activos tampoco publica cambios y deja la sesión lista para una transacción nueva; no avanzar a WAL.


## 2026-12-04 — COMMIT UNIQUE diferida falla con savepoints y recupera la sesión

Amplié `pgwire::tests::extended_query_nested_savepoints_rollback_and_commit_atomically` con una tabla `UNIQUE DEFERRABLE INITIALLY DEFERRED`. Inserta dos filas con clave duplicada bajo dos savepoints del mismo nombre; COMMIT devuelve `23505` y ReadyForQuery `I`. En la misma conexión, una transacción nueva reutiliza ambos ids con claves distintas y confirma; la reapertura contiene únicamente las filas válidas (77 y 78), demostrando que el lote duplicado no se publicó y que la sesión se recuperó. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (199 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar en una misma transacción el fallo de COMMIT cuando quedan pendientes violaciones diferidas de FK y UNIQUE, verificar que no se publique ninguna tabla y que la conexión pueda iniciar una transacción válida; no avanzar a WAL.


## 2026-12-04 — COMMIT combinado de FK y UNIQUE diferidas es atómico

Amplié `pgwire::tests::extended_query_nested_savepoints_rollback_and_commit_atomically`: una transacción con dos savepoints activos inserta, sin error inmediato, una hija con FK inválida y una fila que duplica una UNIQUE diferida existente. COMMIT falla con SQLSTATE de constraint (`23503` o `23505`) y ReadyForQuery `I`. En la misma conexión, una transacción nueva reutiliza los ids fallidos en ambas tablas con valores válidos y confirma; la reapertura muestra solo las filas reparadas, sin publicar parcialmente ninguna de las dos inserciones originales. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (199 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar con datos preexistentes que el mismo fallo combinado tampoco publica UPDATE/DELETE hechos antes del COMMIT; no avanzar a WAL.


## 2026-12-04 — COMMIT diferido fallido no publica UPDATE ni DELETE

Amplié `pgwire::tests::extended_query_nested_savepoints_rollback_and_commit_atomically`: antes de mantener simultáneamente una FK huérfana y una UNIQUE duplicada bajo dos savepoints activos, la transacción cambia el texto de una hija existente y elimina una fila de la tabla UNIQUE. COMMIT falla con SQLSTATE de constraint y ReadyForQuery `I`. Una transacción posterior reutiliza ids de las inserciones rechazadas con valores válidos y confirma. La reapertura comprueba que la hija conserva el texto previo y la fila eliminada conserva su clave original, además de verificar las filas nuevas válidas; ningún INSERT, UPDATE o DELETE de la transacción fallida se publicó. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (199 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: verificar el desenlace de `COMMIT AND CHAIN` si la validación diferida falla, incluyendo estado de la sesión y ausencia de publicación; no avanzar a WAL.


## 2026-12-04 — COMMIT AND CHAIN encadena tras fallo diferido

Amplié `pgwire::tests::extended_query_nested_savepoints_rollback_and_commit_atomically`. Una transacción REPEATABLE READ deja pendientes una FK huérfana y una UNIQUE duplicada; `COMMIT AND CHAIN` devuelve el error de constraint (`23503` o `23505`), revierte sin publicar y deja ReadyForQuery en `T`. `SHOW transaction_isolation` confirma que la transacción sucesora conserva REPEATABLE READ. Tras ROLLBACK de esa sucesora, la misma conexión reutiliza los dos ids fallidos con filas válidas y confirma; la reapertura comprueba que solo persisten esas filas. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (199 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Esto sigue la semántica documentada de `COMMIT AND CHAIN` de iniciar la transacción sucesora; QuestDB 10.1.0 no implementa `SET CONSTRAINTS`. Próxima unidad: verificar que `ROLLBACK AND CHAIN` elimina escrituras con constraints diferidas pendientes y que la transacción sucesora conserva sus características; no avanzar a WAL.


## 2026-12-04 — ROLLBACK AND CHAIN descarta constraints diferidas

Amplié `pgwire::tests::extended_query_nested_savepoints_rollback_and_commit_atomically`. Una transacción SERIALIZABLE inserta una hija huérfana y una clave UNIQUE duplicada bajo constraints inicialmente diferidas; `ROLLBACK WORK AND CHAIN` descarta ambas, devuelve el tag ROLLBACK y deja ReadyForQuery en `T`. `SHOW transaction_isolation` confirma SERIALIZABLE en la sucesora. En esa nueva transacción se vuelven a aceptar temporalmente los mismos tipos de violación, se reparan (añadiendo el padre y cambiando la clave duplicada), y COMMIT tiene éxito. La reapertura confirma únicamente las filas reparadas. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (199 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar cómo `ROLLBACK AND CHAIN` interactúa con cambios explícitos de `SET CONSTRAINTS` realizados en la transacción que termina, y que la sucesora restaura el modo inicial de las constraints; no avanzar a WAL.


## 2026-12-04 — ROLLBACK AND CHAIN restaura constraints INITIALLY DEFERRED

Amplié `pgwire::tests::extended_query_nested_savepoints_rollback_and_commit_atomically`: una transacción SERIALIZABLE ejecuta `SET CONSTRAINTS ALL IMMEDIATE` y luego `ROLLBACK AND CHAIN`. La sucesora conserva SERIALIZABLE, pero restablece el modo inicial diferido de FK y UNIQUE: acepta temporalmente una FK huérfana y una clave duplicada; tras insertar el padre y corregir la clave, COMMIT pasa. La reapertura confirma solo las filas válidas. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (199 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: repetir el caso cambiando a IMMEDIATE una constraint por nombre y verificar que ROLLBACK AND CHAIN restaura su modo inicial sin alterar el modo de las demás; no avanzar a WAL.


## 2026-12-04 — ROLLBACK AND CHAIN restaura el modo de constraints nombradas

Amplié `pgwire::tests::extended_query_nested_savepoints_rollback_and_commit_atomically`: en una transacción SERIALIZABLE, `SET CONSTRAINTS savepoint_deferred_fk_children_parent_fk IMMEDIATE` hace inmediata solo la FK; una inserción con UNIQUE duplicada sigue aceptándose por quedar diferida. `ROLLBACK AND CHAIN` devuelve ROLLBACK y mantiene la sucesora activa en SERIALIZABLE. En ella, una FK huérfana y otra UNIQUE duplicada se aceptan temporalmente, demostrando que la FK nombrada volvió a INITIALLY DEFERRED y la UNIQUE conservó/restauró su modo inicial. Reparar ambas permite COMMIT y la reapertura confirma solo las filas válidas. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (199 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar el reset tras cambiar una constraint INITIALLY IMMEDIATE a DEFERRED por nombre, sin modificar constraints INITIALLY DEFERRED; no avanzar a WAL.


## 2026-12-04 — ROLLBACK AND CHAIN restaura INITIALLY IMMEDIATE

Amplié `pgwire::tests::extended_query_nested_savepoints_rollback_and_commit_atomically`: `SET CONSTRAINTS savepoint_fk_children_parent_fk DEFERRED` permite temporalmente una FK inválida en una constraint INITIALLY IMMEDIATE; `ROLLBACK AND CHAIN` descarta esa escritura y mantiene la sucesora SERIALIZABLE. Un savepoint permite comprobar que la misma FK vuelve a fallar inmediatamente con `23503` y recuperar la sesión; una fila válida se confirma. En paralelo, una FK distinta INITIALLY DEFERRED sigue aceptando una referencia temporal, reparada antes del COMMIT. La reapertura comprueba únicamente las filas válidas. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (199 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: probar `SET CONSTRAINTS ALL DEFERRED` y su restauración al modo inicial mediante `ROLLBACK AND CHAIN`; no avanzar a WAL.


## 2026-12-04 — ALL DEFERRED se revierte al modo inicial con ROLLBACK AND CHAIN

Amplié `pgwire::tests::extended_query_nested_savepoints_rollback_and_commit_atomically`: `SET CONSTRAINTS ALL DEFERRED` permite una FK huérfana en una constraint INITIALLY IMMEDIATE y una UNIQUE duplicada INITIALLY DEFERRED; `ROLLBACK AND CHAIN` descarta ambas escrituras y conserva SERIALIZABLE. En la sucesora, la FK inmediata vuelve a fallar con `23503` y el savepoint recupera la sesión; la FK y UNIQUE inicialmente diferidas aceptan temporalmente violaciones, que se reparan antes de confirmar. La reapertura verifica que no se publicó la fila UNIQUE de la transacción revertida y que sí se guardaron las filas reparadas. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (199 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: cubrir `COMMIT AND CHAIN` fallido por validación diferida tras `SET CONSTRAINTS ALL DEFERRED`, y verificar en la sucesora la restauración de los modos iniciales mixtos; no avanzar a WAL.


## 2026-12-04 — COMMIT AND CHAIN fallido restaura modos mixtos tras ALL DEFERRED

Amplié `pgwire::tests::extended_query_nested_savepoints_rollback_and_commit_atomically`: tras `SET CONSTRAINTS ALL DEFERRED`, quedan pendientes una FK huérfana INITIALLY IMMEDIATE, otra FK INITIALLY DEFERRED y una UNIQUE INITIALLY DEFERRED. `COMMIT AND CHAIN` falla por validación diferida, descarta el lote y deja ReadyForQuery `T` en una sucesora SERIALIZABLE. En ella, un savepoint recupera la sesión tras confirmar que la FK inmediata volvió a fallar con `23503`; las otras constraints aceptan temporalmente violaciones y permiten reparar y confirmar. La reapertura verifica solo los valores válidos, incluidos los ids reutilizados que no se publicaron en el COMMIT fallido. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (199 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: probar `COMMIT AND CHAIN` exitoso conserva aislamiento pero restablece los modos iniciales de constraints; no avanzar a WAL.


## 2026-12-04 — COMMIT AND CHAIN exitoso restaura modos mixtos

Amplié `pgwire::tests::extended_query_nested_savepoints_rollback_and_commit_atomically`: una transacción SERIALIZABLE cambia todas las constraints a IMMEDIATE, inserta una hija válida y ejecuta `COMMIT AND CHAIN`. La respuesta confirma COMMIT con ReadyForQuery `T`; `SHOW transaction_isolation` conserva SERIALIZABLE y la hija confirmada persiste al reabrir. En la sucesora, la FK INITIALLY IMMEDIATE rechaza una referencia inválida con `23503` y ROLLBACK TO recupera el savepoint; la FK y UNIQUE INITIALLY DEFERRED aceptan violaciones temporales. Un ROLLBACK completo descarta esas escrituras de la sucesora y deja persistida la hija confirmada por la transacción encadenada. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (199 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: desde una sucesora, ejecutar `ROLLBACK AND CHAIN`, comprobar que el siguiente bloque conserva SERIALIZABLE y que solo publica una escritura posterior confirmada; no avanzar a WAL.


## 2026-12-04 — ROLLBACK AND CHAIN continúa desde una sucesora

Amplié `pgwire::tests::extended_query_nested_savepoints_rollback_and_commit_atomically`: después de un `COMMIT AND CHAIN` exitoso y de escrituras diferidas en la sucesora, `ROLLBACK AND CHAIN` deja ReadyForQuery `T` y conserva SERIALIZABLE. La siguiente transacción restablece los modos iniciales: una FK INITIALLY IMMEDIATE vuelve a fallar con `23503`, mientras la FK/UNIQUE INITIALLY DEFERRED aceptan temporalmente referencias inválidas/duplicado. Tras reparar y confirmar, la reapertura muestra la hija de la primera cadena y solo las escrituras válidas de la cadena siguiente; no aparecen los ids del bloque revertido. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (199 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar un segundo `ROLLBACK AND CHAIN` consecutivo sin escrituras y que la sesión vuelve a quedar en una sucesora activa con el mismo aislamiento; no avanzar a WAL.


## 2026-12-04 — ROLLBACK AND CHAIN consecutivo mantiene la sucesora activa

Extendí el mismo test de PostgreSQL Wire para ejecutar `ROLLBACK AND CHAIN` dos veces consecutivas: la primera descarta las escrituras diferidas de la sucesora y la segunda, sin comandos intermedios, también devuelve ReadyForQuery `T`. `SHOW transaction_isolation` confirma SERIALIZABLE en la transacción que sigue; sus modos mixtos iniciales se comprueban al fallar inmediatamente la FK y aceptar temporalmente FK/UNIQUE diferidas. Una hija válida y violaciones reparadas se confirman; la reapertura muestra las escrituras previamente confirmadas más la transacción final, sin los ids de los dos bloques revertidos. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (199 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: probar `ROLLBACK AND CHAIN` bajo READ ONLY y confirmar que la sucesora preserva el modo y rechaza escrituras; no avanzar a WAL.


## 2026-12-04 — ROLLBACK AND CHAIN conserva READ ONLY

Amplié `pgwire::tests::simple_query_transaction_spans_commands_and_publishes_on_commit`: una transacción REPEATABLE READ READ ONLY ejecuta `ROLLBACK AND CHAIN`; BEGIN/ROLLBACK devuelven ReadyForQuery `T`. Un INSERT en la sucesora falla con SQLSTATE `25006`, mostrando que se conservó READ ONLY, y ROLLBACK la cierra con estado `I`. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (199 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar que `COMMIT AND CHAIN` conserva `SERIALIZABLE READ ONLY DEFERRABLE` y sigue rechazando escrituras; no avanzar a WAL.


## 2026-12-04 — COMMIT AND CHAIN conserva SERIALIZABLE READ ONLY DEFERRABLE

Amplié `pgwire::tests::simple_query_transaction_spans_commands_and_publishes_on_commit`: tras iniciar SERIALIZABLE READ ONLY DEFERRABLE, `COMMIT AND CHAIN` devuelve COMMIT y deja la sucesora activa (`T`). Los tres `SHOW` confirman aislamiento SERIALIZABLE, READ ONLY y DEFERRABLE. Un INSERT posterior falla con SQLSTATE `25006`, y ROLLBACK cierra la transacción con `I`. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (199 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: probar SELECT y snapshot en la sucesora SERIALIZABLE READ ONLY DEFERRABLE después de COMMIT AND CHAIN; no avanzar a WAL.


## 2026-12-04 — SELECT en sucesora SERIALIZABLE READ ONLY DEFERRABLE tras COMMIT AND CHAIN

Añadí `pgwire::tests::commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot` con dos conexiones wire: la sesión SERIALIZABLE READ ONLY DEFERRABLE lee la fila 1; la segunda sesión confirma la fila 2; `COMMIT AND CHAIN` deja ReadyForQuery `T`, y el SELECT de la sucesora devuelve las filas 1 y 2, verificando que la sucesora captura un snapshot nuevo. SHOW confirma SERIALIZABLE/READ ONLY/DEFERRABLE; después otra sesión confirma la fila 3 y un segundo SELECT sigue devolviendo solo filas 1 y 2, lo que prueba la estabilidad de ese snapshot. ROLLBACK cierra la sucesora. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (200 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar el caso de rollback del writer concurrente durante la espera de COMMIT AND CHAIN y confirmar que la sucesora abre su snapshot sin la fila revertida; no avanzar a WAL.


## 2026-12-04 — COMMIT AND CHAIN espera por transacción concurrente antes del snapshot DEFERRABLE

Extendí `pgwire::tests::commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot`: en la segunda cadena, otra sesión inicia una transacción y deja pendiente la fila 4. La petición `COMMIT AND CHAIN` se ejecuta en otro hilo y no termina mientras el writer sigue activo; después del COMMIT del writer, la cadena responde COMMIT con ReadyForQuery `T`, y el SELECT de la sucesora devuelve las filas 1–4. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (200 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: probar rollback del writer durante esa espera y verificar que la sucesora toma su snapshot sin la fila revertida; no avanzar a WAL.


## 2026-12-04 — ROLLBACK del writer desbloquea COMMIT AND CHAIN DEFERRABLE

Extendí `pgwire::tests::commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot`: en otra cadena, un writer deja pendiente la fila 5 mientras COMMIT AND CHAIN espera; al hacer ROLLBACK, la petición se desbloquea, devuelve COMMIT y ReadyForQuery `T`, y el SELECT de la sucesora contiene solo las filas 1–4. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (200 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: probar que `current_timestamp` cambia entre una transacción y su sucesora encadenada, pero permanece estable dentro de cada una; no avanzar a WAL.


## 2026-12-04 — `current_timestamp` se renueva en la sucesora encadenada

Amplié `pgwire::tests::commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot`: en la primera transacción, SELECT `current_timestamp` y luego `now()` tras una pausa devuelven el mismo valor; tras COMMIT AND CHAIN, `current_timestamp` produce otro valor y `now()` permanece igual a ese nuevo instante dentro de la sucesora. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (200 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: confirmar el valor de `current_timestamp` en una sucesora creada por `ROLLBACK AND CHAIN`; no avanzar a WAL.


## 2026-12-04 — `current_timestamp` se renueva en sucesora ROLLBACK AND CHAIN

Extendí `pgwire::tests::commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot`: en la sucesora tras COMMIT AND CHAIN se lee `current_timestamp`; después de una pausa, ROLLBACK AND CHAIN devuelve ReadyForQuery `T`, la siguiente transacción muestra un instante distinto y `now()` conserva ese instante tras otra pausa. ROLLBACK final la cierra con ReadyForQuery `I`. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (200 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar que `current_timestamp` también avanza a través de dos `COMMIT AND CHAIN` consecutivos, manteniendo el valor nuevo dentro de la última sucesora; no avanzar a WAL.


## 2026-12-04 — dos COMMIT AND CHAIN consecutivos renuevan el reloj

Amplié `pgwire::tests::commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot`: después de la sucesora de ROLLBACK AND CHAIN, dos COMMIT AND CHAIN consecutivos dejan la sesión en `T`; el `current_timestamp` de la primera sucesora difiere del anterior, el de la segunda vuelve a cambiar, y `now()` tras una pausa conserva el instante de la segunda. ROLLBACK final deja `I`. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (200 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar que `transaction_timestamp` en una consulta con FROM coincide con el valor escalar sin FROM y se renueva en la sucesora; no avanzar a WAL.


## 2026-12-04 — `current_timestamp` con FROM coincide con la transacción encadenada

Extendí `pgwire::tests::commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot`: en la transacción inicial y en la sucesora tras COMMIT AND CHAIN, `SELECT current_timestamp FROM wire_chain_snapshot LIMIT 1` devuelve el mismo valor que la consulta escalar sin FROM. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (200 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar la misma equivalencia entre current_timestamp escalar y con FROM en la sucesora después de ROLLBACK AND CHAIN; no avanzar a WAL.


## 2026-12-04 — `current_timestamp` con FROM coincide tras ROLLBACK AND CHAIN

Extendí `pgwire::tests::commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot`: en la sucesora creada por ROLLBACK AND CHAIN, `SELECT current_timestamp FROM wire_chain_snapshot LIMIT 1` coincide con el valor escalar de `SELECT current_timestamp`. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (200 pruebas del servidor, 422 SQL, 19 storage, 2 HTTP/ILP, 2 CLI, 1 platform y 3 types; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar la misma equivalencia en la sucesora tras `COMMIT AND CHAIN` cuando su primer SELECT del reloj va seguido de una lectura de tabla modificada por otra sesión; no avanzar a WAL.


## 2026-12-04 — `COMMIT AND CHAIN` conserva el reloj tras una escritura concurrente

Reordené `pgwire::tests::commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot`: el primer SELECT de la sucesora obtiene `current_timestamp` escalar; luego otra sesión confirma la fila 3 antes de la proyección `SELECT current_timestamp FROM wire_chain_snapshot`. El resultado con FROM coincide con el instante capturado y la lectura de IDs de la sucesora sigue mostrando solo las filas 1 y 2, verificando tanto la estabilidad del reloj como su snapshot. Próxima unidad: comprobar la misma relación de reloj y visibilidad ante una escritura concurrente dentro de la sucesora creada por `ROLLBACK AND CHAIN`; no avanzar a WAL.


## 2026-12-04 — `ROLLBACK AND CHAIN` conserva reloj y snapshot ante inserción concurrente

Extendí `pgwire::tests::commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot`: en la sucesora de `ROLLBACK AND CHAIN`, el primer SELECT captura `current_timestamp`; otra sesión confirma la fila 6 y `SELECT current_timestamp FROM wire_chain_snapshot` sigue devolviendo el instante capturado. La sucesora tampoco ve la fila 6 en su lectura ordenada de IDs (solo aparecen 1–4). Próxima unidad: comprobar la misma propiedad en una sucesora de `ROLLBACK AND CHAIN` tras un writer concurrente que actualiza una fila existente; no avanzar a WAL.


## 2026-12-04 — `ROLLBACK AND CHAIN` conserva snapshot ante UPDATE concurrente

Amplié `pgwire::tests::commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot`: después del primer SELECT escalar de reloj en la sucesora, otra sesión inserta la fila 6 y cambia la PK de 1 a 10. `SELECT current_timestamp FROM wire_chain_snapshot` conserva el instante de la transacción y la lectura de IDs sigue mostrando 1–4, sin 6 ni 10; así se verifica que el snapshot conserva tanto la versión anterior como la ausencia de la inserción. Próxima unidad: comprobar que la visibilidad de la versión antigua también se mantiene para una proyección de la columna actualizada; no avanzar a WAL.


## 2026-12-04 — proyección puntual conserva la PK antigua tras `ROLLBACK AND CHAIN`

Extendí `pgwire::tests::commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot`: además del escaneo que conserva las IDs 1–4 tras insertar 6 y cambiar 1→10 desde otra sesión, la sucesora ejecuta `SELECT id FROM wire_chain_snapshot WHERE id = 1` y recibe la fila 1. Esto verifica la lectura de la versión antigua mediante un predicado puntual y su proyección. Pasaron la prueba focalizada y `RUST_TEST_THREADS=1 tools/check.sh` (200 pruebas del servidor, 422 SQL, 19 storage, HTTP/ILP y CLI; Clippy incluido); formato y diff se comprueban al cierre. Próxima unidad: comprobar la misma lectura puntual de la PK antigua en una sucesora de `COMMIT AND CHAIN`; no avanzar a WAL.


## 2026-12-04 — proyección puntual conserva la PK antigua tras `COMMIT AND CHAIN`

Extendí `pgwire::tests::commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot`: en la sucesora de `COMMIT AND CHAIN`, el primer SELECT captura `current_timestamp`; otra sesión actualiza la PK 2→20 y `SELECT id FROM wire_chain_snapshot WHERE id = 2` devuelve la versión 2 del snapshot. Pasaron la prueba focalizada y `RUST_TEST_THREADS=1 tools/check.sh` (200 pruebas del servidor, 422 SQL, 19 storage, HTTP/ILP y CLI; Clippy incluido); formato y diff se comprueban al cierre. Próxima unidad: confirmar tras un nuevo COMMIT que una transacción sucesora recién encadenada sí observa la PK 20 publicada; no avanzar a WAL.


## 2026-12-04 — una nueva sucesora ve la PK confirmada tras `COMMIT AND CHAIN`

Extendí `pgwire::tests::commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot`: después de que una sesión cambie y confirme la PK 2→20 mientras la sucesora anterior conserva el snapshot viejo, un segundo `COMMIT AND CHAIN` abre otra sucesora. Las consultas puntuales muestran `id = 20` y ningún resultado para `id = 2`, verificando el snapshot nuevo tras el encadenamiento. Pasaron la prueba focalizada y `RUST_TEST_THREADS=1 tools/check.sh` (200 pruebas del servidor, 422 SQL, 19 storage, HTTP/ILP y CLI; Clippy incluido); formato y diff se comprueban al cierre. Próxima unidad: confirmar los mismos IDs nuevos desde una transacción normal cerrada con COMMIT y un BEGIN posterior; no avanzar a WAL.


## 2026-12-04 — BEGIN normal observa la PK confirmada

Extendí `pgwire::tests::commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot`: después de verificar que una sucesora de COMMIT AND CHAIN ve la PK 20, `COMMIT` cierra la transacción y un `BEGIN` normal abre otra; sus consultas puntuales encuentran 20 y no 2. ROLLBACK cierra esta transacción. Pasaron la prueba focalizada y `RUST_TEST_THREADS=1 tools/check.sh` (200 pruebas del servidor, 422 SQL, 19 storage, HTTP/ILP y CLI; Clippy incluido); formato y diff se comprueban al cierre. Próxima unidad: confirmar que la clave publicada también se mantiene al cerrar y reabrir la conexión wire; no avanzar a WAL.


## 2026-12-04 — la PK confirmada persiste al reconectar por wire

Amplié `pgwire::tests::commit_and_chain_deferrable_read_only_selects_from_a_fresh_snapshot` para que su servidor acepte una tercera conexión después del cierre de la lectora original. Tras desconectar la sesión, la conexión nueva consulta la tabla y encuentra `id = 20`, sin `id = 2`; queda comprobada la persistencia del cambio confirmado a través del ciclo de conexión. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: confirmar que la misma lectura de la PK se mantiene tras detener y arrancar de nuevo el servidor; no avanzar a WAL.


## 2026-12-05 — la PK actualizada sobrevive al reinicio del proceso servidor

Añadí `crates/qdb-server/tests/server_restart.rs::committed_primary_key_survives_server_restart`. Arranca el binario `qdb serve`, crea e inserta la fila 2, actualiza la PK a 20 dentro de BEGIN/COMMIT, detiene el proceso y lo vuelve a iniciar sobre el mismo directorio. La conexión wire nueva encuentra 20 y no 2. Pasaron la prueba focalizada de integración, `RUST_TEST_THREADS=1 tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar tras el reinicio la recuperación de una transacción abortada y que su PK no aparezca; no avanzar a WAL.


## 2026-12-05 — rollback permanece ausente después del reinicio

Amplié `committed_primary_key_survives_server_restart`: antes de detener el primer proceso, la sesión inserta `id = 30` en una transacción y ejecuta ROLLBACK; después del reinicio, la consulta puntual por 30 devuelve cero filas, mientras la PK 20 confirmada sigue presente y la 2 antigua ausente. Pasaron la prueba focalizada de integración, `RUST_TEST_THREADS=1 tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: confirmar tras reinicio la visibilidad de varias escrituras confirmadas en una sola transacción; no avanzar a WAL.


## 2026-12-05 — varias escrituras confirmadas sobreviven al reinicio

Amplié `committed_primary_key_survives_server_restart`: la misma transacción explícita actualiza la PK 2→20 e inserta la PK 21 antes del COMMIT. Tras detener y reiniciar `qdb serve`, la nueva sesión wire encuentra ambas filas; no encuentra la PK antigua 2 ni la inserción 30 revertida. Pasaron la prueba focalizada de integración, `RUST_TEST_THREADS=1 tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: confirmar tras reinicio la atomicidad del lote cuando una escritura falla y la transacción completa se revierte; no avanzar a WAL.


## 2026-12-05 — la transacción abortada no deja filas tras el reinicio

Amplié `committed_primary_key_survives_server_restart`: una transacción inserta `id = 40`, una segunda inserción duplicada falla con SQLSTATE `23505` y ReadyForQuery `E`; ROLLBACK la cierra. Tras el reinicio, la consulta puntual por 40 devuelve cero filas, junto con la verificación previa de 30 revertida. Pasaron la prueba focalizada de integración, `RUST_TEST_THREADS=1 tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar tras reinicio un UPDATE que falla por colisión UNIQUE/PK y verificar que no deja una versión parcial; no avanzar a WAL.


## 2026-12-05 — UPDATE con colisión PK no cambia filas al reiniciar

Amplié `committed_primary_key_survives_server_restart`: dentro de una transacción, UPDATE intenta cambiar `id = 20` a la PK existente 21 y falla con SQLSTATE `23505`, dejando ReadyForQuery `E`; ROLLBACK cierra el bloque. Tras reiniciar, las consultas wire siguen encontrando ambas PK confirmadas 20 y 21, sin versión parcial del UPDATE. Pasaron la prueba focalizada de integración, `RUST_TEST_THREADS=1 tools/check.sh`, `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: confirmar tras reinicio la atomicidad cuando un UPDATE multirregistro cambia varias filas y una colisiona; no avanzar a WAL.


## 2026-12-05 — UPDATE multirregistro con colisión PK conserva el estado al reiniciar

Amplié `committed_primary_key_survives_server_restart`: tras confirmar 20 y 21, intenta asignar 31 a ambas filas mientras ya existe la PK 31. El UPDATE falla con SQLSTATE `23505` y ReadyForQuery `E`; tras ROLLBACK y reinicio, siguen presentes 20, 21 y 31, mientras las filas revertidas 2, 30 y 40 siguen ausentes. Pasaron el test focalizado y `RUST_TEST_THREADS=1 tools/check.sh` (200 servidor, 422 SQL, 19 storage, HTTP/ILP, CLI y tipos; Clippy incluido), más formato y `git diff --check`. Próxima unidad: confirmar tras reinicio la atomicidad de un DELETE multirregistro fallido; no avanzar a WAL.


## 2026-12-05 — DELETE multirregistro rechazado conserva filas al reiniciar

Amplié `committed_primary_key_survives_server_restart` con dos padres (50, 51) y una hija que referencia 51 mediante FK `ON DELETE RESTRICT`. Un DELETE por ambos IDs falla por la referencia y deja ReadyForQuery `E`; tras ROLLBACK y reinicio, siguen presentes ambos padres y la hija. Pasaron el test focalizado y `RUST_TEST_THREADS=1 tools/check.sh` (200 servidor, 422 SQL, 19 storage, HTTP/ILP, CLI y tipos; Clippy incluido), más formato y `git diff --check`. Próxima unidad: confirmar tras reinicio la persistencia de un DELETE multirregistro confirmado; no avanzar a WAL.


## 2026-12-05 — DELETE multirregistro confirmado persiste al reiniciar

Amplié `committed_primary_key_survives_server_restart` con las PK 60 y 61: un DELETE dentro de BEGIN afecta exactamente dos filas, COMMIT finaliza la transacción y una nueva sesión tras reiniciar no encuentra ninguna. Pasaron el test focalizado, `RUST_TEST_THREADS=1 tools/check.sh` (200 servidor, 422 SQL, 19 storage, HTTP/ILP, CLI y tipos; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: confirmar tras reinicio la persistencia de DELETE confirmado junto con otros cambios en una misma transacción; no avanzar a WAL.


## 2026-12-05 — DELETE y otras escrituras co-confirmadas persisten tras reinicio

Reorganicé `committed_primary_key_survives_server_restart` para que la misma transacción explícita actualice 2→20, inserte 21 y borre las PK 60 y 61; los tags `UPDATE 1`, `INSERT 0 1` y `DELETE 2` se observan antes del COMMIT. Tras reiniciar, las PK 20 y 21 siguen presentes y ambas borradas siguen ausentes. Pasaron el test focalizado, `RUST_TEST_THREADS=1 tools/check.sh` (200 servidor, 422 SQL, 19 storage, HTTP/ILP, CLI y tipos; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: confirmar tras reinicio un UPDATE y un DELETE multirregistro confirmados juntos; no avanzar a WAL.


## 2026-12-06 — UPDATE y DELETE multirregistro co-confirmados persisten

Amplié `committed_primary_key_survives_server_restart`: además del UPDATE 2→20 y el INSERT 21, la transacción asigna `value = 7` a las PK 20 y 31 (`UPDATE 2`) y borra las PK 60 y 61 (`DELETE 2`) antes del mismo COMMIT. Tras reiniciar, la consulta ordenada devuelve 20 y 31 con `value = 7`, y la consulta IN de 60/61 no encuentra filas. Pasaron el test focalizado y `RUST_TEST_THREADS=1 tools/check.sh` (200 servidor, 422 SQL, 19 storage, HTTP/ILP, CLI y tipos; Clippy incluido), junto con `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: confirmar tras reinicio la atomicidad cuando un DELETE multirregistro falla después de una escritura previa en la misma transacción; no avanzar a WAL.


## 2026-12-06 — DELETE multirregistro fallido revierte una escritura previa

Amplié `committed_primary_key_survives_server_restart`: una transacción asigna `value = 9` a la PK 20 (`UPDATE 1`) y después intenta borrar los padres 50 y 51; la FK restrictiva de 51 rechaza el DELETE y ReadyForQuery queda en `E`. Tras ROLLBACK, detener y reiniciar el servidor, 20 conserva el value=7 confirmado previamente, value=9 no aparece, y se conservan ambos padres y la hija. Pasaron el test focalizado y `RUST_TEST_THREADS=1 tools/check.sh` (200 servidor, 422 SQL, 19 storage, HTTP/ILP, CLI y tipos; Clippy incluido), junto con formato y `git diff --check`. Próxima unidad: comprobar recuperación tras detener abruptamente el proceso mientras la transacción está fallida, sin enviar ROLLBACK; no avanzar a WAL.


## 2026-12-06 — reinicio abrupto descarta la escritura de una transacción fallida

En `committed_primary_key_survives_server_restart`, tras `UPDATE 1` de value 7→9 para la PK 20, el DELETE de padres 50 y 51 falla por la FK y deja ReadyForQuery `E`. Detengo el proceso servidor con la transacción aún abierta, sin enviar ROLLBACK, y lo reinicio sobre el mismo directorio. La PK 20 vuelve con value=7, value=9 no aparece y las filas padre 50/51 y la hija permanecen. Pasaron el test focalizado, `RUST_TEST_THREADS=1 tools/check.sh` (200 servidor, 422 SQL, 19 storage, HTTP/ILP, CLI y tipos; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: confirmar que una transacción abierta sin error también descarta sus escrituras al matar abruptamente el servidor; no avanzar a WAL.


## 2026-12-06 — reinicio abrupto descarta escrituras de transacciones abiertas

Amplié `committed_primary_key_survives_server_restart` para mantener dos sesiones abiertas al matar el servidor: la primera, fallida tras UPDATE 20→value=9 y DELETE rechazado por FK; la segunda conserva un UPDATE 31→value=8 sin error ni COMMIT. Tras reiniciar el proceso, value=9 y value=8 no aparecen; 20 y 31 siguen con value=7 y sobreviven las filas padre/hija confirmadas. No se envió ROLLBACK ni COMMIT a ninguna sesión. Pasaron el test focalizado, `RUST_TEST_THREADS=1 tools/check.sh` (200 servidor, 422 SQL, 19 storage, HTTP/ILP, CLI y tipos; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: confirmar tras reinicio el descarte de una inserción y un borrado sin error dejados abiertos en la misma transacción; no avanzar a WAL.


## 2026-12-06 — reinicio abrupto descarta INSERT y DELETE abiertos

Extendí la segunda transacción abierta de `committed_primary_key_survives_server_restart`: además de `UPDATE 1` a value=8, inserta la PK 80 (`INSERT 0 1`) y borra la PK 21 (`DELETE 1`), todo sin error ni COMMIT. Al matar el proceso, la primera sesión también sigue en estado fallido. Tras reiniciar, 80 no aparece, 21 sigue presente, value=8 no aparece y las filas confirmadas permanecen. Pasaron el test focalizado, `RUST_TEST_THREADS=1 tools/check.sh` (200 servidor, 422 SQL, 19 storage, HTTP/ILP, CLI y tipos; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: confirmar que una tabla creada dentro de una transacción abierta tampoco aparece después de detener abruptamente el servidor; no avanzar a WAL.


## 2026-12-06 — CREATE TABLE sin confirmar no sobrevive al reinicio abrupto

En la sesión normal aún abierta de `committed_primary_key_survives_server_restart`, creo `restart_uncommitted` e inserto la PK 1 sin COMMIT. Al detener abruptamente el servidor y reiniciarlo sobre el mismo directorio, `SELECT id FROM restart_uncommitted` devuelve ErrorResponse y ReadyForQuery `I`: la tabla transaccional no quedó publicada. La misma prueba verifica el descarte de UPDATE/INSERT/DELETE abiertos y preserva los datos confirmados. Pasaron el test focalizado y `RUST_TEST_THREADS=1 tools/check.sh` (200 servidor, 422 SQL, 19 storage, HTTP/ILP, CLI y tipos; Clippy incluido), junto con `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: confirmar que un DROP TABLE sin confirmar tampoco elimina la tabla después del reinicio abrupto; no avanzar a WAL.


## 2026-12-06 — DROP TABLE sin confirmar conserva la tabla al reiniciar

En la sesión normal de `committed_primary_key_survives_server_restart`, ejecuto `DROP TABLE restart_drop_target` después de abrir la transacción con otros cambios sin confirmar. Detengo abruptamente el servidor sin COMMIT/ROLLBACK. Tras reiniciar, la consulta wire encuentra la fila confirmada 90 en esa tabla, así que el DROP no fue publicado; también pasa la verificación de CREATE TABLE no confirmado ausente y la recuperación de INSERT/DELETE/UPDATE. Pasaron el test focalizado, `RUST_TEST_THREADS=1 tools/check.sh` (200 servidor, 422 SQL, 19 storage, HTTP/ILP, CLI y tipos; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: confirmar que un ALTER TABLE sin confirmar tampoco cambia el esquema visible después del reinicio abrupto; no avanzar a WAL.


## 2026-12-06 — ALTER TABLE sin confirmar conserva el esquema al reiniciar

Amplié `committed_primary_key_survives_server_restart`: dentro de la transacción normal que queda abierta ejecuto `ALTER TABLE restart_alter_target ADD COLUMN extra bigint`, luego detengo abruptamente el servidor sin COMMIT/ROLLBACK. Tras reiniciar, la tabla conserva su fila confirmada 91 y una consulta a `extra` devuelve error, por lo que la columna no se publicó. Pasaron el test focalizado y `RUST_TEST_THREADS=1 tools/check.sh` (200 pruebas de servidor, 2 HTTP/ILP, 2 CLI/fixture, 422 SQL, 19 storage y 3 tipos; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar la recuperación de un `ALTER TABLE ... DROP COLUMN` sin confirmar; no avanzar a WAL.


## 2026-12-06 — DROP COLUMN transaccional y recuperación tras reinicio

La prueba wire reveló que `ALTER TABLE ... DROP COLUMN` todavía no estaba implementado (el dispatcher solo aceptaba `DROP CONSTRAINT`). Añadí la operación mediante reescritura staged de la tabla y del catálogo de esquema, preservando las filas y sus columnas restantes; se rechaza eliminar la única columna, columnas con NOT NULL/PK/UNIQUE/FK o columnas referenciadas por claves foráneas, y se admite `IF EXISTS`. `crud::tests::alter_drop_column_rewrites_rows_and_obeys_transaction_rollback` verifica rollback, datos, catálogo y errores. `committed_primary_key_survives_server_restart` borra una columna dentro de una transacción abierta, mata el servidor y comprueba tras el reinicio que el valor confirmado 910 sigue visible; también prueba el ADD COLUMN no confirmado. Pasaron el test focalizado, `RUST_TEST_THREADS=1 tools/check.sh` (201 servidor, 2 HTTP/ILP, 2 CLI/fixture, 422 SQL, 19 storage, 3 tipos; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. No pude obtener evidencia viva del oráculo: el binario de referencia arranca pero el proceso termina al cerrar la invocación del comando, por lo que la compatibilidad upstream de `DROP COLUMN` queda sin afirmar. Próxima unidad: comprobar que `DROP COLUMN` conserva atómicamente las claves y restricciones de las columnas restantes tras COMMIT y reapertura; no avanzar a WAL.


## 2026-12-06 — DROP COLUMN confirmado conserva la clave primaria tras reiniciar

Amplié `committed_primary_key_survives_server_restart` con una tabla que conserva dos filas y una PK: `ALTER TABLE ... DROP COLUMN removable` se ejecuta en BEGIN/COMMIT; después de detener y reiniciar el servidor, se comprueba que la columna eliminada ya no existe, ambas filas y la columna PK permanecen, y una inserción con PK duplicada falla con SQLSTATE `23505`. Pasaron la regresión focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (201 servidor, 2 HTTP/ILP, 2 CLI/fixture, 422 SQL, 19 storage, 3 tipos; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. El primer `tools/check.sh` sin serializar tuvo 8 fallos de timeout/interleaving en pruebas concurrentes; la repetición serial pasó completa. Al probar también una UNIQUE secundaria en la columna conservada, COMMIT falló con `native defaults table references a missing column`; no afirmo esa ruta como correcta. Próxima unidad: corregir y probar la actualización del catálogo de defaults/constraints al confirmar DROP COLUMN con una UNIQUE secundaria restante, y volver a verificar tras reinicio; no avanzar a WAL.


## 2026-12-06 — DROP COLUMN conserva la UNIQUE secundaria tras COMMIT y reinicio

La regresión con UNIQUE aisló un desfase al construir `metadata`: se eliminaba la opción de la columna retirada, pero se emparejaba el vector compacto con la lista original, asignando la constraint al nombre de columna equivocado. Ahora se filtra la columna retirada antes de emparejar opciones. `committed_primary_key_survives_server_restart` confirma DROP COLUMN dentro de BEGIN/COMMIT, reinicia el proceso y verifica que la columna retirada ya no existe, ambas filas permanecen y las PK y UNIQUE restantes siguen rechazando duplicados con `23505`. Pasaron la regresión focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (201 servidor, 2 HTTP/ILP, 2 CLI/fixture, 422 SQL, 19 storage y 3 tipos; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad transaccional: comprobar ALTER TABLE DROP COLUMN con una FK restante/referida después de COMMIT y reapertura; no avanzar a WAL.


## 2026-12-06 — DROP COLUMN conserva la FK después de COMMIT y reinicio

Amplié `committed_primary_key_survives_server_restart`: una tabla hija conserva su FK `parent_id` mientras elimina otra columna dentro de BEGIN/COMMIT. Tras reiniciar, consultar la columna eliminada falla, la fila hija previamente confirmada sigue presente y una inserción con referencia huérfana se rechaza con SQLSTATE `23503`. Pasaron la regresión focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (201 servidor, 2 HTTP/ILP, 2 CLI/fixture, 422 SQL, 19 storage y 3 tipos; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar que ROLLBACK de DROP COLUMN con una FK restante conserva tanto el esquema como la validación FK, y que puede confirmarse una escritura válida después; no avanzar a WAL.


## 2026-12-06 — ROLLBACK de DROP COLUMN conserva la FK y permite seguir escribiendo

Amplié `committed_primary_key_survives_server_restart` para que primero ejecute DROP COLUMN sobre la tabla hija y revierta la transacción. La columna y su dato confirmado vuelven a consultarse; una inserción huérfana sigue devolviendo `23503`, mientras que una hija con padre existente se puede insertar y borrar correctamente después del rollback. La prueba continúa cubriendo DROP COLUMN confirmado, reapertura y FK preservada. Pasaron la regresión focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (201 servidor, 2 HTTP/ILP, 2 CLI/fixture, 422 SQL, 19 storage y 3 tipos; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: probar rollback de una transacción que combina DROP COLUMN con DML previo y posterior, verificando atomicidad tras reapertura; no avanzar a WAL.


## 2026-12-06 — rollback de DROP COLUMN descarta DML previo y posterior

Extendí la misma regresión wire con `INSERT` de una fila hija antes de DROP COLUMN, otro INSERT usando el esquema reducido después de DROP COLUMN y ROLLBACK. Tras el rollback, la columna y su valor original siguen visibles; los dos IDs insertados no existen ni antes ni después del reinicio posterior. Se conserva la comprobación de FK huérfana `23503` y de escritura válida después del rollback. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (201 servidor, 2 HTTP/ILP, 2 CLI/fixture, 422 SQL, 19 storage y 3 tipos; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: verificar que DDL y DML co-confirmados en un solo COMMIT sobreviven juntos al reinicio; no avanzar a WAL.


## 2026-12-06 — DDL y DML co-confirmados sobreviven juntos al reinicio

En `committed_primary_key_survives_server_restart`, actualizo una fila antes de `ALTER TABLE ... DROP COLUMN` e inserto otra después, todo en la misma transacción. Tras COMMIT y reinicio, aparecen la actualización y la nueva fila, no la columna retirada; las PK y UNIQUE conservadas siguen rechazando duplicados con `23505`. Pasaron la prueba focalizada, `RUST_TEST_THREADS=1 tools/check.sh` (201 servidor, 2 HTTP/ILP, 2 CLI/fixture, 422 SQL, 19 storage y 3 tipos; Clippy incluido), `cargo fmt --all -- --check` y `git diff --check`. Próxima unidad: comprobar que un error DML posterior al DDL aborta la transacción completa y no deja ni el cambio de esquema ni DML parcial tras rollback y reinicio; no avanzar a WAL.


## 2026-12-07 — fallo DML posterior a DROP COLUMN revierte la transacción tras reinicio

Aislé el caso en `restart_failed_ddl`, para que una transacción posterior no vuelva a modificar el mismo esquema: cambia `parent_id`, elimina `removable` y luego intenta insertar una FK huérfana. El error `23503` deja la transacción abortada; ROLLBACK seguido de reinicio conserva `parent_id = 51` y `removable = 888`, y la fila fallida no existe. La suite serial `RUST_TEST_THREADS=1 tools/check.sh` pasa (201 servidor, 2 HTTP/ILP, 2 CLI/fixture y 422 SQL, además de storage/types y Clippy; el test de reinicio incluido pasa). La ejecución inicial paralela tuvo fallos de interleaving/sockets y no se toma como resultado válido. Próxima unidad: probar el mismo rollback tras fallo DML posterior a `ALTER TABLE ... ADD COLUMN`, con DML previo y ausencia de publicación de columna y filas después del reinicio; no avanzar a WAL.

## 2026-12-09 — issues #1–#8 de GitHub

Se atendieron los issues abiertos del repositorio:

- #8: `boolean = 'false'` coacciona texto a BOOLEAN (`true/t/1`, `false/f/0`) en `cmp_bool`, incluidos parámetros de Bind.
- #1/#2: `HAVING` se parsea y evalúa sobre los grupos; acepta agregados (`count(*) > 1`), alias de `SELECT` (`HAVING c > 1`), claves agrupadas, `AND`/`OR`/`NOT` y literales. Ya no se confunde con `GROUP BY`.
- #4: `JOIN ... ON` acepta condiciones adicionales `AND a.x = b.x`; el ejecutor las resuelve contra ambos lados y conserva la semántica de `LEFT/RIGHT/FULL JOIN`. `OR` en `ON` devuelve un error explícito.
- #6: `CREATE TABLE` acepta `LONG` (BIGINT), `SYMBOL` (texto) y da mensajes accionables para `LONG256`/`BYTEA`; el error genérico lista los tipos aceptados.
- #3: `FROM (SELECT ...) alias` se detecta, materializa en memoria y se ejecuta el SELECT externo, incluidas referencias `alias.col`, `WHERE`, `ORDER BY` y `LIMIT`.
- #7: `TIMESTAMP(col)` se acepta y se persiste en `_meta` con un registro de partición vacío; `PARTITION BY NONE` queda admitido; `PARTITION BY DAY/MONTH/YEAR/HOUR` y CTAS dan errores explícitos de no implementado.
- #5: para `IN (SELECT ...)` numérico sobre PGWire se devuelve un mensaje accionable ("subqueries are not supported...") en lugar de filtrar el tipo interno `CURSOR`. La ejecución real de subconsultas numéricas sigue pendiente para no romper las capturas diferenciales del oráculo.

Regresiones nuevas en `qdb-server`: `boolean_column_compares_against_text_literal`, `having_filters_aggregates_and_select_aliases`, `join_on_accepts_multiple_equality_conditions`, `create_table_accepts_questdb_type_names`, `derived_table_is_queryable_through_its_alias`, `create_table_accepts_designated_timestamp_and_reports_missing_clauses`, `numeric_in_subquery_reports_an_actionable_error`.

Verificación: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --offline -- -D warnings`, `qdb-sql` 422 tests, `qdb-storage` 19 tests y `qdb-server` 208 tests en serial. `tools/check.sh` pasa ahora con `RUST_TEST_THREADS=1` por defecto: las pruebas de locks concurrentes comparten `TABLE_LOCK` global y aserciones de tiempo real, por lo que el interleaving paralelo no es determinista (los fallos cambiaban de test entre ejecuciones).

Limitaciones que siguen abiertas: ejecutar de verdad `IN (SELECT ...)` numérico; `PARTITION BY DAY/MONTH/YEAR/HOUR` y CTAS; `OR` en `ON`; `JOIN` sobre tablas derivadas; `ALTER` sobre tablas con timestamp designado (la reescritura de esquema aún exige `timestamp_index = -1`).

Próxima unidad: implementar `IN (SELECT ...)` numérico preservando las capturas del oráculo o, alternativamente, ampliar el mensaje explícito a todas las rutas; no avanzar a WAL.

## 2026-12-09 — ejecución real de `IN (SELECT ...)` numérico sobre PGWire

`qdb_sql::execute_numeric_in_subqueries` ejecuta la subconsulta interna y sustituye el cursor por una lista literal `IN (v1, v2, ...)` antes de evaluar el `WHERE` o la proyección. Reutiliza la misma detección de operando izquierdo y el mismo manejo de lista vacía (`false` para `IN`, `true` para `NOT IN`), `NULL` como miembro y `NOT IN` que el camino SYMBOL. La expansión cubre operandos `BYTE`, `SHORT`, `INT`, `LONG`, `FLOAT` y `DOUBLE`, tanto columnas directas como expresiones escalares numéricas, y miembros numéricos con `NULL`.

El motor de fixtures (`execute`) conserva intacta la semántica y los mensajes capturados de QuestDB 10.1.0, de modo que las capturas diferenciales (`where_in_subquery_rejected_outer_types_oracle.jsonl`, `where_in_subquery_remaining_outer_types_oracle.jsonl`, `where_in_cursor_*`) siguen cotejando. La ruta PGWire (`crud::execute_select`) opta por la nueva función; un cursor no numérico o no textual sigue devolviendo el mensaje accionable con el detalle del motor. El endpoint HTTP `/exec` y el binario `qdb query` mantienen el modo oráculo para las pruebas diferenciales.

Regresión: `crud::tests::numeric_in_subquery_executes_with_literal_expansion` cubre `IN`, `NOT IN`, miembros `DOUBLE`, cursor numérico vacío y su negación. Verificación: `qdb-sql` 422 tests, la prueba focalizada de `qdb-server`, `cargo fmt --all -- --check` y Clippy sin avisos.

Próxima unidad: `PARTITION BY DAY/MONTH/YEAR/HOUR` y CTAS en el escritor nativo; no avanzar a WAL.

## 2026-12-09 — issues #9–#18 de GitHub

Se atendieron los issues 9 a 18:

- #9: `SELECT` sin `FROM` evalúa literales (`SELECT 1`, `SELECT 'x'`), booleanos, `NULL`, alias `AS` y funciones escalares (`SELECT version()`), usadas por clientes PostgreSQL como sonda de conexión.
- #10: `SELECT DISTINCT` deduplica las filas y `count(DISTINCT x)` se traduce a `count_distinct(x)`.
- #11: una lista de `SELECT` puede combinar varios agregados (`min`, `max`, `sum`, `avg`, `count`, ...). Sigue rechazándose mezclar agregados con columnas sin `GROUP BY`.
- #12: se acepta `OFFSET n` sin `LIMIT`, `LIMIT n OFFSET m` y `ORDER BY <posición>`.
- #13: `UNION` deduplica y `UNION ALL` concatena dos resultados con el mismo número de columnas.
- #14: `EXISTS (subconsulta)` no correlacionado se evalúa una vez; el correlacionado por una igualdad se reescribe a `IN (SELECT ...)`.
- #15: `UPDATE ... SET col = <expresión>` evalúa columnas, literales, aritmética, unario `-`, y funciones `upper`, `lower`, `trim`, `length`, `abs`, `round`, `coalesce` contra la fila anterior.
- #16: `INSERT ... SELECT` materializa el `SELECT` y lo inserta por la ruta VALUES; `ON CONFLICT DO NOTHING` omite filas que chocan con PK/UNIQUE no diferidas.
- #17: `CREATE [UNIQUE] INDEX` es un no-op; `TRUNCATE` y `ALTER TABLE RENAME COLUMN/TO` reconstruyen y publican la tabla nativa.
- #18: `expr = ANY(ARRAY[...])` se reescribe a `expr IN (...)` antes de parsear.

Regresiones nuevas en `qdb-server`: `select_without_from_projects_literals_and_version`, `distinct_deduplicates_rows_and_count_distinct_counts`, `multiple_aggregates_in_one_select_list`, `offset_without_limit_and_positional_order_by`, `any_array_is_rewritten_to_in_list`, `update_set_evaluates_expressions_against_the_old_row`, `create_index_truncate_and_rename_are_supported`, `exists_subquery_filters_non_correlated_and_correlated`, `union_and_union_all_combine_result_sets` e `insert_select_and_on_conflict_do_nothing`.

Verificación: `tools/check.sh` (fmt, Clippy con `-D warnings`, `qdb-sql` 422 pruebas, `qdb-server` serial, `qdb-storage` 19, `qdb-types` 3) termina con exit 0. La prueba de captura `min_max_matches_captured_exec` se actualizó porque QuestDB 10.1.0 rechaza varios agregados y el port ahora los ejecuta a propósito (issue #11). El resto de capturas diferenciales no cambió.

Limitaciones nuevas: `DISTINCT` deduplica después de `ORDER BY`/`LIMIT`; `UNION` solo cubre la forma binaria de nivel superior; `EXISTS` solo reconoce una igualdad de correlación; `= ANY` no admite parámetros; `ON CONFLICT` solo `DO NOTHING`; `TRUNCATE`/`RENAME` heredan la restricción de reescritura a `PARTITION BY NONE`, sin WAL ni timestamp designado; `CREATE INDEX` no crea índices reales.

Próxima unidad: `PARTITION BY DAY/MONTH/YEAR/HOUR` y CTAS en el escritor nativo; no avanzar a WAL.

## 2026-12-09 — LONG256 y BYTEA en CREATE TABLE y escritor nativo

Se completó el alcance pendiente del issue #6:

- `LONG256` se representa como `Scalar::Long256([i64; 4])`, ocupa 32 bytes fijos en `.d` y usa el sentinel nativo de QuestDB: cuatro `LONG_NULL` (`i64::MIN`) para NULL. El lector lo decodifica y el escritor lo serializa en little-endian.
- El formato textual sigue `Numbers.appendLong256`: `0x` con la palabra alta sin relleno y las bajas a 16 dígitos; el valor nulo se muestra vacío. `parse_long256` acepta `0x`/`0X` hexadecimal de hasta 64 dígitos.
- `BYTEA` se acepta como alias de `STRING`, que es exactamente lo que hace `ColumnType.nameTypeMap` en QuestDB 10.1.0; no se introduce un tipo binario nuevo.
- `CREATE TABLE` mapea `long256` a `TAG_LONG256` y `bytea` a `TAG_STRING`; `INSERT` acepta literales hexadecimales sin comillas (`0x...`) y textos entrecomillados que se coaccionan a LONG256. `_meta`, la validación del escritor y la lectura de columnas incluyen el nuevo tag.
- `postgres_data_type` informa `long256` para el tag 13.

Regresiones: `crud::tests::create_table_accepts_questdb_type_names` (CREATE/INSERT/SELECT de `long256` y `bytea`), `create::tests::creates_and_appends_long256_columns` (dos filas, valor y NULL, bytes en disco) y `tests::long256_formats_and_parses_like_questdb` (formato y parseo).

Verificación: `tools/check.sh` completo con exit 0 (fmt, Clippy `-D warnings`, `qdb-sql` 422, `qdb-server` serial, `qdb-storage` 20 y `qdb-types` 4).

Próxima unidad: `PARTITION BY DAY/MONTH/YEAR/HOUR` y CTAS en el escritor nativo; no avanzar a WAL.

## 2026-12-09 — `PARTITION BY HOUR/DAY/MONTH/YEAR` (issue #7)

Se completó la parte de particionado del issue #7 y se verificó contra el oráculo:

- `qdb-types` define `PARTITION_BY_MONTH/YEAR/HOUR` y `partition_start`/`partition_dir_name`, que replican `PartitionBy` de QuestDB: `YYYY`, `YYYY-MM`, `YYYY-MM-DD` y `YYYY-MM-DDTHH` en UTC, con aritmética euclídea para fechas previas a 1970.
- `_meta` acepta los cuatro esquemas y el lector los interpreta sumando las filas de cada partición. Se comprobó con tablas creadas por el binario QuestDB 10.1.0 (`oref_day`, `oref_month`, `oref_year`, `oref_hour`) y filas repartidas entre límites: las cuatro consultas devuelven las filas y timestamps esperados.
- `CREATE TABLE ... TIMESTAMP(ts) PARTITION BY <unidad>` ya se acepta. Una tabla particionada nace sin directorios ni registros de partición, como en el oráculo. `PARTITION BY` sin timestamp designado se rechaza con el mensaje del oráculo ("partitioning is possible only on tables with designated timestamps").
- El escritor nativo crea el directorio de la partición destino con sus columnas vacías y enruta cada append. Al cruzar un límite cierra la partición anterior (`stored_row_count`) y abre la siguiente; publica el nuevo `_txn` A/B en un fichero temporal sincronizado y lo renombra, de modo que un fallo antes del rename conserva la transacción anterior (el intent de append sigue bloqueando escrituras).
- `INSERT` multirregistro en tablas con timestamp designado ahora hace appends ordenados en lugar de reescribir la tabla.
- Limitaciones deliberadas: sin O3 (una fila con timestamp menor que el máximo se rechaza), sin `PARTITION BY WEEK`, sin CTAS. El error de CTAS sigue siendo explícito.

Regresiones: `create::tests::creates_and_appends_day_partitioned_timestamps` (tabla DAY vacía, tres filas repartidas en dos días, recuentos `fixed`/`transient`, directorios en disco y rechazo de una fila fuera de orden), `tests::partition_dirs_match_questdb_boundaries` y la ampliación de `crud::tests::create_table_accepts_designated_timestamp_and_reports_missing_clauses` (DDL + INSERT + SELECT de una tabla DAY y rechazo de particionar sin timestamp).

Verificación: `tools/check.sh` con exit 0 (fmt, Clippy `-D warnings`, `qdb-sql` 422, `qdb-server` serial, `qdb-storage` 21 y `qdb-types` 5).

Próxima unidad: CTAS o `PARTITION BY WEEK`; no avanzar a WAL.

## 2026-12-09 — Cierre de issues #19, #20 y #21

- #19: HAVING ahora se evalúa en SELECT sin agregados (ruta `execute_group_key_items`) y acepta columnas agrupadas cualificadas (`t."user_id"`) mediante normalización de nombres.
- #20: subconsultas correlacionadas se rechazan con `correlated subqueries are not supported` cuando la reescritura no puede ejecutarlas; las correlaciones numéricas existentes siguen funcionando.
- #21: `SELECT 1` aceptado en tablas derivadas; `t.*` aceptado en listas de selección de subconsultas; error de `GROUP BY` con `*` clarificado.

Comprobaciones: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --offline -- -D warnings`, `cargo test -p qdb-sql` (422 ok), `cargo test -p qdb-storage` (21 ok), `cargo test -p qdb-types` (5 ok), `cargo test -p qdb-server --bin qdb` (218 ok tras reejecución individual de los 4 casos inicialmente rojos por paralelismo).

## 2026-12-09 — Cierre de issue #22

- #22: `SELECT DISTINCT ON (...)` se rechaza explícitamente con `unsupported: DISTINCT ON` en lugar de `unknown column distinct`; `SELECT DISTINCT` ordinario sigue funcionando.

Comprobaciones: `cargo build -p qdb-server` OK y repro PGWire devuelve el error esperado.

## 2026-12-09 — Soporte real de `DISTINCT ON`

- `SELECT DISTINCT ON (expr [, ...])` ahora se ejecuta: reescribe a `SELECT exprs, ...`, deduplica por las claves y proyecta el resultado original.
- Claves cualificadas (`tabla.columna`) se normalizan a su columna.
- Probado con uno y varios predicados, con y sin `ORDER BY`.

Comprobaciones: build OK y repro PGWire (casos 1-3 y multi-clave) OK.

## 2026-12-10 — IN/EXISTS correlacionado por fila

- Las subconsultas `IN`/`NOT IN`/`EXISTS` correlacionadas ya no se rechazan con `correlated subqueries are not supported`: se evalúan por fila externa (`Filter::InSubquery`/`Filter::ExistsSubquery` en el parser) sustituyendo `tabla.columna`/`alias.columna` por el literal SQL de la fila (`scalar_sql_literal`), con contexto de ejecución por hilo (`ExecContext` + pila `CORRELATED_ROWS`) para `data_dir`, modo numérico y alias.
- `expand_symbol_cursor` difiere la expansión cuando la subconsulta tiene referencias no pertenecientes a su propio `FROM` y no hay fila externa activa; al evaluar por fila, la expansión/sustitución se aplica con esa fila. `rewrite_exists` solo reescribe a `IN` cuando la proyección es la columna correlacionada (`exists_rewrite_applies`); el resto queda para la evaluación por fila.
- `Query` conserva `table_alias` para resolver `alias.columna` externo; la pertenencia se compara con `compare_columns` (`correlated_value_matches`).

Comprobaciones: `correlated_in_and_exists_text_execute_and_numeric_in_correlated_substitutes_outer_row`, `exists_subquery_filters_non_correlated_and_correlated` y `numeric_in_subquery_executes_with_literal_expansion` en verde; `tools/check.sh` con exit 0 (`qdb-sql` 422, `qdb-storage` 21, `qdb-types` 5).

## 2026-12-10 — rollback tras DML fallido posterior a `ADD COLUMN`

Amplié `committed_primary_key_survives_server_restart` con una tabla aislada `restart_failed_add`: dentro de BEGIN se cambia una FK, se añade `extra`, y un INSERT con FK huérfana falla con `23503`. Tras ROLLBACK y reinicio, `extra` no existe, el valor original de FK sigue siendo 51 y la fila fallida no aparece. Pasó la regresión focalizada y la suite serial completa del siguiente cambio (219 pruebas servidor, 2 HTTP/ILP, 2 CLI/fixture, 422 SQL, 22 storage y 5 types; Clippy incluido).


## 2026-12-10 — particiones semanales ISO

`qdb-types` implementa `PARTITION_BY_WEEK = 5`, inicio de partición en lunes UTC y directorios `YYYY-Www`, incluyendo el cambio de año ISO (2020-W53 → 2021-W01). `_meta`, lector, creador, parser SQL y escritor admiten WEEK; el test storage escribe y reabre tres filas en dos particiones, y la regresión CRUD verifica DDL, INSERT y SELECT. QuestDB 10.1.0 contiene el enum WEEK y `IsoWeekPartitionFormat`; el intento vivo no fue verificable porque `tools/run_reference.sh` terminó el proceso al cerrar la invocación y `/exec` rechazó la conexión. No afirmo apertura cruzada con una tabla WEEK del oráculo.

Pasaron `cargo test -p qdb-types partition_dirs_match_questdb_boundaries`, `cargo test -p qdb-storage creates_and_appends_iso_week_partitions_across_year_boundary`, `cargo test -p qdb-server --bin qdb crud::tests::create_table_accepts_designated_timestamp_and_reports_missing_clauses -- --exact`, `RUST_TEST_THREADS=1 tools/check.sh` (219 servidor, 2 HTTP/ILP, 2 CLI/fixture, 422 SQL, 22 storage, 5 types y Clippy), `cargo fmt --all -- --check` y `git diff --check`. Tras la suite completa, se añadió la coincidencia del clamp pre-epoch de QuestDB para WEEK; volvió a pasar la prueba de límites de `qdb-types`, junto con formato y diff.

Siguiente unidad: CTAS en el escritor nativo; no avanzar a WAL.

## Issue #23 — alias repetido en `IN` correlacionado

La consulta del informe fallaba porque la sustitución de referencias externas también reemplazaba `t.id` del SELECT interno cuando las dos consultas declaraban el alias `t`. La sustitución conserva ahora los calificadores del FROM interno y sigue resolviendo `v_articles.user_id` contra la fila externa. La regresión reproduce la consulta del informe y verifica también `NOT IN` con `AS t` y `EXISTS` a través de PostgreSQL Wire. Pasaron `cargo test -p qdb-server --bin qdb correlated_` y `cargo test -p qdb-server --test server_restart correlated_in_with_reused_alias_over_postgres_wire`. La evidencia corresponde al port y sus cursores numéricos por PGWire.

Pasó también `RUST_TEST_THREADS=1 tools/check.sh` con 220 pruebas del servidor, dos de integración en `server_restart.rs` y 422 de SQL, además de las pruebas de almacenamiento, tipos, CLI y HTTP/ILP.

Siguiente unidad del transaccional: CTAS en el escritor nativo.

## 2026-12-12 — CTAS y recuperación de la publicación transaccional

`CREATE TABLE [IF NOT EXISTS] ... AS (SELECT ...)` materializa la proyección y usa sus alias y tipos para crear una tabla nativa no-WAL. Conserva el timestamp designado del cursor ascendente o acepta `TIMESTAMP(col)` explícito. Para destinos particionados ordena la carga inicial por timestamp. Para destinos sin particiones con timestamp explícito, rechaza filas fuera de orden y descarta el directorio provisional completo. La tabla se publica después de persistir sus filas. En SQL SERIALIZABLE la lectura de la fuente se registra de forma conservadora para detectar ciclos.

El cotejo vivo con QuestDB 10.1.0 comprobó nombres, tipos, índice de timestamp, valores y NULL de tablas con y sin particiones, creación vacía, `IF NOT EXISTS`, orden descendente y rechazo por falta de timestamp designado. La prueba PGWire verifica visibilidad tras COMMIT, descarte mediante ROLLBACK TO SAVEPOINT y desaparición de una creación sin confirmar al reiniciar. La prueba de publicación interrumpe un proceso hijo tras cada una de las tres barreras de directorio y verifica recuperación idempotente: se restauran juntos los datos previos antes de la publicación final y se conservan juntos los datos y el esquema nuevos después.

Pasaron `create_table_as_select_infers_layout_and_publishes_all_rows`, `create_table_as_select_tracks_serializable_source_reads`, `create_table_as_select_survives_restart_only_after_commit`, `transaction_publication_recovers_after_interrupted_rename` y `tools/run_differential.sh` contra las capturas existentes. La comprobación de CTAS viva se hizo aparte. La recuperación probada corresponde a la interrupción de un proceso con el filesystem disponible. El alcance de CTAS queda limitado a los tipos y nombres que admite el escritor nativo, con carga en memoria y sin opciones BATCH, CAST de esquema o WAL.

## 2026-12-14 — Recuperación del append y atomicidad de las operaciones no-WAL

La rama ya ocultaba el sufijo sin publicar y guardaba el bitmap SYMBOL. Al dañar artificialmente el bloque compartido entre filas, las dos filas confirmadas devolvían −1 en vez de 10 y 20. Ahora `qdb-storage/src/writer/undo.rs` guarda una sola vez cada bloque afectado y las longitudes originales antes de modificar datos, offsets, mapas e índices. Con `_txn` anterior restaura y sincroniza los ficheros antes de decodificarlos. Con `_txn` publicado conserva los datos nuevos. Se comprueban esquema, transacción y suma del registro. Las marcas antiguas sin respaldo suficiente para recuperar SYMBOL siguen bloqueadas. Se corrigieron también las posiciones del checksum y los campos de lag a partir de `TableUtils.calculateTxnLagChecksum` y `TxWriter.putLagValues` de 10.1.0.

El servidor recupera la raíz antes de abrir los listeners y antes de copiar los snapshots. HTTP y CLI mantienen el bloqueo compartido durante la consulta. Se sincronizan los directorios de datos antes de publicar y un fallo de limpieza después del commit durable no se comunica como una escritura fallida. Las escrituras de la entrada CRUD directa pasan por Session. Antes una segunda fila fuera de orden dejaba la primera publicada. Se comprueban también un RETURNING inválido y un error en la segunda sentencia. Un error de separación de sentencias en PGWire aborta el bloque abierto. La prueba de reinicio verifica tanto COMMIT en estado abortado como ROLLBACK TO seguido de COMMIT.

Pruebas focalizadas que pasaron:

- `cargo test -p qdb-storage`, con 13 interrupciones de proceso, las dos imágenes posibles de un rename sin sincronizar, restauración repetida y reintento en DAY, escrituras parciales en NONE, registros corruptos, y fallos de limpieza.
- `cargo test -p qdb-server --bin qdb implicit_writes_never_publish_a_failed_insert_prefix`, `cargo test -p qdb-server --bin qdb durable_snapshot_stays_committed_on_cleanup_error`, `cargo test -p qdb-server --bin qdb query_waits_for_publication` y `cargo test -p qdb-server --test server_restart startup_recovers_before_listening_and_parse_errors_abort_pending_writes`.
- `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 5654 consultas con TSV capturados. El runner no tuvo servidor vivo en 19011.
- Aparte se ejecutó `QDB_APPEND_KEEP=1 cargo test -p qdb-storage interrupted_append_restores_torn_committed_pages_before_decoding -- --nocapture`. Se cotejaron las copias recuperadas en Rust con el jar 10.1.0 del commit fijado en raíces separadas. Rust exponía el SYMBOL como VARCHAR en HTTP. Tras corregirlo coincidieron columnas, tipos, índice temporal, filas y recuento en los cuatro casos. Consultas y respuestas en `tests/fixtures/h1_write/oracle/recovery_crossopen.json`, procedimiento en el README de la fixture.

El primer `tools/check.sh` aislado encontró 31 fallos al abrir sockets locales (`Operation not permitted`). La ejecución final de `TMPDIR="$PWD/target" tools/check.sh` con sockets habilitados pasó formato, Clippy y 693 pruebas (226 del servidor, 2 HTTP/ILP, 2 CLI, 4 de reinicio, 422 SQL, 31 de almacenamiento, 5 de tipos y 1 de plataforma). En una ejecución intermedia solapada con la recompilación no se encontró el ejecutable del hijo (ENOENT). `cargo test -p qdb-server --bin qdb transaction_publication_recovers_after_interrupted_rename` pasó también de forma aislada tras la suite final. Pasó `git diff --cached --check`.

Alcance de las pruebas de fallo de energía: daños simulados en bloques de 4096 bytes y pérdida del rename anterior a la barrera, además de SIGKILL real. No se desconectó el dispositivo físico. Se presupone que el sistema de archivos respeta fsync y rename atómico. La recuperación idempotente no evita duplicados si el cliente reenvía una escritura ya confirmada. Se mantiene el alcance no-WAL, sin paridad completa PostgreSQL ni compatibilidad general de escritura QuestDB.

## Tarea cerrada el 2026-12-15

La fixture `tests/fixtures/h3` verifica apertura cruzada de una tabla WEEK con QuestDB 10.1.0, incluidos directorios ISO, recuentos y timestamps. WAL se inició más adelante y su plan y alcance están en la sección del 2026-12-15.


## 2026-12-15 — WAL privado del port, primer corte

`docs/wal.md` documenta fases, barreras y criterios. `CREATE TABLE ... TIMESTAMP(ts) PARTITION BY unit WAL` escribe eventos tipados y checksum en `.qdb-rust-wal`; sincroniza el evento antes de publicar el número confirmado. `open_table` combina el checkpoint con eventos pendientes, ordena O3 y conserva el orden de llegada en timestamps empatados. DEDUP conserva la última fila para claves compuestas. Un worker aplica lotes, sincroniza columnas y directorios, publica `_txn` y después limpia segmentos. `wal-apply --data-dir DIR` permite forzar el drenado y `wal_tables()` expone el estado de la cola.

El corte integra CREATE, CTAS, INSERT, UPDATE, DELETE y TRUNCATE mediante eventos de reemplazo, transacciones PostgreSQL y merge de lotes concurrentes compatibles, además de ILP/TCP y recuperación de arranque. La suite completa `TMPDIR="$PWD/target" tools/check.sh` pasó el 2026-12-15 con formato, Clippy, 228 pruebas del servidor, 5 de reinicio, 2 HTTP/ILP, 422 SQL, 36 storage, 5 types y 1 plataforma. Pasaron también las pruebas focalizadas WAL con 20 puntos SIGKILL, corrupción, concurrencia, O3 y deduplicación.

El formato es privado y no es compatible con el WAL binario QuestDB. Se rechazan WAL ajenos. El alcance admite tablas particionadas y los tipos codificables. Quedan fuera DDL en tablas WAL, dedup `ON CONFLICT`, aplicación incremental de particiones y límites de memoria para cargas grandes.

## 2026-12-19 — Checkpoint WAL incremental y deduplicación diferencial

La comprobación inicial `tools/check.sh` falló en Clippy por `needless_range_loop` en la secuencia de reemplazos DEDUP del árbol de trabajo ya modificado. El oráculo vivo, cuyo jar y fuente coinciden con el commit fijado, mostró que la última versión de una clave mantiene el slot de la primera, mientras las claves nuevas de un lote se ordenan dentro del timestamp. Se corrigió el orden para claves adicionales INT, LONG, STRING y VARCHAR. Los comparadores de texto reproducen longitud seguida de bytes de almacenamiento (UTF-8 o UTF-16 LE). Las capturas `tests/fixtures/wal/timestamp_ties_oracle.json` y `tests/fixtures/wal/composite_text_keys_oracle.json` conservan SQL, tipos, filas y recuentos, incluyendo claves negativas, NULL, vacío, Unicode y reemplazos. Las pruebas comparan las filas antes y después de aplicar cada lote.

El checkpoint indexa los segmentos pendientes por partición y reconstruye una sola partición cada vez; las intactas conservan su directorio. La escritura usa un directorio con sufijo de secuencia y conserva el checkpoint anterior hasta persistir el nuevo `_txn`. Antes se sobreescribían columnas referenciadas por el checkpoint anterior, por lo que un SIGKILL durante una escritura O3 podía volver a aplicar el evento contra datos alterados. El ensayo ahora comienza por modificar la partición previamente publicada y restaura la imagen del `_txn` anterior cuando se pierde el último rename. El replay tras reemplazos y vaciados se coteja con la lectura completa antes de aplicar. El mapa DEDUP mantiene solamente las claves del timestamp en curso.

La aplicación ya no necesita materializar las filas de toda la tabla. Su memoria de datos depende de la mayor partición afectada, sus filas pendientes y del mayor segmento, además de los metadatos y el índice de segmentos por partición. Un segmento que cruza varias particiones se vuelve a decodificar por partición. La lectura SQL sigue cargando todas las filas; falta presupuesto absoluto de memoria y procesamiento en bloques de particiones y segmentos grandes.

Pasaron las ocho pruebas focalizadas `cargo test -p qdb-storage writer::wal::tests -- --test-threads=1`, incluida la recuperación en 20 puntos SIGKILL; `cargo clippy --workspace --all-targets -- -D warnings`; `cargo fmt --all -- --check`; y `git diff --check`. `TMPDIR="$PWD/target/oracle-tmp" tools/run_differential.sh` cotejó 5654 consultas con capturas previas; el bloque general vivo no se ejecutó. Los nuevos cotejos de WAL vivo se hicieron por separado. La ejecución final de `TMPDIR="$PWD/target" tools/check.sh` pasó formato, Clippy y 705 pruebas: 228 del servidor, 2 HTTP/ILP, 2 CLI/fixture, 5 de reinicio, 422 SQL, 40 storage, 5 types y 1 plataforma. La repetición final del runner diferencial también pasó las 5654 consultas capturadas, con el bloque general vivo sin ejecutar.

## Próxima tarea

Implementar un presupuesto explícito de memoria para el replay WAL (lectura de segmentos y aplicación de particiones grandes por bloques) y purga acotada. Cotejar el orden cuando el oráculo agrupa varios lotes antes de aplicar y claves DEDUP adicionales. Después ampliar columnas y pruebas cruzadas BYPASS WAL.
