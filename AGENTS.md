# Continuar el port

Directorio de trabajo: este repositorio. No toques ficheros fuera de él. `reference/` es el oráculo QuestDB 10.1.0 y está ignorado por git.

Al empezar una sesión:

1. Lee `PLAN_QUESTDB_RUST_PARA_AGENTE.md`, este archivo, `docs/progress.md`, `docs/compatibility.md` y `docs/blockers.md`.
2. Ejecuta `tools/check.sh` y no asumas que el estado anterior sigue en verde.
3. Lo cerrado es H1, la lectura de `tests/fixtures/h2` (`PARTITION BY DAY`), `LIMIT`, `ORDER BY`, `JOIN`, `LEFT JOIN`, `RIGHT JOIN`, `FULL JOIN`, `CROSS JOIN`, `AS`, `count()`, `min()`, `max()`, `sum()`, `avg()`, `first()`, `last()`, `count_distinct()`, `concat()`, `||`, `length()`, `lower()`, `upper()`, `left()`, `right()`, `substring()`, `trim()`, `ltrim()`, `rtrim()`, `replace()`, `starts_with()`, `strpos()`, `position()`, `split_part()`, `to_lowercase()`, `to_uppercase()`, `lpad()`, `rpad()`, `quote_ident()`, `length_bytes()`, `size_pretty()`, `abs()`, `round()`, `floor()`, `ceil()`, `ceiling()`, `sign()`, `sqrt()`, `power()`, `ln()`, `log()`, `exp()`, `pi()`, `greatest()`, `least()`, `round_down()`, `round_up()`, `round_half_even()`, `coalesce()`, `nullif()`, `cast()`, `dateadd()`, `datediff()`, `year()`, `month()`, `day()`, `hour()`, `minute()`, `second()`, `millis()`, `micros()`, `nanos()`, `to_utc()`, `to_timezone()`, `to_pg_date()`, `current_schema()`, `current_database()`, `current_user()`, `session_user()`, `current_catalog()`, `version()`, `pg_is_in_recovery()`, `format_type()`, `regexp_replace()`, `current_setting()`, `pg_get_partkeydef()`, `pg_get_expr()`, `netmask()`, `geo_distance_meters()`, `geo_within_radius_latlon()`, `within_radius()`, `within_box()`, `make_geohash()`, `to_uuid()`, `json_extract()`, `to_char()`, `pg_catalog.version()`, `pg_catalog.pg_get_userbyid()`, `pg_catalog.pg_table_is_visible()`, `pg_catalog.age()`, `pg_catalog.current_schema()`, `pg_catalog.current_database()`, `pg_catalog.pg_is_in_recovery()`, `pg_catalog.pg_get_partkeydef()`, `pg_catalog.pg_get_expr()`, `long_sequence()`, `generate_series()`, `day_of_week()`, `week_of_year()`, `date_trunc()`, `timestamp_floor()`, `timestamp_ceil()`, `is_leap_year()`, `days_in_month()`, `to_str()`, `is_end_of_month()`, `day_of_week_sunday_first()`, `to_timestamp()` de un texto numérico o con un patrón, `extract()`, `to_date()`, `md5()`, `sha1()`, `sha256()`, `sin()`, `cos()`, `tan()`, `asin()`, `acos()`, `atan()`, `atan2()`, `degrees()`, `radians()`, `cot()`, `typeof()`, `not()`, `stddev()`, `variance()`, `var_pop()`, `stddev_pop()`, `ksum()`, `nsum()`, `approx_count_distinct()`, `string_agg()`, `covar_pop()`, `covar_samp()`, `corr()`, `regr_slope()`, `regr_intercept()`, `regr_r2()`, `stddev_samp()`, `var_samp()`, `bool_and()`, `bool_or()`, `first_not_null()`, `last_not_null()`, `bit_and()`, `bit_or()`, `bit_xor()`, `geomean()`, `skewness()`, `mode()`, `approx_median()`, `approx_percentile()`, `arg_max()`, `arg_min()`, `string_distinct_agg()`, `kurtosis_pop()`, `kurtosis_samp()`, `kurtosis()`, `skewness_pop()`, `vwap()`, `twap()`, `sparkline()`, `weighted_avg()`, `weighted_stddev()`, `weighted_stddev_rel()`, `weighted_stddev_freq()`, `isOrdered()`, `percentile_disc()`, `percentile_cont()`, `skewness_samp()`, `quantile_cont()`, `quantile_disc()`, `glob()`, `ilike()`, `like()`, `switch()`, `bar()`, `haversine_dist_deg()`, `timestamp_sequence()`, `mid()`, `spread()`, `spread_bps()`, `wmid()`, `between()`, `in`, `=`, `<>`, `<`, `>`, `>=`, `<=`, `+`, `-`, `*`, `/`, `%`, `-value`, `~value`, `and`, `or`, `||`, `IS NULL`, `IS NOT NULL`, `BETWEEN`, `NOT BETWEEN`, `LIKE`, `NOT LIKE`, `ILIKE`, `NOT ILIKE`, `~`, `!~`, `&`, `|`, `^`, `=`, `<>`, `!=`, `<`, `>`, `>=`, `<=`, `::string`, `::long`, `::int`, `::double`, `::float`, `::boolean`, `::byte`, `::short`, `::char`, `::symbol`, `::varchar`, `::date`, `::timestamp` y `GROUP BY` de una columna. No está portado el motor.
4. La siguiente tarea está al final de `docs/progress.md`. No saltes a WAL ni a HTTP mientras esa tarea no tenga tests.

Reglas que ya valen: corrección y durabilidad antes que velocidad; `unsafe` prohibido salvo un bloque local justificado; una función no está hecha hasta que un test la ve pasar; no declares compatibilidad de escritura sobre disco QuestDB.

Skills locales en `.agents/skills/`: `qdb-port` para continuar o corregir SQL, `qdb-oracle` para evidencia diferencial, `qdb-storage` para lectura binaria y `qdb-status` para revisar el estado. Consulta [docs/skills.md](docs/skills.md) para elegir e invocar la pertinente. El estado y la siguiente tarea siguen en los documentos de `docs/`.

Comandos:

```bash
tools/check.sh
cargo run -p qdb-server --bin qdb -- query --data-dir tests/fixtures/h1 --sql "SELECT id FROM sensors WHERE id > 1"
tools/run_differential.sh
```

## Licensing and copyright compliance

- Preserve applicable upstream copyright, attribution, patent, trademark and license notices.
- Clearly mark translated, adapted or modified upstream files; record upstream repository, commit and source path. Do not claim independent authorship of translated code.
- Do not incorporate QuestDB Enterprise or other proprietary code without authorization.
- Review direct and transitive dependency licenses before adding dependencies; preserve required notices and license texts.
- Keep LICENSE.txt, NOTICE and third-party license documentation current and include applicable notices in binary and container distributions.
- AI-assisted translation does not remove upstream licensing obligations.
